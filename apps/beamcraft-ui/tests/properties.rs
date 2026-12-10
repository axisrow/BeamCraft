// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// Contributor-original synthetic plates and members, MPL-2.0.

//! V06.1 end to end: a property edit made through the properties editor's command building and
//! reply parsing, run against the real `beamcraft` binary, saves exactly what the same
//! `update-element` typed by hand saves; a stale reading is detected against the head the
//! window reads and is never edited; an engine refusal reaches the panel with the CLI's code and
//! publishes nothing. Publish uses the model worker with the same workspace rules as the CLI.
//! The CLI and worker binaries next to this package's binary are required; missing prerequisites fail
//! (`cargo test --workspace` builds it).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use beamcraft_engine::query::pick::SelectionFilter;
use beamcraft_host::control::Cancellation;
use beamcraft_json::{Json, Limits};
use beamcraft_ui::command;
use beamcraft_ui::edit::Ray;
use beamcraft_ui::props::{Properties, State};
use beamcraft_ui::publish::{Phase, Publisher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

const PLATE: &str = "019a7bf0-0000-7000-8000-00000000b001";
const BEAM: &str = "019a7bf0-0000-7000-8000-00000000b002";

use crate::support;

fn cli() -> Option<PathBuf> {
    support::cli(Path::new(env!("CARGO_BIN_EXE_beamcraft-ui")))
}

struct Stores {
    root: PathBuf,
}

impl Stores {
    fn new() -> Self {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("v06-1-tests")
            .join(format!(
                "run-{}-{}",
                crate::support::boot_nonce(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("ui")).unwrap();
        std::fs::create_dir_all(root.join("hand")).unwrap();
        Self { root }
    }
    fn ui(&self) -> PathBuf {
        self.root.join("ui")
    }
    fn hand(&self) -> PathBuf {
        self.root.join("hand")
    }
    fn workspace(&self) -> PathBuf {
        self.root.join("workspace")
    }
}

impl Drop for Stores {
    fn drop(&mut self) {
        assert!(self.root.is_absolute() && self.root.file_name().is_some());
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn by_hand(cli: &Path, args: &[&str]) -> (i32, Json) {
    let output = Command::new(cli).args(args).output().unwrap();
    let body = beamcraft_json::decode(&output.stdout, &Limits::DEFAULT).unwrap();
    (output.status.code().unwrap(), body)
}

fn ok(cli: &Path, args: &[&str]) -> Json {
    let (code, body) = by_hand(cli, args);
    assert_eq!(code, 0, "{args:?}: {body:?}");
    body
}

fn at<'a>(json: &'a Json, path: &[&str]) -> &'a Json {
    path.iter().fold(json, |j, k| j.get(k).unwrap())
}

fn text(json: &Json, path: &[&str]) -> String {
    at(json, path).string().unwrap().to_owned()
}

fn s(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// A plate and a beam with fixed ids, and the digests of a steel and of a heavier material.
struct Fixture {
    steel: String,
    heavy: String,
}

fn fixture(cli: &Path, store: &Path) -> Fixture {
    let store = s(store);
    let steel = text(
        &ok(
            cli,
            &[
                "define-material",
                "--store",
                store,
                "--density",
                "7850",
                "--grade",
                "S355",
            ],
        ),
        &["definition", "digest"],
    );
    let heavy = text(
        &ok(
            cli,
            &[
                "define-material",
                "--store",
                store,
                "--density",
                "9000",
                "--grade",
                "Heavy",
            ],
        ),
        &["definition", "digest"],
    );
    let profile = text(
        &ok(
            cli,
            &[
                "define-profile",
                "--store",
                store,
                "--width",
                "200",
                "--height",
                "300",
            ],
        ),
        &["definition", "digest"],
    );
    ok(
        cli,
        &[
            "create-plate",
            "--store",
            store,
            "--width",
            "1000",
            "--length",
            "500",
            "--thickness",
            "10",
            "--name",
            "P1",
            "--material-digest",
            &steel,
            "--new-id",
            PLATE,
        ],
    );
    ok(
        cli,
        &[
            "create-member",
            "--store",
            store,
            "--kind",
            "beam",
            "--start",
            "0,0,0",
            "--end",
            "3000,0,0",
            "--profile-digest",
            &profile,
            "--name",
            "B1",
            "--new-id",
            BEAM,
        ],
    );
    Fixture { steel, heavy }
}

/// One element as `inspect-elements` reports it: every property, quantity and digest of it.
fn element(cli: &Path, store: &Path, id: &str) -> String {
    let reply = ok(cli, &["inspect-elements", "--store", s(store)]);
    for key in ["plates", "members"] {
        for e in at(&reply, &[key]).array().unwrap() {
            if text(e, &["element_id"]) == id {
                return format!("{e:?}");
            }
        }
    }
    panic!("element {id} not found");
}

fn head(cli: &Path, store: &Path) -> String {
    text(
        &ok(cli, &["open-revision", "--store", s(store)]),
        &["revision_id"],
    )
}

/// Reads properties, fills the form, previews and commits the typed operation.
fn edit_properties(
    worker: &Path,
    store: &Path,
    id: &str,
    fill: impl FnOnce(&mut Properties),
) -> Result<beamcraft_ui::edit::Edited, beamcraft_ui::tools::ToolError> {
    let mut props = Properties::default();
    let details = command::element_details(worker, store, id)?;
    props.observe_head(Some(details.revision.clone()));
    props.load(id, Ok(details));
    fill(&mut props);
    props.preview(store).unwrap();
    let edit = props.begin_commit(store).unwrap();
    let result = command::commit_property(worker, edit);
    props.finish();
    result
}

#[test]
fn a_click_selects_what_is_on_screen_with_one_element_lookup() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    let store = stores.ui();
    fixture(&cli, &store);
    // A pick through the plate's centre from above hits it; a ray into the sky does not. The
    // The viewport picks on its snapshot and requests the light report and full properties
    // together from the worker.
    let reply = ok(&cli, &["inspect-elements", "--store", s(&store)]);
    let element = &at(&reply, &["snapshot", "elements"]).array().unwrap()[0];
    let corner = |json: &Json| -> [f64; 3] {
        let axis = json.array().unwrap();
        [
            axis[0].float().unwrap(),
            axis[1].float().unwrap(),
            axis[2].float().unwrap(),
        ]
    };
    let min = corner(at(element, &["world_min_mm"]));
    let max = corner(at(element, &["world_max_mm"]));
    let centre = [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0];
    let ray = |origin: [f64; 3], direction: [f64; 3]| Ray { origin, direction };
    let snapshot = support::load_store(&store).unwrap();
    let installed = support::worker_for(&cli);
    let worker = stores.root.join(installed.file_name().unwrap());
    std::fs::copy(installed, &worker).unwrap();
    let cancel = Cancellation::default();
    let selected = command::select(
        &worker,
        &store,
        &snapshot,
        &ray([centre[0], centre[1], max[2] + 1000.0], [0.0, 0.0, -1.0]),
        &cancel,
        SelectionFilter::ALL,
        None,
        None,
        None,
    )
    .unwrap()
    .unwrap();
    assert_eq!(selected.id, PLATE);
    let info = selected.info.unwrap();
    assert_eq!(info.name, "P1");
    // The two halves of the lookup read one reply and agree with a separate lookup.
    assert_eq!(
        selected.details,
        command::element_details(&worker, &store, PLATE)
    );
    let details = selected.details.unwrap();
    assert_eq!(details.info(), info);
    let accepted = at(&reply, &["plates"])
        .array()
        .unwrap()
        .iter()
        .find(|entry| text(entry, &["element_id"]) == PLATE)
        .unwrap();
    assert_eq!(
        details.thickness_mm,
        Some(
            at(accepted, &["dimensions_mm", "thickness"])
                .float()
                .unwrap()
        )
    );
    assert_eq!(
        details.quantities.volume_mm3,
        Some(
            at(accepted, &["quantities", "volume", "mm3"])
                .float()
                .unwrap()
        )
    );
    assert_eq!(
        details.revision.manifest_digest,
        snapshot.pin().revision().to_string()
    );
    // A ray into the sky hits nothing.
    assert!(
        command::select(
            &worker,
            &store,
            &snapshot,
            &ray([centre[0], centre[1], max[2] + 1000.0], [0.0, 0.0, 1.0]),
            &cancel,
            SelectionFilter::ALL,
            None,
            None,
            None,
        )
        .unwrap()
        .is_none()
    );
    // A missing element is NOT_FOUND for both halves of the lookup, for an id no revision can
    // hold alike.
    let gone = command::element_details(&worker, &store, "019a7bf0-0000-7000-8000-0000000000ff");
    assert_eq!(gone.unwrap_err().code, "NOT_FOUND");
    assert_eq!(
        command::element_info(&worker, &store, "gone")
            .unwrap_err()
            .code,
        "NOT_FOUND"
    );
}

#[test]
fn a_property_edit_saves_exactly_what_update_element_by_hand_saves() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    let ui = fixture(&cli, &stores.ui());
    let hand = fixture(&cli, &stores.hand());
    assert_eq!((&ui.steel, &ui.heavy), (&hand.steel, &hand.heavy));
    assert_eq!(
        element(&cli, &stores.ui(), PLATE),
        element(&cli, &stores.hand(), PLATE)
    );

    let installed = support::worker_for(&cli);
    let worker = stores.root.join(installed.file_name().unwrap());
    std::fs::copy(installed, &worker).unwrap();
    assert!(!stores.root.join(cli.file_name().unwrap()).exists());
    let edited = edit_properties(&worker, &stores.ui(), PLATE, |p| {
        p.form.name = "Gusset".into();
        p.form.material = Some(ui.heavy.clone());
        p.form.thickness = "12.5".into();
        p.form.translation = ["100".into(), "-20.5".into(), "300".into()];
    })
    .unwrap();
    assert_eq!(edited.element_id.as_deref(), Some(PLATE));
    let hand_store = stores.hand();
    let typed = ok(
        &cli,
        &[
            "update-element",
            "--store",
            s(&hand_store),
            "--id",
            PLATE,
            "--name",
            "Gusset",
            "--material-digest",
            &ui.heavy,
            "--thickness",
            "12.5",
            "--translation",
            "100,-20.5,300",
        ],
    );
    assert_eq!(text(&typed, &["outcome"]), "element_updated");
    assert_eq!(
        element(&cli, &stores.ui(), PLATE),
        element(&cli, &stores.hand(), PLATE)
    );
    assert_eq!(
        edited.sequence.to_string(),
        text(&typed, &["revision", "sequence"])
    );
    // The new values are the engine's, not the form's: read back.
    let details =
        command::element_details(&support::worker_for(&cli), &stores.ui(), PLATE).unwrap();
    assert_eq!(details.name, "Gusset");
    assert_eq!(details.thickness_mm, Some(12.5));
    assert_eq!(details.translation_mm, [100.0, -20.5, 300.0]);
    assert_eq!(details.material.as_deref(), Some(ui.heavy.as_str()));
    assert_eq!(details.quantities.mass_status.as_deref(), Some("current"));

    // Apply the same member changes in both adapters.
    edit_properties(&worker, &stores.ui(), BEAM, |p| {
        p.form.name = "Beam 7".into();
        p.form.material = Some(ui.steel.clone());
        p.form.translation = ["0".into(), "250".into(), "0".into()];
    })
    .unwrap();
    ok(
        &cli,
        &[
            "update-element",
            "--store",
            s(&hand_store),
            "--id",
            BEAM,
            "--name",
            "Beam 7",
            "--material-digest",
            &ui.steel,
            "--translation",
            "0,250,0",
        ],
    );
    assert_eq!(
        element(&cli, &stores.ui(), BEAM),
        element(&cli, &stores.hand(), BEAM)
    );

    // An explicit cleared material is preserved across the worker transport.
    edit_properties(&worker, &stores.ui(), PLATE, |p| p.form.material = None).unwrap();
    ok(
        &cli,
        &[
            "update-element",
            "--store",
            s(&hand_store),
            "--id",
            PLATE,
            "--material-digest",
            "none",
        ],
    );
    assert_eq!(
        element(&cli, &stores.ui(), PLATE),
        element(&cli, &stores.hand(), PLATE)
    );
}

#[test]
fn a_reading_older_than_the_head_is_stale_and_is_never_edited() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    fixture(&cli, &stores.ui());
    let ui = stores.ui();
    let mut props = Properties::default();
    props.load(
        PLATE,
        command::element_details(&support::worker_for(&cli), &ui, PLATE),
    );
    let listed = support::definitions(&ui).unwrap().head.unwrap();
    // The reading and the listing name the same revision.
    let read = props.details().unwrap().revision.clone();
    assert_eq!(read, listed);
    props.observe_head(Some(listed));
    assert_eq!(props.state(), Some(State::Current));
    props.form.name = "Late".into();
    props.preview(&ui).unwrap();

    // Someone else edits another element: the head moves, the reading is stale.
    ok(
        &cli,
        &[
            "update-element",
            "--store",
            s(&ui),
            "--id",
            BEAM,
            "--name",
            "Elsewhere",
        ],
    );
    props.observe_head(support::definitions(&ui).unwrap().head);
    let Some(State::Stale { read, head: newest }) = props.state() else {
        panic!("expected stale");
    };
    assert!(newest.sequence > read.sequence);
    assert!(
        !props.can_commit(&ui),
        "a staged edit is not committed on a stale reading"
    );
    assert!(props.preview(&ui).is_err());
    let before = head(&cli, &ui);

    // Re-reading makes it current again.
    props.load(
        PLATE,
        command::element_details(&support::worker_for(&cli), &ui, PLATE),
    );
    assert_eq!(props.state(), Some(State::Current));
    assert_eq!(head(&cli, &ui), before, "reading publishes nothing");
}

#[test]
fn an_unreadable_element_is_unknown_and_an_engine_refusal_publishes_nothing() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    fixture(&cli, &stores.ui());
    let ui = stores.ui();
    // An id the revision does not hold, or a store that is not readable, is unknown.
    let missing = "019a7bf0-0000-7000-8000-00000000b0ff";
    let mut props = Properties::default();
    props.load(
        missing,
        command::element_details(&support::worker_for(&cli), &ui, missing),
    );
    assert!(matches!(props.state(), Some(State::Unknown { .. })));
    assert!(props.details().is_none());
    assert!(props.prepare(&ui).is_err());
    let nowhere = stores.root.join("nowhere");
    let mut props = Properties::default();
    props.load(
        PLATE,
        command::element_details(&support::worker_for(&cli), &nowhere, PLATE),
    );
    assert!(matches!(props.state(), Some(State::Unknown { .. })));

    // A material the store does not define passes the window's checks and is the engine's refusal.
    let before = head(&cli, &ui);
    let unknown_material = "0".repeat(64);
    let error = edit_properties(&support::worker_for(&cli), &ui, PLATE, |p| {
        p.form.material = Some(unknown_material.clone());
    })
    .unwrap_err();
    let hand = stores.hand();
    fixture(&cli, &hand);
    let (code, body) = by_hand(
        &cli,
        &[
            "update-element",
            "--store",
            s(&hand),
            "--id",
            PLATE,
            "--material-digest",
            &unknown_material,
        ],
    );
    assert_ne!(code, 0);
    assert_eq!(error.code, text(&body, &["code"]));
    assert_eq!(error.message, text(&body, &["message"]));
    assert_eq!(head(&cli, &ui), before, "a refused edit publishes nothing");
}

#[test]
fn workspace_publication_runs_with_only_the_worker_and_shows_its_refusals() {
    let Some(cli) = cli() else { return };
    let stores = Stores::new();
    let worker_name = format!("beamcraft-usd-worker{}", std::env::consts::EXE_SUFFIX);
    let worker = stores.root.join(&worker_name);
    std::fs::copy(cli.with_file_name(&worker_name), &worker).unwrap();
    assert!(
        !worker
            .with_file_name(format!("beamcraft{}", std::env::consts::EXE_SUFFIX))
            .exists()
    );
    let published = stores.ui();
    fixture(&cli, &published);
    let workspace = stores.workspace();
    ok(
        &cli,
        &[
            "create-workspace",
            "--store",
            s(&published),
            "--workspace-dir",
            s(&workspace),
        ],
    );
    let mut publisher = Publisher::new(Some(published.clone()), Some(workspace.clone()));
    let status = command::workspace_status(&worker, publisher.operation_target().unwrap()).unwrap();
    assert_eq!(status.unsent_revisions, 0);

    // Nothing to publish is the engine's refusal, shown; the dialog ran the command once.
    publisher.request().unwrap();
    let target = publisher.confirm().unwrap();
    let refused = command::publish(&worker, target).unwrap_err();
    assert_eq!(refused.code, "INVALID_ARGUMENT");
    let refused_message = refused.message.clone();
    publisher.finish(Err(refused));
    let shown = publisher.note.clone().unwrap().unwrap_err();
    assert!(shown.contains(&refused_message));
    assert!(!shown.contains("INVALID_ARGUMENT"));
    assert_eq!(publisher.phase(), Phase::Idle);

    // An edit made in the workspace through the properties editor, then published.
    let published_before = element(&cli, &published, PLATE);
    let result = edit_properties(&worker, &workspace, PLATE, |p| {
        p.form.name = "Edited".into()
    });
    result.unwrap();
    assert_eq!(element(&cli, &published, PLATE), published_before);
    let status = command::workspace_status(&worker, publisher.operation_target().unwrap()).unwrap();
    assert_eq!((status.unsent_revisions, status.base_is_current), (1, true));
    publisher.request().unwrap();
    let target = publisher.confirm().unwrap();
    let done = command::publish(&worker, target).unwrap();
    assert!(!done.replayed);
    publisher.finish(Ok(done.clone()));
    assert!(publisher.note.clone().unwrap().is_ok());
    assert_eq!(
        element(&cli, &published, PLATE),
        element(&cli, &workspace, PLATE),
        "the published element is the workspace's"
    );
    let published_head = ok(&cli, &["open-revision", "--store", s(&published)]);
    assert_eq!(
        text(&published_head, &["revision_id"]),
        done.revision.revision_id
    );

    // The published head moves behind the workspace's back: a second publish is refused and only
    // displayed; nothing is merged and the published head stays where it was.
    let result = edit_properties(&worker, &workspace, BEAM, |p| p.form.name = "Mine".into());
    result.unwrap();
    ok(
        &cli,
        &[
            "update-element",
            "--store",
            s(&published),
            "--id",
            BEAM,
            "--name",
            "Theirs",
        ],
    );
    let status = command::workspace_status(&worker, publisher.operation_target().unwrap()).unwrap();
    assert!(!status.base_is_current);
    let before = head(&cli, &published);
    publisher.request().unwrap();
    let target = publisher.confirm().unwrap();
    let refused = command::publish(&worker, target).unwrap_err();
    assert_eq!(refused.code, "BASE_REVISION_MISMATCH");
    let refused_message = refused.message.clone();
    publisher.finish(Err(refused));
    let shown = publisher.note.clone().unwrap().unwrap_err();
    assert!(shown.contains(&refused_message));
    assert!(!shown.contains("BASE_REVISION_MISMATCH"));
    assert_eq!(head(&cli, &published), before);
}

#[test]
fn named_level_assignment_changes_only_the_relationship_and_can_be_reset_or_removed() {
    let cli = cli().expect("build beamcraft-cli before the property acceptance suite");
    let stores = Stores::new();
    let store = stores.ui();
    fixture(&cli, &store);
    let level = "01990000-0000-7000-8000-000000007546";
    ok(
        &cli,
        &[
            "create-level",
            "--store",
            s(&store),
            "--new-id",
            level,
            "--name",
            "First floor",
            "--elevation",
            "3500",
        ],
    );
    let before = ok(&cli, &["inspect-elements", "--store", s(&store)]);
    let details = command::element_details(&support::worker_for(&cli), &store, PLATE).unwrap();
    assert_eq!(
        details.levels,
        vec![(level.into(), "First floor".into(), 3500.0)]
    );
    let mut draft = Properties::default();
    draft.load(PLATE, Ok(details.clone()));
    draft.observe_head(Some(details.revision.clone()));
    let pin = head(&cli, &store);
    draft.form.level = Some(level.into());
    draft.load(PLATE, Ok(details)); // Reset reloads values, never executes a command.
    assert_eq!(draft.form.level, None);
    assert_eq!(head(&cli, &store), pin);
    let worker = support::worker_for(&cli);
    edit_properties(&worker, &store, PLATE, |props| {
        props.form.level = Some(level.into())
    })
    .unwrap();
    let after = ok(&cli, &["inspect-elements", "--store", s(&store)]);
    let plate = |reply: &Json| {
        at(reply, &["plates"])
            .array()
            .unwrap()
            .iter()
            .find(|p| text(p, &["element_id"]) == PLATE)
            .unwrap()
            .clone()
    };
    let old = plate(&before);
    let new = plate(&after);
    assert_eq!(text(&new, &["level"]), level);
    for key in ["mesh_digest", "placement", "stored_quantities"] {
        assert_eq!(
            old.get(key).unwrap(),
            new.get(key).unwrap(),
            "assigning a level must preserve {key}"
        );
    }
    edit_properties(&worker, &store, PLATE, |props| props.form.level = None).unwrap();
    assert_eq!(
        command::element_details(&support::worker_for(&cli), &store, PLATE)
            .unwrap()
            .level,
        None
    );
}

#[test]
fn a_typed_property_batch_publishes_once_and_abandons_a_refused_edit() {
    use beamcraft_commands::worker::{
        Properties as Patch, PropertyBatch, PropertyChange, UpdatePart, property_batch_at,
    };
    use beamcraft_host::control::Control;
    use beamcraft_model::{ErrorCode, id::ElementId};

    let cli = cli().expect("built beamcraft CLI");
    let worker = support::worker_for(&cli);
    let stores = Stores::new();
    let store = stores.ui();
    fixture(&cli, &store);
    let details = |id| command::element_details(&worker, &store, id).unwrap();
    let before = details(PLATE);
    let update = |id, class| {
        PropertyChange::Part(Box::new(UpdatePart {
            store: store.clone(),
            actor: None,
            id: ElementId::parse(id).unwrap(),
            properties: Patch {
                class: Some(class),
                ..Patch::default()
            },
        }))
    };
    let batch = |expected_manifest, changes| PropertyBatch {
        store: store.clone(),
        expected_manifest,
        changes,
    };
    let control = || Control::new(Some(120_000), Cancellation::default()).unwrap();
    let accepted = property_batch_at(
        &worker,
        batch(
            before.revision.manifest_digest.clone(),
            vec![update(PLATE, 7), update(BEAM, 8)],
        ),
        &control(),
    )
    .unwrap();
    assert_eq!(accepted.sequence, before.revision.sequence + 1);
    assert_eq!(details(PLATE).class, 7);
    assert_eq!(details(BEAM).class, 8);

    let refused = property_batch_at(
        &worker,
        batch(
            accepted.manifest.clone(),
            vec![
                update(PLATE, 9),
                update("019a7bf0-0000-7000-8000-00000000b099", 10),
            ],
        ),
        &control(),
    )
    .unwrap_err();
    assert_eq!(refused.code, ErrorCode::NotFound);
    assert_eq!(details(PLATE).class, 7);
    assert_eq!(details(PLATE).revision.sequence, accepted.sequence);

    let stale = property_batch_at(
        &worker,
        batch(before.revision.manifest_digest, vec![update(PLATE, 11)]),
        &control(),
    )
    .unwrap_err();
    assert_eq!(stale.code, ErrorCode::BaseRevisionMismatch);
    assert_eq!(details(PLATE).class, 7);
}
