// SPDX-License-Identifier: MPL-2.0
//! One system socket, one queue. The service accepts only a class byte, never
//! arguments, paths, PIDs or commands. Clients remain under their original uid.

use super::{Class, Layout};
use crate::{Result, capture_quiet, fail, process, queue};
use std::collections::VecDeque;
use std::fs::{self, File, Permissions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::Duration;

const POLL: Duration = Duration::from_secs(1);
const MAX_CLIENTS: usize = 64;
const STALE: Duration = Duration::from_secs(4);

// Never trust a client to decide whether it may run during keyboard use.
// Login names come from the peer's effective uid, independent of the client's
// environment, arguments, working directory and requested service class.
#[cfg(any(test, target_os = "macos"))]
fn terminal_class(name: &str) -> Class {
    match name {
        "beamcraft-agent" | "_beamcraftdispatch" | "" => Class::Idle,
        _ => Class::Terminal,
    }
}

fn peer_class(_channel: &UnixStream) -> Result<Class> {
    #[cfg(target_os = "macos")]
    {
        let (uid, _) = nix::unistd::getpeereid(_channel)?;
        let peer = nix::unistd::User::from_uid(uid)?.ok_or("unknown dispatcher client")?;
        Ok(terminal_class(&peer.name))
    }
    // The service only runs on macOS. Other Unix systems exercise the
    // protocol and process supervisor with simulated sensors in tests.
    #[cfg(not(target_os = "macos"))]
    Ok(Class::Terminal)
}

#[derive(Clone, Copy, Default)]
struct Health {
    // All readings default to closed, including the first probe after boot.
    memory_ok: bool,
    load_ok: bool,
    idle_ac: bool,
}

impl Health {
    fn parse(sample: queue::Sample, pressure: &str, power: &str, hid: &str) -> Self {
        let held = queue::Admission::DEFAULT.held_by(sample);
        Self {
            memory_ok: pressure.trim() == "1"
                && sample.swap.is_some()
                && sample.compressor.is_some()
                && held != Some(queue::Held::Memory),
            load_ok: sample.load.is_some() && held.is_none(),
            idle_ac: power
                .lines()
                .next()
                .is_some_and(|s| s.contains("'AC Power'"))
                && hid
                    .lines()
                    .filter_map(|line| {
                        let (_, ns) = line.split_once("\"HIDIdleTime\" = ")?;
                        ns.trim().parse::<u64>().ok()
                    })
                    .min()
                    .is_some_and(|ns| ns >= 900_000_000_000),
        }
    }

    fn sample() -> Self {
        let read =
            |cmd, args: &[&str]| capture_quiet(Command::new(cmd).args(args)).unwrap_or_default();
        Self::parse(
            queue::pressure(),
            &read(
                "/usr/sbin/sysctl",
                &["-n", "kern.memorystatus_vm_pressure_level"],
            ),
            &read("/usr/bin/pmset", &["-g", "batt"]),
            &read("/usr/sbin/ioreg", &["-r", "-c", "IOHIDSystem", "-d", "1"]),
        )
    }

    fn keep(self, class: Class) -> bool {
        self.memory_ok && (class == Class::Terminal || (self.idle_ac && self.load_ok))
    }
}

struct Client {
    class: Class,
    channel: UnixStream,
}

impl Client {
    fn connected(&mut self) -> bool {
        // EOF, extra data and protocol errors all withdraw a request.
        matches!(self.channel.read(&mut [0]), Err(e) if e.kind() == ErrorKind::WouldBlock)
    }
}

#[derive(Default)]
struct Broker {
    wait: VecDeque<Client>,
    active: Option<Client>,
    stopping: bool,
}

impl Broker {
    fn accept(&mut self, mut channel: UnixStream) -> Result<()> {
        channel.set_read_timeout(Some(Duration::from_millis(100)))?;
        let mut request = [0];
        channel.read_exact(&mut request)?;
        channel.set_nonblocking(true)?;
        let class = match &request {
            b"S" => {
                let health = Health::sample();
                writeln!(
                    channel,
                    "active={:?} stopping={} waiting={} memory_ok={} load_ok={} idle_ac={}",
                    self.active.as_ref().map(|c| c.class),
                    self.stopping,
                    self.wait.len(),
                    health.memory_ok,
                    health.load_ok,
                    health.idle_ac
                )?;
                return Ok(());
            }
            b"T" => peer_class(&channel)?,
            b"I" => Class::Idle,
            _ => return fail("invalid dispatcher request"),
        };
        if self.wait.len() >= MAX_CLIENTS {
            return fail("dispatcher queue is full");
        }
        self.wait.push_back(Client { class, channel });
        Ok(())
    }

    fn tick(&mut self, health: Health, slot: &File) -> Result<()> {
        if let Some(active) = &mut self.active {
            if active.connected() {
                // A cancellation stays latched until the client has reaped its own child.
                self.stopping |= !health.keep(active.class);
                let signal = if self.stopping { b'X' } else { b'R' };
                if active.channel.write_all(&[signal]).is_err() {
                    self.stopping = true;
                }
            } else {
                self.active = None;
                self.stopping = false;
            }
        }
        self.wait
            .retain_mut(|c| c.connected() && c.channel.write_all(b"Q").is_ok());
        // An inherited file descriptor can outlive a disconnected parent or a
        // restarted launchd service. Never grant a second slot over that child.
        if self.active.is_none()
            && health.load_ok
            && let Some(index) = self.wait.iter().position(|c| health.keep(c.class))
            && process::try_take(slot)?
        {
            slot.unlock()?;
            if let Some(mut client) = self.wait.remove(index)
                && client.channel.write_all(b"R").is_ok()
            {
                self.active = Some(client);
            }
        }
        Ok(())
    }
}

pub(super) fn serve(layout: &Layout) -> Result<()> {
    let owner = process::lock_file(&layout.runtime.join("service.lock"))?;
    if !process::try_take(&owner)? {
        return fail("system dispatcher already running");
    }
    let slot = File::open(&layout.slot)?;
    if layout.socket.exists() {
        fs::remove_file(&layout.socket)?;
    }
    let listener = UnixListener::bind(&layout.socket)?;
    fs::set_permissions(&layout.socket, Permissions::from_mode(0o660))?;
    listener.set_nonblocking(true)?;
    let mut broker = Broker::default();
    while !process::CANCELLED.load(Ordering::Relaxed) {
        for _ in 0..4 {
            match listener.accept() {
                Ok((channel, _)) => {
                    if let Err(e) = broker.accept(channel) {
                        eprintln!("dispatcher declined a request: {e}");
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.into()),
            }
        }
        if !broker.wait.is_empty() || broker.active.is_some() {
            broker.tick(Health::sample(), &slot)?;
        }
        std::thread::sleep(POLL);
    }
    Ok(())
}

pub(super) fn status(layout: &Layout) -> Result<String> {
    let mut stream = UnixStream::connect(&layout.socket)?;
    stream.set_read_timeout(Some(STALE))?;
    stream.write_all(b"S")?;
    let mut reply = String::new();
    stream.take(512).read_to_string(&mut reply)?;
    if reply.is_empty() {
        return fail("no response from the dispatcher");
    }
    Ok(reply)
}

pub(super) struct Lease {
    channel: UnixStream,
    pub(super) slot: File,
}

impl Lease {
    pub(super) fn wait(layout: &Layout, class: Class) -> Result<Self> {
        Self::request(layout, class, true)?.ok_or_else(|| std::io::Error::other("no slot").into())
    }

    // A background poll must not keep an old cloud request in the local queue.
    // Refresh the source and ownership at the next poll if the Mac is busy.
    pub(super) fn idle(layout: &Layout) -> Result<Option<Self>> {
        Self::request(layout, Class::Idle, false)
    }

    fn request(layout: &Layout, class: Class, wait: bool) -> Result<Option<Self>> {
        let mut channel = UnixStream::connect(&layout.socket)?;
        channel.set_read_timeout(Some(STALE))?;
        channel.write_all(match class {
            Class::Terminal => b"T",
            Class::Idle => b"I",
        })?;
        let mut queued = false;
        while !process::CANCELLED.load(Ordering::Relaxed) {
            let mut answer = [0];
            channel.read_exact(&mut answer)?;
            match &answer {
                b"Q" => {
                    if queued && !wait {
                        return Ok(None);
                    }
                    if !queued {
                        eprintln!("BeamCraft: waiting for the shared Mac slot");
                        queued = true;
                    }
                }
                b"R" => {
                    let slot = File::open(&layout.slot)?;
                    if !process::try_take(&slot)? || slot.metadata()?.len() != 0 {
                        return fail("shared slot is busy or damaged");
                    }
                    channel.set_nonblocking(true)?;
                    return Ok(Some(Self { channel, slot }));
                }
                _ => return fail("dispatcher declined the request"),
            }
        }
        fail("cancelled while queued")
    }

    // Called at least every 100 ms. A stuck sensor, lost service, or stale
    // heartbeat cancels the job even when no STOP message gets through.
    pub(super) fn alive(&mut self, last: &mut std::time::Instant) -> bool {
        if last.elapsed() >= STALE {
            return false;
        }
        let mut answer = [0];
        loop {
            match self.channel.read(&mut answer) {
                Ok(1) if answer == *b"R" => *last = std::time::Instant::now(),
                Err(e) if e.kind() == ErrorKind::WouldBlock => return true,
                _ => return false,
            }
        }
    }
}

#[cfg(test)]
mod tests;
