// SPDX-License-Identifier: MPL-2.0
//! Report validation and conservative scope/platform selection.

use crate::{Result, fail};
use serde::{Deserialize, Serialize};

/// Pinned test runner version.
pub const NEXTEST_VERSION: &str = "0.9.149";
/// Required recorded steps, each occurring exactly once.
pub const STEPS: [&str; 6] = ["format", "clippy", "prepare", "tests", "doctests", "docs"];
/// Delimiter of the machine block in a PR description.
pub const BEGIN: &str = "<!-- beamcraft-test-gate:v1\n";
/// Closing delimiter of the machine block.
pub const END: &str = "\n-->";

/// A supported local operating system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Os {
    /// Native Linux.
    Linux,
    /// Native macOS.
    Macos,
    /// Native Windows.
    Windows,
}
impl Os {
    /// Detects the host OS, refusing unsupported hosts.
    pub fn current() -> Result<Self> {
        match std::env::consts::OS {
            "linux" => Ok(Self::Linux),
            "macos" => Ok(Self::Macos),
            "windows" => Ok(Self::Windows),
            _ => fail("the test gate supports Linux, macOS and Windows"),
        }
    }
    /// GitHub hosted runner label.
    pub const fn runner(self) -> &'static str {
        match self {
            Self::Linux => "ubuntu-latest",
            // macos-latest (macOS 26) leaves this repository's jobs in the acquire queue
            // until they are cancelled; macos-15 is the proven neighbouring pool
            // (macos-icon-acceptance.yml since PR 517, owner override of 2026-11-12).
            Self::Macos => "macos-15",
            Self::Windows => "windows-latest",
        }
    }
    /// Existing partition count on that OS.
    pub const fn shards(self) -> u32 {
        match self {
            Self::Linux => 4,
            Self::Macos => 6,
            Self::Windows => 12,
        }
    }
    /// The two CI operating systems, in stable order.
    pub fn others(self) -> Vec<Self> {
        [Self::Linux, Self::Macos, Self::Windows]
            .into_iter()
            .filter(|os| *os != self)
            .collect()
    }
}

/// The concrete test selection. Automatic selection never appears as coverage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// Every workspace test and its documentation.
    Full,
    /// All targets of the CLI and its model worker, without building UI.
    Cli,
    /// All UI targets, with the matching CLI and worker as runtime prerequisites.
    Ui,
}
impl Scope {
    /// Stable scope name for the launcher and Actions outputs.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Cli => "cli",
            Self::Ui => "ui",
        }
    }

    /// Cargo package-selection arguments; never a test-name filter.
    pub const fn cargo_args(self) -> &'static [&'static str] {
        match self {
            Self::Full => &["--workspace"],
            Self::Cli => &["-p", "beamcraft-cli", "-p", "beamcraft-usd-worker"],
            Self::Ui => &["-p", "beamcraft-ui"],
        }
    }
    /// The mandatory unfiltered local profile.
    pub const fn profile(self) -> &'static str {
        match self {
            Self::Full | Self::Ui => "gate-full",
            Self::Cli => "gate-cli",
        }
    }
    /// Local execution limit in milliseconds, excluding preparation.
    pub const fn budget_ms(self) -> u64 {
        match self {
            Self::Full | Self::Ui => 600_000,
            Self::Cli => 300_000,
        }
    }
}

/// A single supervised command, with its original status and separate execution time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stage {
    /// Stable step name.
    pub name: String,
    /// Actual process exit code; 124 means watchdog expiry, 130 cancellation.
    pub exit_code: i32,
    /// Monotonic elapsed command time.
    pub elapsed_ms: u64,
    /// Whether the watchdog terminated the process tree.
    pub timed_out: bool,
}

/// A successful report is eligible only after all required steps and snapshot validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    /// Wire format version.
    pub version: u32,
    /// Source HEAD before the gate (first merge parent for sync).
    pub commit: String,
    /// Exact tested source tree.
    pub tree: String,
    /// Tested integration base.
    pub base: String,
    /// Second parent for a staged upstream sync; absent for ordinary PRs.
    pub merge_parent: Option<String>,
    /// Native host OS, never supplied by a command-line override.
    pub os: Os,
    /// Host architecture, retained for inspection.
    pub arch: String,
    /// Verification scope.
    pub scope: Scope,
    /// Why the scope was chosen. Older full and CLI reports predate automatic selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_reason: Option<String>,
    /// Developer's assertion for CLI implementation changes, never synthesized.
    pub ui_independent_reason: Option<String>,
    /// Explicit statement of local UI coverage.
    pub ui_tested: bool,
    /// Whether CLI tests ran (every scope before UI-only included them).
    #[serde(default = "legacy_cli_tested")]
    pub cli_tested: bool,
    /// Rust compiler version.
    pub rustc: String,
    /// Cargo version.
    pub cargo: String,
    /// Nextest version.
    pub nextest: String,
    /// Ceiling on Cargo build jobs and nextest test threads when `BEAMCRAFT_GATE_MAX_JOBS` was
    /// set; absent, and omitted from the JSON, when the tools' own defaults applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_jobs: Option<u32>,
    /// Number of runnable selected tests in the prepared inventory.
    pub expected_tests: u64,
    /// Executed test cases in the fresh JUnit report.
    pub executed_tests: u64,
    /// Explicitly ignored cases, retained as visible coverage limits rather than counted passes.
    pub ignored_tests: Vec<String>,
    /// Whether the source remained exactly the same after verification.
    pub source_unchanged: bool,
    /// Required command outcomes.
    pub stages: Vec<Stage>,
}

fn legacy_cli_tested() -> bool {
    true
}

/// Whether a string is a Git SHA-1/SHA-256 object ID, not an option or ref expression.
pub fn oid(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Report {
    /// Validates completeness, counters, time budgets and successful command outcomes.
    pub fn validate(&self) -> Result<()> {
        if self.version != 1
            || !oid(&self.commit)
            || !oid(&self.tree)
            || !oid(&self.base)
            || self.merge_parent.as_deref().is_some_and(|p| !oid(p))
        {
            return fail("unsupported report version or malformed source object ID");
        }
        if self.arch.is_empty()
            || self.arch.len() > 64
            || self.rustc.is_empty()
            || self.cargo.is_empty()
            || self.rustc.len() > 256
            || self.cargo.len() > 256
            || self.nextest.split_whitespace().nth(1) != Some(NEXTEST_VERSION)
            || self.max_jobs == Some(0)
        {
            return fail(
                "missing tool/architecture identity, wrong nextest version or a zero job ceiling",
            );
        }
        if !self.source_unchanged
            || self.expected_tests == 0
            || self.executed_tests != self.expected_tests
        {
            return fail("changed source, empty inventory, or incomplete test execution");
        }
        if self.ignored_tests.len() > 4096 || self.ignored_tests.iter().any(|s| s.len() > 1024) {
            return fail("oversized ignored-test inventory");
        }
        if self.ui_tested != (self.scope != Scope::Cli)
            || self.cli_tested != (self.scope != Scope::Ui)
            || (self.merge_parent.is_some() && self.scope != Scope::Full)
        {
            return fail("inconsistent application coverage or non-full sync report");
        }
        if self.scope == Scope::Ui && self.scope_reason.is_none()
            || self
                .scope_reason
                .as_deref()
                .is_some_and(|s| !valid_reason(s))
        {
            return fail("invalid scope reason");
        }
        if self.scope == Scope::Cli
            && !self.ui_independent_reason.as_deref().map_or_else(
                || self.scope_reason.as_deref() == Some(CLI_LOCAL),
                valid_reason,
            )
        {
            return fail("CLI-only verification needs a UI-independence explanation");
        }
        let prerequisites = (self.scope == Scope::Ui).then_some("ui-binaries");
        if self.stages.len() != STEPS.len() + usize::from(prerequisites.is_some()) {
            return fail("missing or duplicate gate steps");
        }
        for name in STEPS.into_iter().chain(prerequisites) {
            let mut steps = self.stages.iter().filter(|s| s.name == name);
            let Some(step) = steps.next() else {
                return fail(format!("missing gate step: {name}"));
            };
            if steps.next().is_some() || step.exit_code != 0 || step.timed_out {
                return fail(format!("unsuccessful gate step: {name}"));
            }
            let limit = match name {
                "tests" => self.scope.budget_ms(),
                "doctests" => 120_000,
                _ => 2_700_000,
            };
            if step.elapsed_ms > limit {
                return fail(format!("gate step exceeded its budget: {name}"));
            }
        }
        Ok(())
    }
    /// Validates a PR snapshot independently of the report's own eligibility claim.
    pub fn validate_pr(&self, head: &str, base: &str, tree: &str) -> Result<()> {
        self.validate()?;
        if self.merge_parent.is_some()
            || self.commit != head
            || self.base != base
            || self.tree != tree
        {
            return fail("local report is stale for this PR head, base or tree");
        }
        Ok(())
    }
}

pub(crate) fn valid_reason(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 2048
}

/// This evidence applies only to tests and help, never to command implementations.
pub(crate) const CLI_LOCAL: &str = "Only CLI tests or help text changed; UI protocol unchanged";

/// The zone of the worker protocol in the write-zone map.
const WORKER_PROTOCOL: &str = "worker protocol";

/// The write-zone map of `docs/plan/write-zones.md`: each zone with the patterns of its row,
/// spelled as the note spells them. Where two rows name one path the narrower row wins, so
/// the rows stand narrowest first: the worker protocol and the registries over every other
/// row, then the environments over `cli` and `contracts and notes`. A test pins this table
/// to the note, minus the items a path alone cannot decide.
const ZONES: [(&str, &[&str]); 12] = [
    (
        WORKER_PROTOCOL,
        &[
            "crates/commands/src/worker*",
            "apps/beamcraft-cli/src/{report,command_context,session_cmd,script_cmd,view,view_export,view_screenshot}.rs",
            "apps/beamcraft-ui/src/command.rs",
        ],
    ),
    (
        "registries",
        &[
            "registry.rs",
            "apps/beamcraft-cli/COMMANDS.md",
            "ATTRIBUTION.md",
            "Cargo.lock",
        ],
    ),
    ("environments", &["environments/<region>/"]),
    (
        "core",
        &[
            "crates/geom",
            "crates/model",
            "crates/json",
            "crates/kernel",
        ],
    ),
    (
        "platform",
        &[
            "crates/engine",
            "crates/host",
            "crates/session",
            "crates/ifc",
        ],
    ),
    ("store format", &["crates/layer-engine"]),
    ("steel", &["crates/steel/src/{model,kernel,engine,layer}/"]),
    ("commands", &["crates/commands/src/<domain>*"]),
    (
        "cli",
        &[
            "apps/beamcraft-cli/src/<domain>*",
            "apps/beamcraft-cli/src/help/<domain>.rs",
            "apps/beamcraft-cli/tests/<domain>*",
        ],
    ),
    (
        "ui",
        &[
            "apps/beamcraft-ui/src/<domain>*",
            "apps/beamcraft-ui/src/app.rs",
            "apps/beamcraft-ui/src/app/<panel>.rs",
            "apps/beamcraft-ui/tests/<area>.rs",
        ],
    ),
    (
        "gate and CI",
        &["tools/test-gate", "tools/*.sh", ".github/workflows/"],
    ),
    (
        "contracts and notes",
        &["docs/contracts/<id>*.md", "docs/design/<task>.md"],
    ),
];

/// The zone of the write-zone map that owns `path`, named as the note names it: the first row
/// that names the path, which is the narrowest where two do. `None` when no row names it;
/// such a path is written by one pull request at a time.
///
/// The answer comes from the path alone. Three items of the map need the tree and are not
/// derived: a module list is found by its content, and the region of
/// `apps/beamcraft-cli/tests/<region>_*.rs` and `docs/design/<region>-*.md` is a directory of
/// `environments/`. Such a path keeps the zone of the row that names it by path, and has
/// none when no row does.
///
/// # Examples
///
/// ```
/// use beamcraft_test_gate::report::zone;
///
/// assert_eq!(zone("crates/geom/src/lib.rs"), Some("core"));
/// assert_eq!(zone("apps/beamcraft-cli/src/report.rs"), Some("worker protocol"));
/// assert_eq!(zone("Cargo.toml"), None);
/// ```
pub fn zone(path: &str) -> Option<&'static str> {
    ZONES
        .iter()
        .find(|(_, patterns)| patterns.iter().any(|pattern| names(pattern, path)))
        .map(|(zone, _)| *zone)
}

/// Whether one pattern of the map names `path`, by the legend of the note. A word in angle
/// brackets is one path segment, and a word between braces stands for each of its
/// alternatives. A pattern without a slash is a file name at any level. One that ends in a
/// slash names what lies below its directory, and one that ends in a star the entry of its
/// directory and what lies below it. Any other pattern with a word in angle brackets or a
/// star names one file, and its star stays inside that segment. A pattern with neither names
/// a file, or a directory with what lies below it.
fn names(pattern: &str, path: &str) -> bool {
    if let Some((head, rest)) = pattern.split_once('{') {
        return rest.split_once('}').is_some_and(|(words, tail)| {
            words
                .split(',')
                .any(|word| names(&format!("{head}{word}{tail}"), path))
        });
    }
    if !pattern.contains('/') {
        return path.rsplit('/').next() == Some(pattern);
    }
    let below = pattern.ends_with('/');
    let mut parts = pattern.trim_end_matches('/').split('/');
    let mut rest = path;
    let mut part = parts.next().unwrap_or_default();
    for next in parts {
        let Some((segment, tail)) = rest.split_once('/') else {
            return false;
        };
        if !matches(part, segment) {
            return false;
        }
        part = next;
        rest = tail;
    }
    if below {
        rest.split_once('/')
            .is_some_and(|(entry, tail)| !tail.is_empty() && matches(part, entry))
    } else if pattern.ends_with('*') {
        matches(part, rest)
    } else if pattern.contains(['<', '*']) {
        !rest.contains('/') && matches(part, rest)
    } else {
        rest.split('/')
            .next()
            .is_some_and(|entry| matches(part, entry))
    }
}

/// Whether `text` matches one segment of a pattern: text matches itself, `<word>` one
/// non-empty run and `*` any run.
fn matches(pattern: &str, text: &str) -> bool {
    match pattern.chars().next() {
        None => text.is_empty(),
        Some('<') => pattern.split_once('>').is_some_and(|(_, rest)| {
            (1..=text.len()).any(|at| text.get(at..).is_some_and(|tail| matches(rest, tail)))
        }),
        Some('*') => (0..=text.len()).any(|at| {
            text.get(at..)
                .is_some_and(|tail| matches(pattern.get(1..).unwrap_or_default(), tail))
        }),
        _ => {
            let end = pattern.find(['<', '*']).unwrap_or(pattern.len());
            let (literal, rest) = pattern.split_at(end);
            text.strip_prefix(literal)
                .is_some_and(|tail| matches(rest, tail))
        }
    }
}

/// Classify the complete base-to-head path set, not just the last commit.
/// A console implementation needs a separate assertion about UI consumers.
/// The CLI worker protocol files come from the write-zone map (`zone`), which this policy
/// asks about the CLI package only; the rest of the policy is the gate's own, and narrower
/// than the map.
pub fn selection<'a>(
    paths: impl IntoIterator<Item = &'a str>,
    assertion: Option<&str>,
) -> (Scope, &'static str) {
    let mut app = None;
    let mut runtime = false;
    for path in paths {
        if path.ends_with(".md")
            && (path.starts_with("docs/") || !path.contains('/') || path.ends_with("/README.md"))
            && !path.starts_with("docs/contracts/")
            && !matches!(path, "AGENTS.md" | "CLAUDE.md")
        {
            continue;
        }
        let next = if let Some(file) = path.strip_prefix("apps/beamcraft-cli/") {
            if !file.ends_with(".rs") {
                return (Scope::Full, "CLI build settings or unknown input");
            }
            // Dispatch, reply encoding and the screenshot bridge are shared even though they
            // live in the CLI package: the worker protocol row of the write-zone map.
            if zone(path) == Some(WORKER_PROTOCOL) {
                return (Scope::Full, "CLI entry point or shared protocol");
            }
            if !file.starts_with("tests/") && !file.starts_with("src/help/") {
                if !file.starts_with("src/") || file == "src/main.rs" {
                    return (Scope::Full, "CLI entry point or shared protocol");
                }
                runtime = true;
            }
            Scope::Cli
        } else if let Some(file) = path.strip_prefix("apps/beamcraft-ui/") {
            if !ui_local(file) {
                return (Scope::Full, "UI entry point, protocol or unknown input");
            }
            Scope::Ui
        } else {
            return (
                Scope::Full,
                "shared code, contracts, configuration or unknown input",
            );
        };
        if app.replace(next).is_some_and(|prior| prior != next) {
            return (Scope::Full, "both applications changed");
        }
    }
    match app {
        Some(Scope::Ui) => (Scope::Ui, "Only UI presentation or tests changed"),
        Some(Scope::Cli) if !runtime => (Scope::Cli, CLI_LOCAL),
        Some(Scope::Cli) if assertion.is_some_and(|s| valid_reason(s) && s != CLI_LOCAL) => (
            Scope::Cli,
            "CLI implementation with explicit UI independence",
        ),
        Some(Scope::Cli) => (
            Scope::Full,
            "UI independence of CLI implementation not established",
        ),
        _ => (Scope::Full, "no application changes identified"),
    }
}

// Keep new top-level modules conservative: the CLI also drives the window.
fn ui_local(file: &str) -> bool {
    if file.starts_with("tests/") || file.starts_with("src/app/") {
        return file.ends_with(".rs");
    }
    matches!(
        file,
        "src/app.rs"
            | "src/appearance.rs"
            | "src/camera.rs"
            | "src/colour_sets.rs"
            | "src/creation.rs"
            | "src/cut_plane.rs"
            | "src/dialog.rs"
            | "src/dock.rs"
            | "src/drawing.rs"
            | "src/edit.rs"
            | "src/grid.rs"
            | "src/kit.rs"
            | "src/levels.rs"
            | "src/library.rs"
            | "src/panes.rs"
            | "src/preview.rs"
            | "src/props.rs"
            | "src/publish.rs"
            | "src/render.rs"
            | "src/scene.rs"
            | "src/selection.rs"
            | "src/sheet.rs"
            | "src/shell.rs"
            | "src/shortcuts.rs"
            | "src/start.rs"
            | "src/stats.rs"
            | "src/theme.rs"
            | "src/thumbnail.rs"
            | "src/tools.rs"
            | "src/view_overlay.rs"
            | "src/viewport.wgsl"
            | "src/views.rs"
            | "src/work_plane.rs"
    )
}

/// Extracts exactly one bounded machine block, rejecting partial or repeated blocks.
pub fn from_body(body: &str) -> Result<Report> {
    if body.len() > 65_536 || body.matches(BEGIN).count() != 1 {
        return fail("missing or repeated local gate report");
    }
    let (_, rest) = body.split_once(BEGIN).ok_or("missing report marker")?;
    let (json, _) = rest.split_once(END).ok_or("unterminated gate report")?;
    Ok(serde_json::from_str(json)?)
}

/// Inserts/replaces the machine block without discarding any human description.
pub fn with_report(body: &str, report: &Report) -> Result<String> {
    report.validate()?;
    let json = serde_json::to_string_pretty(report)?
        .replace('<', "\\u003c")
        .replace('>', "\\u003e");
    let block = format!("{BEGIN}{json}{END}");
    let result = if body.contains(BEGIN) {
        from_body(body)?;
        let (before, rest) = body.split_once(BEGIN).ok_or("missing marker")?;
        let (_, after) = rest.split_once(END).ok_or("missing end marker")?;
        format!("{before}{block}{after}")
    } else {
        format!("{body}\n\n{block}\n")
    };
    if result.len() > 65_536 {
        return fail("PR description plus report exceeds 64 KiB");
    }
    Ok(result)
}

#[cfg(test)]
mod zone_map {
    #![allow(
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic,
        clippy::unwrap_used
    )]

    use super::{ZONES, names};
    use std::path::Path;

    /// The items of the map that a path alone cannot decide, so the table leaves them out.
    const LEFT_OUT: [&str; 3] = [
        "apps/beamcraft-cli/tests/<region>_*.rs",
        "docs/design/<region>-*.md",
        "the module lists",
    ];

    /// The table of the note as the note writes it: the zone of each row and the items of its
    /// cell of private paths in their order, backticked patterns and plain words alike.
    fn note() -> Vec<(String, Vec<String>)> {
        let text = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/plan/write-zones.md"),
        )
        .unwrap();
        let mut lines = text
            .lines()
            .skip_while(|line| !line.starts_with("| Zone | Private paths | Writers at once |"));
        lines.next();
        let mut rows = Vec::new();
        for line in lines {
            if !line.starts_with('|') {
                break;
            }
            if line.contains("---") {
                continue;
            }
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            let mut items = Vec::new();
            for (at, token) in cells[2].split('`').enumerate() {
                if at % 2 == 1 {
                    items.push(token.to_owned());
                } else {
                    items.extend(
                        token
                            .split([',', ';'])
                            .map(str::trim)
                            .filter(|word| !word.is_empty())
                            .map(str::to_owned),
                    );
                }
            }
            rows.push((cells[1].to_owned(), items));
        }
        rows
    }

    #[test]
    fn the_table_is_the_note() {
        let rows = note();
        assert_eq!(rows.len(), ZONES.len(), "one row of the note for each zone");
        let mut left_out = Vec::new();
        for (zone, items) in &rows {
            let (_, held) = ZONES
                .iter()
                .copied()
                .find(|(name, _)| *name == zone.as_str())
                .unwrap_or_else(|| panic!("the map has no row for {zone}"));
            let derived: Vec<&str> = items
                .iter()
                .filter(|item| !LEFT_OUT.contains(&item.as_str()))
                .map(String::as_str)
                .collect();
            assert_eq!(held, derived, "{zone}");
            left_out.extend(
                items
                    .iter()
                    .filter(|item| LEFT_OUT.contains(&item.as_str()))
                    .cloned(),
            );
        }
        left_out.sort();
        let mut named = LEFT_OUT.map(str::to_owned);
        named.sort();
        assert_eq!(
            left_out, named,
            "each item a path alone cannot decide is in the note"
        );
    }

    #[test]
    fn the_matcher_is_the_legend_of_the_note() {
        for (pattern, path, named) in [
            // A word in angle brackets is one path segment.
            ("a/<word>", "a/b", true),
            ("a/<word>", "a/b/c", false),
            ("a/<word>", "a/", false),
            ("a/<word>.rs", "a/b.rs", true),
            ("a/<word>.rs", "a/b/mod.rs", false),
            ("a/<word>.rs", "a/b.rs/c.rs", false),
            // A star that ends a pattern names the entry of the directory and what lies
            // below it.
            ("a/<word>*", "a/b", true),
            ("a/<word>*", "a/b/c.rs", true),
            ("a/<word>*", "a", false),
            ("a/w*", "a/worker.rs", true),
            ("a/w*", "a/worker/pipe.rs", true),
            ("a/w*", "a/other.rs", false),
            // Any other star stays inside its segment.
            ("a/*.sh", "a/run.sh", true),
            ("a/*.sh", "a/.sh", true),
            ("a/*.sh", "a/run.rs", false),
            ("a/*.sh", "a/inner/run.sh", false),
            ("a/<word>*.md", "a/f04-x.md", true),
            ("a/<word>*.md", "a/f04/x.md", false),
            ("a/<word>-*.md", "a/eu-pack.md", true),
            ("a/<word>-*.md", "a/eupack.md", false),
            // A trailing slash names what lies below the directory.
            ("a/b/", "a/b/c.rs", true),
            ("a/b/", "a/b", false),
            ("a/<word>/", "a/eu/environment.usda", true),
            // A pattern with neither names a file, or a directory with what lies below it.
            ("a/b.rs", "a/b.rs", true),
            ("a/b", "a/b/c.rs", true),
            ("a/b", "a/bc.rs", false),
            // A file name without a directory is the same name at any level.
            ("registry.rs", "registry.rs", true),
            ("registry.rs", "crates/commands/src/registry.rs", true),
            ("registry.rs", "crates/commands/src/registry/mod.rs", false),
            // A word between braces stands for each of its alternatives.
            ("a/{b,c}/", "a/c/d.rs", true),
            ("a/{b,c}/", "a/d.rs", false),
            ("a/b.{rs,md}", "a/b.md", true),
            ("a/b.{rs,md}", "a/b.txt", false),
            // Nothing is a name, and no path is matched in part.
            ("a/b", "", false),
            ("", "a", false),
            ("a/b/c", "a/b", false),
        ] {
            assert_eq!(names(pattern, path), named, "{pattern} names {path}");
        }
    }
}
