// SPDX-License-Identifier: MPL-2.0
//! Simulated sensors and real sockets, locks and child processes.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::dispatcher::{INCOMPLETE, supervise};
use std::time::Instant;

fn sample() -> queue::Sample {
    queue::Sample {
        load: Some((1.0, 2.0)),
        compressor: Some(0),
        swap: Some((0, 0)),
    }
}

const IDLE: &str = "\"HIDIdleTime\" = 900000000000";
const AC: &str = "Now drawing from 'AC Power'";

fn healthy() -> Health {
    Health::parse(sample(), "1", AC, IDLE)
}

#[test]
fn even_a_terminal_request_from_the_agent_must_wait_for_idle() {
    let active = Health::parse(sample(), "1", AC, "\"HIDIdleTime\" = 1");
    for name in ["beamcraft-agent", "_beamcraftdispatch", ""] {
        assert!(!active.keep(terminal_class(name)));
        assert!(healthy().keep(terminal_class(name)));
    }
    assert!(active.keep(terminal_class("human")));
}

#[test]
fn no_blind_admission_or_unattended_work_on_battery_or_during_input() {
    let can = |s: Health| s.load_ok && s.keep(Class::Idle);
    assert!(can(healthy()));
    for h in [
        Health::default(),
        Health::parse(sample(), "", AC, IDLE),
        Health::parse(sample(), "2", AC, IDLE),
        Health::parse(sample(), "4", AC, IDLE),
        Health::parse(sample(), "1", "Battery Power", IDLE),
        Health::parse(sample(), "1", AC, ""),
        Health::parse(sample(), "1", AC, "\"HIDIdleTime\" = 899999999999"),
        Health::parse(
            queue::Sample {
                load: None,
                ..sample()
            },
            "1",
            AC,
            IDLE,
        ),
        Health::parse(
            queue::Sample {
                compressor: None,
                ..sample()
            },
            "1",
            AC,
            IDLE,
        ),
        Health::parse(
            queue::Sample {
                swap: None,
                ..sample()
            },
            "1",
            AC,
            IDLE,
        ),
        Health::parse(
            queue::Sample {
                load: Some((8.0, 0.1)),
                ..sample()
            },
            "1",
            AC,
            IDLE,
        ),
        Health::parse(
            queue::Sample {
                compressor: Some(10 << 30),
                ..sample()
            },
            "1",
            AC,
            IDLE,
        ),
    ] {
        assert!(!can(h));
    }
    let interactive = Health::parse(sample(), "1", AC, &format!("{IDLE}\n\"HIDIdleTime\" = 1"));
    assert!(interactive.keep(Class::Terminal));
    assert!(!interactive.keep(Class::Idle));
}

// Socket pairs have no pathname or client login. Exercise peer credentials
// separately through the named listener test below.
fn enqueue(broker: &mut Broker) -> UnixStream {
    let (mut client, server) = UnixStream::pair().unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    client.write_all(b"I").unwrap();
    broker.accept(server).unwrap();
    client
}

fn expect(channel: &mut UnixStream, expected: &[u8]) {
    let mut buffer = vec![0; expected.len()];
    channel.read_exact(&mut buffer).unwrap();
    assert_eq!(buffer, expected);
}

fn slots() -> (File, File) {
    let path = std::env::temp_dir().join(format!(
        "beamcraft-slot-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    File::create_new(&path).unwrap();
    let files = (File::open(&path).unwrap(), File::open(&path).unwrap());
    std::fs::remove_file(path).unwrap();
    files
}

#[test]
fn an_ineligible_agent_neither_blocks_nor_overlaps_an_owners_build() {
    let (slot, _other) = slots();
    let mut broker = Broker::default();
    let mut agent = enqueue(&mut broker);
    let (mut owner, channel) = UnixStream::pair().unwrap();
    owner
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    channel.set_nonblocking(true).unwrap();
    broker.wait.push_back(Client {
        class: Class::Terminal,
        channel,
    });
    let busy = Health::parse(sample(), "1", AC, "\"HIDIdleTime\" = 1");
    broker.tick(busy, &slot).unwrap();
    expect(&mut owner, b"QR");
    expect(&mut agent, b"Q");
    // The Mac goes idle while the owner's command is still running.
    broker.tick(healthy(), &slot).unwrap();
    expect(&mut owner, b"R");
    expect(&mut agent, b"Q");
    drop(owner);
    broker.tick(healthy(), &slot).unwrap();
    expect(&mut agent, b"QR");
    // Withdrawal stays latched even if the AC/input reading recovers.
    broker.tick(busy, &slot).unwrap();
    broker.tick(healthy(), &slot).unwrap();
    expect(&mut agent, b"XX");
}

#[test]
fn one_slot_waits_for_exiting_children_across_clients_and_a_broker_restart() {
    let (slot, inherited) = slots();
    let mut broker = Broker::default();
    let mut a = enqueue(&mut broker);
    let mut b = enqueue(&mut broker);
    let mut c = enqueue(&mut broker);
    broker.tick(healthy(), &slot).unwrap();
    expect(&mut a, b"QR");
    expect(&mut b, b"Q");
    expect(&mut c, b"Q");
    assert!(process::try_take(&inherited).unwrap());
    broker
        .tick(
            Health {
                idle_ac: false,
                ..healthy()
            },
            &slot,
        )
        .unwrap();
    broker.tick(healthy(), &slot).unwrap();
    expect(&mut a, b"XX");
    drop(a);
    broker.tick(healthy(), &slot).unwrap();
    expect(&mut b, b"QQQ");
    assert!(broker.active.is_none());
    drop(inherited);
    broker.tick(healthy(), &slot).unwrap();
    expect(&mut b, b"QR");
    expect(&mut c, b"QQQQ");
    broker.tick(Health::default(), &slot).unwrap();
    expect(&mut b, b"X");
    drop(broker);
    let mut replacement = Broker::default();
    let mut new_client = enqueue(&mut replacement);
    let (new_slot, child) = slots();
    assert!(process::try_take(&child).unwrap());
    replacement.tick(healthy(), &new_slot).unwrap();
    expect(&mut new_client, b"Q");
    drop(child);
    replacement.tick(healthy(), &new_slot).unwrap();
    expect(&mut new_client, b"QR");
}

#[test]
fn lost_heartbeat_or_revocation_is_incomplete_and_an_independent_child_survives() {
    let (channel, mut server) = UnixStream::pair().unwrap();
    channel.set_nonblocking(true).unwrap();
    let mut lease = Lease {
        channel,
        slot: slots().0,
    };
    assert!(!lease.alive(&mut (Instant::now() - STALE)));
    let mut unrelated = Command::new("sleep").arg("15").spawn().unwrap();
    let mut owned = Command::new("sleep");
    owned.arg("12");
    let stopper = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(250));
        server.write_all(b"X").unwrap();
    });
    let started = Instant::now();
    let answer = supervise(&mut lease, owned, false, || true);
    stopper.join().unwrap();
    let survived = unrelated.try_wait().unwrap().is_none();
    let _ = unrelated.kill();
    unrelated.wait().unwrap();
    assert!(survived);
    assert_eq!(answer.unwrap(), INCOMPLETE);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_real_failure_keeps_its_exit_status() {
    let (channel, _server) = UnixStream::pair().unwrap();
    channel.set_nonblocking(true).unwrap();
    let mut lease = Lease {
        channel,
        slot: slots().0,
    };
    let mut failure = Command::new("sh");
    failure.args(["-c", "exit 17"]);
    assert_eq!(supervise(&mut lease, failure, false, || true).unwrap(), 17);
    assert_eq!(
        supervise(&mut lease, Command::new("never-start"), false, || false).unwrap(),
        INCOMPLETE
    );
    let mut interrupted = Command::new("sh");
    interrupted.args(["-c", "kill -TERM $$"]);
    assert_eq!(
        supervise(&mut lease, interrupted, false, || true).unwrap(),
        INCOMPLETE
    );
}

#[test]
fn an_idle_probe_leaves_a_busy_queue_and_a_grant_pins_the_shared_slot() {
    let dir = std::env::temp_dir().join(format!("bcq-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut layout = Layout::new(&dir);
    // Keep the address short even when the OS temp directory is nested.
    layout.socket = dir.join("s");
    File::create_new(&layout.slot).unwrap();
    let slot = File::open(&layout.slot).unwrap();
    let listener = UnixListener::bind(&layout.socket).unwrap();
    let mut broker = Broker::default();

    std::thread::scope(|scope| {
        let probe = scope.spawn(|| Lease::idle(&layout).unwrap());
        broker.accept(listener.accept().unwrap().0).unwrap();
        broker.tick(Health::default(), &slot).unwrap();
        broker.tick(Health::default(), &slot).unwrap();
        assert!(probe.join().unwrap().is_none());

        let owner = scope.spawn(|| Lease::wait(&layout, Class::Terminal).unwrap());
        broker.accept(listener.accept().unwrap().0).unwrap();
        broker.tick(healthy(), &slot).unwrap();
        let mut lease = owner.join().unwrap();
        assert!(broker.wait.is_empty());
        assert!(!process::try_take(&slot).unwrap());
        broker.tick(Health::default(), &slot).unwrap();
        assert!(!lease.alive(&mut Instant::now()));
        drop(lease);
        assert!(process::try_take(&slot).unwrap());
    });

    drop(listener);
    fs::remove_dir_all(dir).unwrap();
}
