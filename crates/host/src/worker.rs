// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Supervision of short-lived model worker requests.

use crate::control::{Control, HostError};
use beamcraft_model::ErrorCode;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

fn unavailable() -> HostError {
    HostError::logical(ErrorCode::BackendUnavailable)
}

/// Resolves the installed worker alongside the current executable.
pub fn sibling_worker() -> Result<PathBuf, HostError> {
    let executable = std::env::current_exe().map_err(|_| unavailable())?;
    let directory = executable.parent().ok_or_else(unavailable)?;
    let name = format!("beamcraft-usd-worker{}", std::env::consts::EXE_SUFFIX);
    Ok(directory.join(name))
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Runs one read-only exchange with a bounded response and a caller-owned deadline.
/// Cancellation or deadline expiry kills and reaps the child before returning.
pub fn read(
    worker: &Path,
    request: Vec<u8>,
    max_response: usize,
    control: Option<&Control>,
) -> Result<Vec<u8>, HostError> {
    exchange(worker, request, max_response, control, RequestEffect::Read)
}

/// Runs a command that may persist changes. Loss of the reply after startup leaves the outcome
/// unknown; callers resolve it through the command's existing recovery and replay paths.
pub fn write(
    worker: &Path,
    request: Vec<u8>,
    max_response: usize,
    control: Option<&Control>,
) -> Result<Vec<u8>, HostError> {
    exchange(worker, request, max_response, control, RequestEffect::Write)
}

#[derive(Clone, Copy)]
enum RequestEffect {
    Read,
    Write,
}

impl RequestEffect {
    fn lost_reply(self, error: HostError) -> HostError {
        match self {
            Self::Read => error,
            Self::Write => HostError::logical(ErrorCode::OutcomeUnknown),
        }
    }
}

fn exchange(
    worker: &Path,
    request: Vec<u8>,
    max_response: usize,
    control: Option<&Control>,
    effect: RequestEffect,
) -> Result<Vec<u8>, HostError> {
    if let Some(control) = control {
        control.remaining()?;
    }
    let limit = u64::try_from(max_response)
        .ok()
        .and_then(|size| size.checked_add(1))
        .ok_or_else(|| HostError::logical(ErrorCode::LimitExceeded))?;
    let mut command = Command::new(worker);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = Running(command.spawn().map_err(|_| unavailable())?);
    let reply = || {
        let mut input = child.0.stdin.take().ok_or_else(unavailable)?;
        let output = child.0.stdout.take().ok_or_else(unavailable)?;
        let overflow = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let overflow = &overflow;
            let sender = std::thread::Builder::new()
                .spawn_scoped(scope, move || input.write_all(&request))
                .map_err(|_| unavailable());
            let receiver = std::thread::Builder::new().spawn_scoped(scope, move || {
                let mut bytes = Vec::new();
                output.take(limit).read_to_end(&mut bytes)?;
                overflow.store(bytes.len() > max_response, Ordering::Release);
                Ok::<_, std::io::Error>(bytes)
            });
            let status = loop {
                if overflow.load(Ordering::Acquire) {
                    break Err(HostError::logical(ErrorCode::LimitExceeded));
                }
                match (
                    &sender,
                    &receiver,
                    control.map(Control::remaining).transpose(),
                ) {
                    (_, _, Err(error)) => break Err(error),
                    (Ok(_), Ok(_), Ok(_)) => match child.0.try_wait() {
                        Ok(Some(status)) => break Ok(status),
                        Err(_) => break Err(unavailable()),
                        Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                    },
                    _ => break Err(unavailable()),
                }
            };
            drop(child);
            let status = status?;
            sender
                .map_err(|_| unavailable())?
                .join()
                .map_err(|_| unavailable())?
                .map_err(|_| unavailable())?;
            let bytes = receiver
                .map_err(|_| unavailable())?
                .join()
                .map_err(|_| unavailable())?
                .map_err(|_| unavailable())?;
            if bytes.len() > max_response {
                return Err(HostError::logical(ErrorCode::LimitExceeded));
            }
            if !status.success() {
                return Err(unavailable());
            }
            Ok(bytes)
        })
    };
    reply().map_err(|error| effect.lost_reply(error))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::control::Cancellation;

    #[test]
    fn an_expired_request_stops_a_silent_worker() {
        let control = Control::new(Some(100), Cancellation::default()).unwrap();
        let error = read(
            Path::new("/bin/sh"),
            b"exec sleep 60\n".to_vec(),
            32,
            Some(&control),
        )
        .unwrap_err();
        assert!(error.deadline);
    }

    #[test]
    fn a_cancelled_request_does_not_open_the_worker() {
        let cancellation = Cancellation::default();
        cancellation.cancel();
        let control = Control::new(None, cancellation).unwrap();
        let error = read(Path::new("/not-a-worker"), Vec::new(), 32, Some(&control)).unwrap_err();
        assert_eq!(error.code, ErrorCode::Cancelled);
    }

    #[test]
    fn an_interrupted_write_does_not_claim_to_have_rolled_back() {
        let control = Control::new(Some(100), Cancellation::default()).unwrap();
        let error = write(
            Path::new("/bin/sh"),
            b"exec sleep 60\n".to_vec(),
            32,
            Some(&control),
        )
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::OutcomeUnknown);
        let absent = write(Path::new("/not-a-worker"), Vec::new(), 32, None).unwrap_err();
        assert_eq!(absent.code, ErrorCode::BackendUnavailable);
    }

    #[test]
    fn an_oversized_reply_is_refused() {
        let error = read(Path::new("/bin/sh"), b"printf 12345\n".to_vec(), 4, None).unwrap_err();
        assert_eq!(error.code, ErrorCode::LimitExceeded);
    }
}
