// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Workspace publication confirmation and presentation. The window displays the model worker's
//! result or refusal. A missing write reply leaves the result unknown until the workspace is read.
//!
//! The workspace does not record where the published store is, so the window needs `--published
//! ROOT` next to `--workspace DIR` to publish; without both, Publish is off and says why.

use crate::props::RevisionStamp;
use crate::tools::ToolError;
use beamcraft_commands::worker::{WorkspacePublished, WorkspaceStatus};
use beamcraft_commands::workspace::Target;
use std::path::{Path, PathBuf};

/// What an accepted publication reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Published {
    /// The published revision that holds the draft's content.
    pub revision: RevisionStamp,
    /// True when an already applied publication was replayed.
    pub replayed: bool,
}

impl From<WorkspacePublished> for Published {
    fn from(published: WorkspacePublished) -> Self {
        Self {
            revision: published.revision.into(),
            replayed: published.replayed,
        }
    }
}

/// Publication status from the engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// False when the published head moved since the workspace was forked (a publish is then
    /// refused by the engine).
    pub base_is_current: bool,
    /// Draft revisions not yet published.
    pub unsent_revisions: u64,
    /// The draft head's sequence number.
    pub draft_sequence: u64,
    /// The published head's sequence number.
    pub published_sequence: u64,
}

impl Status {
    /// A one-line summary for the panel.
    pub fn summary(&self) -> String {
        let base = if self.base_is_current {
            "the published head has not moved since the fork"
        } else {
            "the published head moved since the fork (a publish is refused; there is no merge)"
        };
        format!(
            "{} unsent draft revision(s); draft sequence {}, published sequence {}; {base}.",
            self.unsent_revisions, self.draft_sequence, self.published_sequence
        )
    }
}

impl From<WorkspaceStatus> for Status {
    fn from(status: WorkspaceStatus) -> Self {
        Self {
            base_is_current: status.base_is_current,
            unsent_revisions: status.unsent_revisions,
            draft_sequence: status.draft_sequence,
            published_sequence: status.published_sequence,
        }
    }
}

/// Where a publication is in its confirm, run, result cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Nothing asked.
    Idle,
    /// The confirm dialog is open; nothing has run.
    Confirming,
    /// Publication is running.
    Running,
}

/// The Publish action's state machine. Publishing runs only after the dialog is confirmed.
#[derive(Debug, Clone)]
pub struct Publisher {
    published: Option<PathBuf>,
    workspace: Option<PathBuf>,
    phase: Phase,
    /// The result of the last publication or the last status read.
    pub note: Option<Result<String, String>>,
    /// The last status the engine reported.
    pub status: Option<Status>,
}

impl Publisher {
    /// A publisher for the window's workspace directory and the published store, when given.
    pub fn new(published: Option<PathBuf>, workspace: Option<PathBuf>) -> Self {
        Self {
            published,
            workspace,
            phase: Phase::Idle,
            note: None,
            status: None,
        }
    }

    /// The phase.
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// The published store and workspace directory, or why publishing is not available.
    pub fn target(&self) -> Result<(&Path, &Path), &'static str> {
        match (&self.published, &self.workspace) {
            (Some(published), Some(workspace)) => Ok((published, workspace)),
            (_, None) => Err(
                "Publishing needs a personal workspace: open the window with --workspace DIR --published ROOT.",
            ),
            (None, Some(_)) => Err(
                "Publishing needs the published store the workspace was forked from: add --published ROOT.",
            ),
        }
    }

    /// Opens the confirm dialog. Refused when publishing is not available or one is in progress.
    pub fn request(&mut self) -> Result<(), &'static str> {
        self.target()?;
        if self.phase != Phase::Idle {
            return Err("a publication is already in progress");
        }
        self.phase = Phase::Confirming;
        Ok(())
    }

    /// Closes the dialog without running anything.
    pub fn cancel(&mut self) {
        if self.phase == Phase::Confirming {
            self.phase = Phase::Idle;
        }
    }

    /// The model stores for an operation on the workspace.
    pub fn operation_target(&self) -> Option<Target> {
        let (published, workspace) = self.target().ok()?;
        Some(Target {
            published: published.to_path_buf(),
            workspace: workspace.to_path_buf(),
        })
    }

    /// Confirms the dialog, returning the model stores to publish and moving to `Running`.
    pub fn confirm(&mut self) -> Option<Target> {
        if self.phase != Phase::Confirming {
            return None;
        }
        let target = self.operation_target()?;
        self.phase = Phase::Running;
        self.note = None;
        Some(target)
    }

    /// Ends the run and records its result or the engine's refusal.
    pub fn finish(&mut self, result: Result<Published, ToolError>) {
        self.phase = Phase::Idle;
        self.note = Some(match result {
            Ok(published) if published.replayed => Ok(format!(
                "Already published: revision {} holds the draft (nothing was written).",
                published.revision.label()
            )),
            Ok(published) => Ok(format!(
                "Published the workspace as revision {}.",
                published.revision.label()
            )),
            Err(error) if error.code == "OUTCOME_UNKNOWN" => {
                Err(format!("Publication outcome is unknown: {error}"))
            }
            Err(error) => Err(format!(
                "Publication refused, nothing was published: {error}"
            )),
        });
    }

    /// Records the outcome of a status read. A failed read never overwrites the publication's
    /// own result or refusal: the status read retries with the next refresh, while the publish
    /// outcome is the answer the user is waiting for (issue 569 item 16).
    pub fn set_status(&mut self, result: Result<Status, ToolError>) {
        match result {
            Ok(status) => self.status = Some(status),
            Err(error) => {
                self.status = None;
                if self.note.is_none() {
                    self.note = Some(Err(format!("workspace status: {error}")));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn both() -> Publisher {
        Publisher::new(Some("P".into()), Some("W".into()))
    }

    fn publication(replayed: bool) -> Published {
        Published {
            revision: RevisionStamp {
                revision_id: "r7".into(),
                sequence: 7,
                manifest_digest: "0123456789abcdef".into(),
            },
            replayed,
        }
    }

    #[test]
    fn publishing_needs_a_workspace_and_its_published_store() {
        let mut none = Publisher::new(None, None);
        assert!(none.request().unwrap_err().contains("--workspace DIR"));
        let mut only_workspace = Publisher::new(None, Some("W".into()));
        assert!(
            only_workspace
                .request()
                .unwrap_err()
                .contains("--published")
        );
        let mut only_store = Publisher::new(Some("P".into()), None);
        assert!(only_store.request().is_err());
        assert_eq!(only_store.phase(), Phase::Idle);
        assert!(only_store.confirm().is_none());
    }

    #[test]
    fn only_a_confirmed_dialog_runs_and_cancel_runs_nothing() {
        let mut p = both();
        assert!(p.confirm().is_none(), "nothing runs without a dialog");
        p.request().unwrap();
        assert_eq!(p.phase(), Phase::Confirming);
        assert!(p.request().is_err(), "one dialog at a time");
        p.cancel();
        assert_eq!(p.phase(), Phase::Idle);
        assert!(p.confirm().is_none());
        p.request().unwrap();
        assert_eq!(
            p.confirm().unwrap(),
            Target {
                published: "P".into(),
                workspace: "W".into(),
            }
        );
        assert_eq!(p.phase(), Phase::Running);
        assert!(p.confirm().is_none(), "no second run while running");
        assert!(p.request().is_err());
        p.cancel();
        assert_eq!(p.phase(), Phase::Running, "cancel does not stop a run");
        p.finish(Ok(publication(false)));
        assert_eq!(p.phase(), Phase::Idle);
        assert!(p.note.clone().unwrap().unwrap().starts_with("Published"));
    }

    #[test]
    fn the_panel_distinguishes_replay_and_an_unknown_publication_outcome() {
        let mut p = both();
        p.finish(Ok(publication(true)));
        assert!(
            p.note
                .take()
                .unwrap()
                .unwrap()
                .starts_with("Already published")
        );
        p.finish(Err(ToolError::local(
            "OUTCOME_UNKNOWN",
            "reload the workspace",
        )));
        assert_eq!(
            p.note.take().unwrap().unwrap_err(),
            "Publication outcome is unknown: reload the workspace"
        );
    }

    #[test]
    fn a_refusal_shows_the_message_without_the_code_and_changes_nothing_else() {
        let error = ToolError::local(
            "BASE_REVISION_MISMATCH",
            "the published head moved since the workspace was forked",
        );
        let mut p = both();
        p.request().unwrap();
        p.confirm().unwrap();
        p.finish(Err(error));
        assert_eq!(p.phase(), Phase::Idle);
        let shown = p.note.clone().unwrap().unwrap_err();
        assert!(
            shown.contains("the published head moved") && shown.contains("nothing was published")
        );
        assert!(!shown.contains("BASE_REVISION_MISMATCH"));
        // The dialog can be opened again: there is no conflict resolution to run instead.
        assert!(p.request().is_ok());
    }

    #[test]
    fn the_status_is_read_as_reported() {
        let mut p = both();
        p.set_status(Ok(WorkspaceStatus {
            base_is_current: false,
            unsent_revisions: 2,
            draft_sequence: 5,
            published_sequence: 4,
        }
        .into()));
        let status = p.status.as_ref().unwrap();
        assert!(status.summary().contains("moved since the fork"));
        assert_eq!(
            (
                status.unsent_revisions,
                status.draft_sequence,
                status.published_sequence
            ),
            (2, 5, 4)
        );
        p.set_status(Err(ToolError::local("NOT_FOUND", "x")));
        assert!(p.status.is_none() && p.note.is_some());
    }
}
