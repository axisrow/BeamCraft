// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! V03: the native BeamCraft window and viewport.
//!
//! The plate and member forms submit typed commands to the model worker and reload the accepted
//! revision. See [`tools`] for input handling and [`command`] for execution.
//!
//! The properties panel displays verified readings for selected parts with current, stale or
//! unknown status. A personal workspace can be published after confirmation. See [`props`] and
//! [`publish`].
//!
//! The model library opens when the window is launched without a model argument.
//!
//! The viewport displays the verified store revision supplied by the model worker. It revalidates
//! the view snapshot with [`beamcraft_engine::ViewSnapshot::from_bundle`], derives display-only
//! flat normals and draws each distinct mesh once with an instance per element placement.
//!
//! Units: the model is in millimetres (right-handed, Z up). The scene is re-centred on the
//! engineering bounds in f64 before conversion to f32, so large world coordinates keep their
//! precision on the GPU.

pub mod app;
pub mod appearance;
pub mod camera;
pub mod capture;
pub mod colour_sets;
pub mod command;
pub mod creation;
pub mod cut_plane;
pub mod dialog;
pub mod dock;
pub mod drawing;
pub mod edit;
pub mod exit;
pub mod grid;
pub mod kit;
pub mod levels;
pub mod library;
pub mod metrics;
pub mod panes;
pub mod perf;
pub mod preview;
pub mod props;
pub mod publish;
pub mod render;
pub mod scene;
pub mod screenshot;
pub mod selection;
pub mod selftest;
pub mod sheet;
pub mod shell;
pub mod shortcuts;
pub mod source;
pub mod start;
pub mod stats;
pub mod theme;
pub mod thumbnail;
pub mod tools;
pub mod view_overlay;
pub mod views;
pub mod work_plane;

/// A model rejection with its stable code, message and rule identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejection {
    /// The stable F04 code (`UNSUPPORTED_VERSION`, ...).
    pub code: String,
    /// The operation diagnostic.
    pub message: String,
    /// Domain rule that refused the operation, when available.
    pub rule_id: Option<String>,
}

/// A bounded viewport failure; adapter absence is reported, never replaced by a fake result.
#[derive(Debug)]
pub enum Error {
    /// A caller argument or camera input is out of range or not finite.
    Input(&'static str),
    /// The engine refused the snapshot or one of its meshes.
    View(beamcraft_engine::ViewError),
    /// A model operation returned a rejection: its stable code, message and diagnostics, kept as
    /// they were so a caller of the window (`screenshot-view`) can relay them unchanged
    /// (issue 555 finding 6).
    Rejected(Rejection),
    /// The store has no published revision yet: a normal empty state, not a failure.
    NoRevision,
    /// No native graphics adapter exists.
    NoAdapter,
    /// Graphics device, validation, mapping or completion failure.
    Graphics(String),
    /// A bounded CPU allocation could not be reserved.
    Allocation,
    /// A file or process operation failed.
    Io(std::io::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Input(what) => write!(f, "invalid input: {what}"),
            Self::View(e) => write!(f, "view snapshot refused: {}", e.code().as_str()),
            Self::Rejected(r) => write!(f, "{}: {}", r.code, r.message),
            Self::NoRevision => f.write_str("the store has no revision yet"),
            Self::NoAdapter => f.write_str("no native graphics adapter"),
            Self::Graphics(message) => write!(f, "graphics: {message}"),
            Self::Allocation => f.write_str("allocation refused"),
            Self::Io(e) => write!(f, "I/O: {}", e.kind()),
        }
    }
}

impl std::error::Error for Error {}

impl From<beamcraft_engine::ViewError> for Error {
    fn from(error: beamcraft_engine::ViewError) -> Self {
        Self::View(error)
    }
}

/// Fallibly parses face 0 with the parser epaint uses at font init, which panics on failure.
pub fn check_font(bytes: &[u8]) -> Result<(), Error> {
    skrifa::FontRef::from_index(bytes, 0)
        .map(|_| ())
        .map_err(|_| Error::Input("font file does not parse"))
}

/// JSON string escaping without a serialization dependency.
pub fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
