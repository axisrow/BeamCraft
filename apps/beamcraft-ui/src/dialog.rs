// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The operating system's folder dialog and file manager.
//!
//! Windows and macOS show their own dialog through `rfd`. Linux asks the configured desktop
//! portal for files and uses an in-window folder chooser with explicit confirmation. Where the portal is unavailable, `zenity` and `kdialog`
//! can supply the dialog. A background thread waits for the result.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

/// Why no folder could be chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogError {
    /// This system has no folder dialog that BeamCraft can show.
    Unavailable,
    /// The dialog program failed.
    Failed(String),
}

impl std::fmt::Display for DialogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable => f.write_str(
                "no system file or folder dialog is available here. Enter the path manually.",
            ),
            Self::Failed(why) => write!(f, "the dialog failed ({why})"),
        }
    }
}

pub(crate) type Selection = Result<Option<PathBuf>, DialogError>;

/// One pending desktop dialog, with the action that requested it.
pub(crate) struct Picker<A> {
    pending: Option<(A, Receiver<Selection>)>,
    #[cfg(target_os = "linux")]
    folder: Option<folder::Chooser>,
}

#[cfg(target_os = "linux")]
mod folder;

impl<A> Default for Picker<A> {
    fn default() -> Self {
        Self {
            pending: None,
            #[cfg(target_os = "linux")]
            folder: None,
        }
    }
}

impl<A> Picker<A> {
    pub(crate) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn start(
        &mut self,
        ctx: &egui::Context,
        action: A,
        choice: FileChoice,
        title: &'static str,
        start: Option<&Path>,
    ) -> Result<(), DialogError> {
        #[cfg(target_os = "linux")]
        if choice == FileChoice::Folder {
            if !self.pending() {
                let (send, receive) = mpsc::channel();
                self.folder = Some(folder::Chooser::new(ctx, title, start, send));
                self.pending = Some((action, receive));
                ctx.request_repaint();
            }
            return Ok(());
        }
        let start = start.map(Path::to_path_buf);
        self.run(ctx, action, move || match choice {
            FileChoice::File => pick_file(title, start.as_deref()),
            FileChoice::Folder => pick_folder(title, start.as_deref()),
        })
    }

    pub(crate) fn show_folder(&mut self, _ctx: &egui::Context) {
        #[cfg(target_os = "linux")]
        if let Some(folder) = &mut self.folder
            && folder.show(_ctx)
        {
            self.folder = None;
        }
    }

    fn run(
        &mut self,
        ctx: &egui::Context,
        action: A,
        choose: impl FnOnce() -> Selection + Send + 'static,
    ) -> Result<(), DialogError> {
        if self.pending() {
            return Ok(());
        }
        let (send, receive) = mpsc::channel();
        let wake = ctx.clone();
        std::thread::Builder::new()
            .name("beamcraft-file-picker".into())
            .spawn(move || {
                let _ = send.send(choose());
                wake.request_repaint();
            })
            .map_err(|e| DialogError::Failed(format!("could not start the file picker: {e}")))?;
        self.pending = Some((action, receive));
        ctx.request_repaint();
        Ok(())
    }

    pub(crate) fn poll(&mut self) -> Option<(A, Selection)> {
        let (_, receive) = self.pending.as_ref()?;
        let result = match receive.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(DialogError::Failed(
                "the file picker ended without an answer".into(),
            )),
        };
        self.pending.take().map(|(action, _)| (action, result))
    }
}

/// Asks for a folder, starting in `start` when it exists. `Ok(None)` means the dialog was
/// cancelled. This blocks the calling thread until the chooser closes.
pub fn pick_folder(title: &str, start: Option<&Path>) -> Result<Option<PathBuf>, DialogError> {
    let start = start.filter(|p| p.is_dir());
    #[cfg(any(windows, target_os = "macos"))]
    {
        let mut dialog = rfd::FileDialog::new().set_title(title);
        if let Some(dir) = start {
            dialog = dialog.set_directory(dir);
        }
        Ok(dialog.pick_folder())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        system_dialog(title, start, FileChoice::Folder)
    }
}

/// Asks for one file, starting in `start` when it exists. `Ok(None)` means the dialog was
/// cancelled. This blocks the calling thread until the chooser closes.
pub fn pick_file(title: &str, start: Option<&Path>) -> Result<Option<PathBuf>, DialogError> {
    let start = start.filter(|p| p.is_dir());
    #[cfg(any(windows, target_os = "macos"))]
    {
        let mut dialog = rfd::FileDialog::new().set_title(title);
        if let Some(dir) = start {
            dialog = dialog.set_directory(dir);
        }
        Ok(dialog.pick_file())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        system_dialog(title, start, FileChoice::File)
    }
}

/// What the desktop's dialog program is asked to choose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileChoice {
    /// One existing file.
    File,
    /// One existing folder.
    Folder,
}

#[cfg(not(any(windows, target_os = "macos")))]
fn system_dialog(
    title: &str,
    start: Option<&Path>,
    choice: FileChoice,
) -> Result<Option<PathBuf>, DialogError> {
    #[cfg(target_os = "linux")]
    match pollster::block_on(portal_dialog(title, start, choice)) {
        Err(DialogError::Unavailable) => {}
        result => return result,
    }
    desktop_dialog(title, start, choice)
}

#[cfg(target_os = "linux")]
async fn portal_dialog(
    title: &str,
    start: Option<&Path>,
    choice: FileChoice,
) -> Result<Option<PathBuf>, DialogError> {
    use ashpd::desktop::{ResponseError, file_chooser::SelectedFiles};
    use ashpd::{Error, PortalError};

    let start = start.and_then(|path| std::path::absolute(path).ok());
    let result = SelectedFiles::open_file()
        .title(title)
        .directory((choice == FileChoice::Folder).then_some(true))
        .current_folder::<PathBuf>(start)
        .map_err(|error| DialogError::Failed(error.to_string()))?
        .send()
        .await
        .and_then(|request| request.response());
    let files = match result {
        Ok(files) => files,
        Err(
            Error::Response(ResponseError::Cancelled) | Error::Portal(PortalError::Cancelled(_)),
        ) => {
            return Ok(None);
        }
        Err(Error::PortalNotFound(_) | Error::RequiresVersion(..) | Error::Zbus(_)) => {
            return Err(DialogError::Unavailable);
        }
        Err(error) => return Err(DialogError::Failed(error.to_string())),
    };
    let [uri] = files.uris() else {
        return Err(DialogError::Failed(
            "the desktop returned no single path".into(),
        ));
    };
    portal_path(uri.as_str())
        .map(Some)
        .ok_or_else(|| DialogError::Failed("the desktop returned an invalid local path".into()))
}

#[cfg(target_os = "linux")]
fn portal_path(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;

    let path = uri.strip_prefix("file://")?;
    let path = path.strip_prefix("localhost").unwrap_or(path);
    if !path.starts_with('/') || path.len() > 16_384 || path.contains(['?', '#']) {
        return None;
    }
    let bytes: Vec<u8> = percent_encoding::percent_decode_str(path).collect();
    (!bytes.contains(&0)).then(|| PathBuf::from(std::ffi::OsStr::from_bytes(&bytes)))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn desktop_dialog(
    title: &str,
    start: Option<&Path>,
    choice: FileChoice,
) -> Result<Option<PathBuf>, DialogError> {
    use std::process::{Command, Stdio};
    let start = start.and_then(Path::to_str).unwrap_or("");
    let folder = choice == FileChoice::Folder;
    let programs: [(&str, Vec<String>); 2] = [
        (
            "zenity",
            vec![
                "--file-selection".into(),
                if folder {
                    "--directory".into()
                } else {
                    "--file-filter=*.ifc | *.ifc".into()
                },
                format!("--title={title}"),
                format!("--filename={start}/"),
            ],
        ),
        (
            "kdialog",
            vec![
                "--title".into(),
                title.into(),
                if folder {
                    "--getexistingdirectory".into()
                } else {
                    "--getopenfilename".into()
                },
                if start.is_empty() {
                    ".".into()
                } else {
                    start.into()
                },
            ],
        ),
    ];
    for (program, args) in programs {
        let output = match Command::new(program)
            .args(&args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        {
            Ok(output) => output,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(DialogError::Failed(format!("{program}: {}", e.kind()))),
        };
        // Both programs exit with 1 when the dialog is cancelled.
        if output.status.code() == Some(1) {
            return Ok(None);
        }
        if !output.status.success() {
            return Err(DialogError::Failed(format!(
                "{program} exited with {}",
                output.status
            )));
        }
        return Ok(chosen(&output.stdout));
    }
    Err(DialogError::Unavailable)
}

/// The command that shows `dir` in the system's file manager: Explorer on Windows, Finder on
/// macOS, the desktop's `xdg-open` handler elsewhere.
pub fn folder_command(dir: &Path) -> std::process::Command {
    #[cfg(windows)]
    let program = "explorer";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(any(windows, target_os = "macos")))]
    let program = "xdg-open";
    let mut command = std::process::Command::new(program);
    command.arg(dir);
    command
}

/// Shows `dir` in the system's file manager without waiting for it. The reason is returned when
/// the folder is gone or the launcher cannot start; never panics.
pub fn open_folder(dir: &Path) -> Result<(), String> {
    use std::process::Stdio;
    if !dir.is_dir() {
        return Err("the model folder no longer exists".into());
    }
    let dir = std::path::absolute(dir)
        .map_err(|_| "the model folder's path cannot be resolved".to_owned())?;
    let mut command = folder_command(&dir);
    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                format!("no file manager launcher was found ({program})")
            }
            kind => format!("the folder could not be opened ({kind})"),
        })?;
    // The exit status is not read: `explorer` returns 1 even when the folder opened. The child
    // is only waited for, so Unix leaves no zombie behind. When the thread cannot start, the
    // child is dropped unwaited and on Unix its zombie lasts until the window exits; the folder
    // still opens, so that is no failure.
    let _ = std::thread::Builder::new()
        .name("beamcraft-open-folder".into())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(())
}

/// The folder a dialog program printed: its first line, without the line end; `None` when empty.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
fn chosen(stdout: &[u8]) -> Option<PathBuf> {
    let text = String::from_utf8_lossy(stdout);
    let line = text.lines().next()?.trim_end_matches(['\r', '\n']);
    (!line.is_empty()).then(|| PathBuf::from(line))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

    use super::*;

    #[test]
    fn a_waiting_dialog_leaves_the_caller_free_and_returns_only_its_own_result() {
        use std::time::{Duration, Instant};

        let ctx = egui::Context::default();
        let mut picker = Picker::default();
        let (finish, wait) = mpsc::channel();
        let timeout = Duration::from_secs(2);
        picker
            .run(&ctx, "first", move || {
                wait.recv_timeout(timeout).unwrap();
                Ok(Some(PathBuf::from("chosen")))
            })
            .unwrap();
        assert!(picker.pending());
        assert!(picker.poll().is_none());
        picker.run(&ctx, "second", || Ok(None)).unwrap();
        finish.send(()).unwrap();

        let deadline = Instant::now() + timeout;
        let selection = loop {
            if let Some(selection) = picker.poll() {
                break selection;
            }
            assert!(
                Instant::now() < deadline,
                "the picker did not deliver its result"
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(selection, ("first", Ok(Some(PathBuf::from("chosen")))));
        assert!(!picker.pending());
        assert!(picker.poll().is_none());
    }

    #[test]
    fn reads_the_folder_a_dialog_printed() {
        assert_eq!(
            chosen(b"/home/a/Models\n"),
            Some(PathBuf::from("/home/a/Models"))
        );
        assert_eq!(
            chosen(b"/home/a/Model s\r\n"),
            Some(PathBuf::from("/home/a/Model s"))
        );
        assert_eq!(chosen(b"\n"), None);
        assert_eq!(chosen(b""), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn decodes_only_local_file_uris_from_the_portal() {
        use std::os::unix::ffi::OsStrExt;

        assert_eq!(
            portal_path("file:///home/a/M%C3%B3dels%20%23%25"),
            Some(PathBuf::from("/home/a/Módels #%"))
        );
        assert_eq!(
            portal_path("file://localhost/tmp/file%FF"),
            Some(PathBuf::from(std::ffi::OsStr::from_bytes(b"/tmp/file\xff")))
        );
        assert_eq!(portal_path("file://example.com/tmp/file"), None);
        assert_eq!(portal_path("file:///tmp/file?query"), None);
        assert_eq!(portal_path("file:///tmp/file%00"), None);
        assert_eq!(portal_path("https://example.com/file.ifc"), None);
    }

    #[test]
    fn builds_the_file_manager_command() {
        let command = folder_command(Path::new("/m/Model A"));
        #[cfg(windows)]
        assert_eq!(command.get_program(), "explorer");
        #[cfg(target_os = "macos")]
        assert_eq!(command.get_program(), "open");
        #[cfg(not(any(windows, target_os = "macos")))]
        assert_eq!(command.get_program(), "xdg-open");
        // A path with a space stays one argument.
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args, [std::ffi::OsStr::new("/m/Model A")]);
    }

    #[test]
    fn a_missing_folder_is_refused_without_spawning() {
        let missing = std::env::temp_dir().join(format!(
            "beamcraft-open-folder-missing-{}",
            std::process::id()
        ));
        let error = open_folder(&missing).unwrap_err();
        assert!(error.contains("no longer exists"), "{error}");
    }
}
