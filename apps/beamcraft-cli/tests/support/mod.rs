// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Mechanical real-binary fixtures; domain expectations stay in each integration suite.

// Suites that share only the JSON accessors never touch the fixture. Test-only setup code fails
// the calling test on any setup error, as each suite's own helpers do.
#![allow(dead_code, clippy::panic, clippy::unwrap_used)]

use beamcraft_json::{Json, Limits};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    process::Command,
};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// One random value per process boot, for fixture directory names. A pid alone is not unique
/// across runs — the OS recycles pids, and a directory left behind by a killed process then
/// collides with a later run whose counter restarted at zero (a known collision class). A
/// process-wide random nonce cannot collide with any other boot.
pub(crate) fn boot_nonce() -> u64 {
    use std::hash::{BuildHasher, RandomState};
    static NONCE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *NONCE.get_or_init(|| RandomState::new().hash_one(0u64))
}

/// A contributor-original synthetic IFC4 steel file: one column over an I-shape profile
/// with the designation `HEA200`, one rotated beam over a circular hollow profile.
pub(crate) fn synthetic_steel_ifc() -> String {
    [
        "ISO-10303-21;",
        "HEADER;",
        "FILE_DESCRIPTION(('synthetic steel delivery'),'2;1');",
        "FILE_NAME('steel.ifc','2026-12-21T00:00:00',('study'),('apibim'),'none',\
         'beamcraft import tests','');",
        "FILE_SCHEMA(('IFC4'));",
        "ENDSEC;",
        "DATA;",
        "#1=IFCPROJECT('0YvucVMOX9kw8jhtQ9abcd',*,$,$,$,$,$,(#2),#3);",
        "#2=IFCGEOMETRICREPRESENTATIONCONTEXT($,'Model',3,1.E-05,#4,$);",
        "#3=IFCUNITASSIGNMENT((#5));",
        "#4=IFCAXIS2PLACEMENT3D(#6,$,$);",
        "#5=IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.);",
        "#6=IFCCARTESIANPOINT((0.,0.,0.));",
        "#20=IFCCOLUMN('1Anr5VMOX0PO8jvHqZabcd',*,'C-1',$,$,#21,#22,$,.NOTDEFINED.);",
        "#21=IFCLOCALPLACEMENT($,#23);",
        "#22=IFCPRODUCTDEFINITIONSHAPE($,$,(#24));",
        "#23=IFCAXIS2PLACEMENT3D(#6,$,$);",
        "#24=IFCSHAPEREPRESENTATION(#2,'Body','SweptSolid',(#25));",
        "#25=IFCEXTRUDEDAREASOLID(#26,$,#27,3000.);",
        "#26=IFCISHAPEPROFILEDEF(.AREA.,'HEA200',$,200.,190.,6.5,10.,8.);",
        "#27=IFCDIRECTION((0.,0.,1.));",
        "#30=IFCBEAM('2Bnr5VMOX0PO8jvHqZabcd',*,'B-1',$,$,#31,#32,$,.NOTDEFINED.);",
        "#31=IFCLOCALPLACEMENT($,#33);",
        "#32=IFCPRODUCTDEFINITIONSHAPE($,$,(#34));",
        "#33=IFCAXIS2PLACEMENT3D(#35,#36,#37);",
        "#34=IFCSHAPEREPRESENTATION(#2,'Body','SweptSolid',(#38));",
        "#38=IFCEXTRUDEDAREASOLID(#39,$,#27,2500.);",
        "#39=IFCCIRCLEHOLLOWPROFILEDEF(.AREA.,'CHS219',$,109.5,8.);",
        "#35=IFCCARTESIANPOINT((10.,20.,30.));",
        "#36=IFCDIRECTION((0.,0.,1.));",
        "#37=IFCDIRECTION((0.,1.,0.));",
        "ENDSEC;",
        "END-ISO-10303-21;",
        "",
    ]
    .join("\n")
}

/// Spawns without a fixture need an empty directory too. Nextest runs one case
/// per process, while libtest can run multiple cases on separate threads.
/// A process-wide static leaks one directory per invocation and shares mutable
/// settings between libtest threads.
pub(crate) fn process_config_dir() -> PathBuf {
    struct Config(PathBuf);
    impl Drop for Config {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    thread_local! {
        static DIR: Config = {
            let dir = std::env::temp_dir().join(format!(
                "beamcraft-test-config-{}-{}",
                boot_nonce(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            Config(dir)
        };
    }
    DIR.with(|dir| dir.0.clone())
}

pub(crate) struct StoreFixture {
    pub(crate) root: PathBuf,
}

impl StoreFixture {
    pub(crate) fn new(suite: &str) -> Self {
        steel::layer::install();
        let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(suite);
        fs::create_dir_all(&base).unwrap();
        for _ in 0..1024 {
            let root = base.join(format!(
                "e2e-{}-{}",
                boot_nonce(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&root) {
                Ok(()) => {
                    let fixture = Self { root };
                    fs::create_dir(fixture.root.join("store")).unwrap();
                    return fixture;
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("cannot reserve fixture directory: {error}"),
            }
        }
        panic!("fixture directory retry limit exhausted");
    }

    pub(crate) fn run(&self, command: &str, extra: &[&str]) -> (i32, Json) {
        Self::run_in(self.root.join("store").to_str().unwrap(), command, extra)
    }

    /// Spawns one real CLI process over the store `store`, pinning `BEAMCRAFT_CONFIG_DIR`
    /// to the process's fresh empty configuration directory: no spawn ever reads the
    /// user's real application data, whose settings would make font-dependent exports
    /// machine-dependent (issue 954 review; the firm_layer pattern).
    pub(crate) fn run_in(store: &str, command: &str, extra: &[&str]) -> (i32, Json) {
        let mut args = vec![command, "--store", store];
        args.extend_from_slice(extra);
        let output = Command::new(env!("CARGO_BIN_EXE_beamcraft"))
            .args(&args)
            .env("BEAMCRAFT_CONFIG_DIR", process_config_dir())
            .output()
            .unwrap();
        let body = beamcraft_json::decode(&output.stdout, &Limits::DEFAULT).unwrap();
        (output.status.code().unwrap(), body)
    }
}

impl Drop for StoreFixture {
    fn drop(&mut self) {
        assert!(self.root.is_absolute() && self.root.file_name().is_some());
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// One scripted command line: its tokens and the process exit the answer must carry
/// (`0` for an accepted command, `2` for a typed refusal, `130` for a cancellation).
#[derive(Clone)]
pub(crate) struct Scripted {
    args: Vec<String>,
    exit: i32,
}

impl Scripted {
    fn line(args: &[&str], exit: i32) -> Self {
        Self {
            args: args.iter().map(|token| (*token).to_owned()).collect(),
            exit,
        }
    }

    /// A command expected to succeed.
    pub(crate) fn ok(args: &[&str]) -> Self {
        Self::line(args, 0)
    }

    /// A command expected to be refused.
    pub(crate) fn refused(args: &[&str]) -> Self {
        Self::line(args, 2)
    }

    /// A command expected to answer `cancelled`.
    pub(crate) fn cancelled(args: &[&str]) -> Self {
        Self::line(args, 130)
    }
}

impl StoreFixture {
    /// Runs the lines as one `run-script` invocation over the store at `dir`, asserting
    /// the summary's outcome and every line's exit code; returns each command's reply in
    /// order. A script must not end with an open batch, so the summary carries exactly
    /// one reply entry per line.
    pub(crate) fn script(&self, dir: &Path, lines: &[Scripted]) -> Vec<Json> {
        isolated_script_lines(&self.root, dir.to_str().unwrap(), lines)
    }
}

/// Keep the same empty, fixture-private application directory for both direct and
/// scripted commands. Removing the variable would silently select the user's home.
/// An explicit `--config-dir` still takes precedence.
pub(crate) fn cli(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_beamcraft"));
    command.env("BEAMCRAFT_CONFIG_DIR", root.join("empty-config"));
    command
}

// Keep both previous entry points through the next upstream sync. Callers
// landing in a clean merge get an actionable deprecation diagnostic.
#[deprecated(note = "use isolated_script_lines for fixture-private settings")]
#[allow(dead_code)]
pub(crate) fn script_lines(root: &Path, store: &str, lines: &[Scripted]) -> Vec<Json> {
    isolated_script_lines(root, store, lines)
}

#[deprecated(note = "use isolated_script_lines to avoid falling back to the user's settings")]
#[allow(dead_code)]
pub(crate) fn script_lines_without_config(
    root: &Path,
    store: &str,
    lines: &[Scripted],
) -> Vec<Json> {
    isolated_script_lines(root, store, lines)
}

/// The shared `run-script` driver: encodes the lines as one script file under `root`,
/// runs one real invocation over the store `store`, asserts the summary's outcome and
/// every line's exit code, and returns each command's reply in order.
pub(crate) fn isolated_script_lines(root: &Path, store: &str, lines: &[Scripted]) -> Vec<Json> {
    let file = root.join(format!("script-{}", NEXT.fetch_add(1, Ordering::Relaxed)));
    let entries = lines
        .iter()
        .map(|line| {
            Json::Array(
                line.args
                    .iter()
                    .map(|token| Json::text(token.as_str()))
                    .collect(),
            )
        })
        .collect();
    fs::write(
        &file,
        Json::Array(entries).encode(&Limits::DEFAULT).unwrap(),
    )
    .unwrap();
    let output = cli(root)
        .args([
            "run-script",
            "--store",
            store,
            "--file",
            file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "run-script itself failed: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let summary = beamcraft_json::decode(&output.stdout, &Limits::DEFAULT).unwrap();
    assert_eq!(text(&summary, "outcome"), "script_complete");
    assert_eq!(
        at(&summary, &["commands"]).unsigned().unwrap(),
        lines.len() as u64,
        "one reply entry per scripted line"
    );
    let replies = list(&summary, "replies");
    let exits: Vec<i32> = replies
        .iter()
        .map(|entry| at(entry, &["exit"]).unsigned().unwrap() as i32)
        .collect();
    let expected: Vec<i32> = lines.iter().map(|line| line.exit).collect();
    assert_eq!(exits, expected, "the summary's exits follow the script");
    replies
        .iter()
        .map(|entry| at(entry, &["reply"]).clone())
        .collect()
}

/// The string value at `key`, failing the test when the key is absent or not a string.
pub(crate) fn text(json: &Json, key: &str) -> String {
    json.get(key)
        .unwrap_or_else(|_| panic!("{key} missing from {json:?}"))
        .string()
        .unwrap()
        .to_owned()
}

/// The bytes of one layer of the head revision, read from the store's blobs. The layer
/// list is the `open-revision` answer: command replies carry only `layer_count`, never
/// the list (issue 865).
pub(crate) fn head_layer(store: &Path, name: &str) -> Vec<u8> {
    head_layer_where(store, &|l| text(l, "name") == name)
}

/// [`head_layer`] by a predicate over a layer entry, for callers that pick a derived
/// layer by its name pattern rather than one fixed name.
pub(crate) fn head_layer_where(store: &Path, named: &dyn Fn(&Json) -> bool) -> Vec<u8> {
    let (_, opened) = StoreFixture::run_in(store.to_str().unwrap(), "open-revision", &[]);
    let digest = list(&opened, "layers")
        .iter()
        .find(|l| named(l))
        .map(|l| text(l, "digest"))
        .unwrap_or_else(|| panic!("the head lists no matching layer: {opened:?}"));
    fs::read(store.join("blobs").join(&digest[..2]).join(&digest)).unwrap()
}

/// The value at a `path` of nested keys, failing the test when a step is absent.
pub(crate) fn at<'a>(json: &'a Json, path: &[&str]) -> &'a Json {
    path.iter().fold(json, |j, k| j.get(k).unwrap())
}

/// The array at `key`, failing the test when the key is absent or not an array.
pub(crate) fn list<'a>(json: &'a Json, key: &str) -> &'a [Json] {
    at(json, &[key]).array().unwrap()
}
