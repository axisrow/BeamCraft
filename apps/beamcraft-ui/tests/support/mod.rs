// SPDX-License-Identifier: MPL-2.0
//! Required real-binary prerequisites; absence is a failed acceptance check.

// A module of the `ui` test binary: the suites' own allows do not reach it.
#![allow(clippy::expect_used)]
use std::path::{Path, PathBuf};

/// One random value per process boot, for fixture directory names. A pid alone is not unique
/// across runs — the OS recycles pids, and a directory left behind by a killed process then
/// collides with a later run whose counter restarted at zero (a known collision class). A
/// process-wide random nonce cannot collide with any other boot.
pub fn boot_nonce() -> u64 {
    use std::hash::{BuildHasher, RandomState};
    static NONCE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *NONCE.get_or_init(|| RandomState::new().hash_one(0u64))
}

/// Resolves the real CLI adjacent to the UI executable or fails the test explicitly.
pub fn cli(ui: &Path) -> Option<PathBuf> {
    let parent = ui.parent().expect("required CLI location has no parent");
    let cli = parent.join(format!("beamcraft{}", std::env::consts::EXE_SUFFIX));
    assert!(
        cli.is_file(),
        "required CLI binary is missing; build beamcraft-cli before UI acceptance"
    );
    Some(cli)
}

/// Resolves the model worker beside either test client.
pub fn worker_for(client: &Path) -> PathBuf {
    let name = format!("beamcraft-usd-worker{}", std::env::consts::EXE_SUFFIX);
    let worker = client.with_file_name(name);
    assert!(
        worker.is_file(),
        "build beamcraft-usd-worker before UI acceptance"
    );
    worker
}

pub fn load_store(store: &Path) -> Result<beamcraft_engine::ViewSnapshot, beamcraft_ui::Error> {
    beamcraft_ui::source::load_store_at(
        &worker_for(Path::new(env!("CARGO_BIN_EXE_beamcraft-ui"))),
        store,
    )
}

pub fn refresh_store(
    store: &Path,
    known: &beamcraft_ui::source::Known,
    overlay: Option<&beamcraft_ui::colour_sets::Overlay>,
) -> beamcraft_ui::source::Reloaded {
    beamcraft_ui::source::refresh_store_at(
        &worker_for(Path::new(env!("CARGO_BIN_EXE_beamcraft-ui"))),
        store,
        known,
        overlay,
    )
}

pub fn definitions(
    store: &Path,
) -> Result<beamcraft_ui::tools::Definitions, beamcraft_ui::tools::ToolError> {
    refresh_store(store, &beamcraft_ui::source::Known::default(), None).definitions
}

#[test]
#[should_panic(expected = "required CLI binary is missing")]
fn a_missing_cli_is_a_failed_check_not_a_successful_skip() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let ui = std::env::temp_dir()
        .join(format!("beamcraft-absent-cli-{}-{nonce}", boot_nonce()))
        .join("beamcraft-ui");
    let _ = cli(&ui);
}
