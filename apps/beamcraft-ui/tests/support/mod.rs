// SPDX-License-Identifier: MPL-2.0
//! Required real-binary prerequisites; absence is a failed acceptance check.

// A module of the `ui` test binary: the suites' own allows do not reach it. The loud
// isolation verdict below is a deliberate test-support panic.
#![allow(clippy::expect_used, clippy::panic)]
use std::path::{Path, PathBuf};

/// Fails the calling test loudly when the run would touch the user's real application
/// configuration: without an explicit `BEAMCRAFT_CONFIG_DIR` the settings resolve to the
/// real profile, where sibling workers' local runs leave recent entries that decide test
/// outcomes ([issue 841](https://github.com/axisrow/BeamCraft/issues/841)). A machine
/// without a real configuration (CI, a fresh account) is never failed: a CI runner is a
/// fresh account by definition, and a test booted earlier in the same process may have
/// created the default directory there already, so the guard decides only on real local
/// machines (`CI` set) or with an explicit `BEAMCRAFT_CONFIG_DIR`.
pub fn isolated_config() {
    let on_ci = std::env::var_os("CI").is_some_and(|value| !value.is_empty());
    if on_ci {
        return;
    }
    let unset = std::env::var_os("BEAMCRAFT_CONFIG_DIR").is_none_or(|value| value.is_empty());
    if unset
        && session::settings::default_dir().is_some_and(|dir| dir.try_exists().unwrap_or(false))
    {
        panic!(
            "set BEAMCRAFT_CONFIG_DIR to a fresh empty directory: this test must not read the real application config"
        );
    }
}

/// One random value per process boot, for fixture directory names. A pid alone is not unique
/// across runs — the OS recycles pids, and a directory left behind by a killed process then
/// collides with a later run whose counter restarted at zero (a known collision class). A
/// process-wide random nonce cannot collide with any other boot. Every fixture names its
/// directories through this nonce before any child spawns, so it is also where the
/// configuration-isolation check ([`isolated_config`]) runs.
pub fn boot_nonce() -> u64 {
    isolated_config();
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
