// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Native assembly editing and selection removal from a worker-only installation.

#![allow(clippy::unwrap_used)]

use beamcraft_commands::assembly::Edit;
use beamcraft_commands::part_creation::{NewPart, Outline, Shape};
use beamcraft_commands::worker::{
    DeleteSelection, EditAssembly, assemblies_at, create_part_at, delete_selection_at,
    edit_assembly_at,
};
use beamcraft_host::control::{Cancellation, Control};
use beamcraft_model::{ErrorCode, id::ElementId};
use std::path::Path;

#[test]
fn assemblies_can_be_edited_and_their_parts_deleted_without_the_cli() {
    let ui = Path::new(env!("CARGO_BIN_EXE_beamcraft-ui"));
    let installed = crate::support::worker_for(ui);
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "native-assemblies-{}",
        crate::support::boot_nonce()
    ));
    let store = root.join("model");
    std::fs::create_dir_all(&store).unwrap();
    let worker = root.join(installed.file_name().unwrap());
    std::fs::copy(installed, &worker).unwrap();
    assert!(
        !root
            .join(format!("beamcraft{}", std::env::consts::EXE_SUFFIX))
            .exists()
    );

    let control = || Control::new(None, Cancellation::default()).unwrap();
    let make_plate = || {
        create_part_at(
            &worker,
            NewPart {
                store: store.clone(),
                actor: None,
                name: None,
                class: 1,
                material: None,
                plane: None,
                shape: Shape::Plate {
                    outline: Outline::Rectangle {
                        width_mm: 300.0,
                        length_mm: 250.0,
                    },
                    thickness_mm: 12.0,
                    thickness_side: None,
                },
            },
            &control(),
        )
        .unwrap()
        .id
    };
    let [a, b, c, d] = std::array::from_fn(|_| make_plate());
    let commit = |edit| {
        edit_assembly_at(
            &worker,
            EditAssembly {
                store: store.clone(),
                actor: None,
                edits: vec![edit],
            },
            &control(),
        )
    };
    let remove = |ids| {
        delete_selection_at(
            &worker,
            DeleteSelection {
                store: store.clone(),
                actor: None,
                ids,
            },
            &control(),
        )
        .unwrap()
    };
    let list = || assemblies_at(&worker, store.clone(), &control()).unwrap();

    let first = ElementId::parse("019a7bf0-0000-7000-8000-000000000001").unwrap();
    commit(Edit::Create {
        id: first,
        name: "Two parts".into(),
    })
    .unwrap();
    commit(Edit::Attach {
        assembly: first,
        part: a,
    })
    .unwrap();
    commit(Edit::Attach {
        assembly: first,
        part: b,
    })
    .unwrap();
    commit(Edit::Detach { part: b }).unwrap();
    commit(Edit::Attach {
        assembly: first,
        part: b,
    })
    .unwrap();
    commit(Edit::SetMain {
        assembly: first,
        part: a,
    })
    .unwrap();
    assert_eq!(
        commit(Edit::Detach { part: a }).unwrap_err().code,
        ErrorCode::DependencyConflict
    );
    assert_eq!(list().first().unwrap().main, Some(a));
    let planned = beamcraft_commands::worker::plan_views_at(
        &worker,
        store.clone(),
        "Shop".into(),
        beamcraft_commands::view::construction::StoreConstruction::Assembly {
            part: b,
            sides: beamcraft_commands::view::construction::AssemblySides::Four,
        },
        &control(),
    )
    .unwrap();
    assert_eq!(
        planned
            .iter()
            .map(|view| view.name.as_str())
            .collect::<Vec<_>>(),
        ["Shop front", "Shop top", "Shop end", "Shop 3d"]
    );
    assert_eq!(remove(vec![a]).id, a);
    assert!(list().is_empty());

    let second = ElementId::parse("019a7bf0-0000-7000-8000-000000000002").unwrap();
    commit(Edit::Create {
        id: second,
        name: "Three parts".into(),
    })
    .unwrap();
    for part in [b, c, d] {
        commit(Edit::Attach {
            assembly: second,
            part,
        })
        .unwrap();
    }
    commit(Edit::SetMain {
        assembly: second,
        part: b,
    })
    .unwrap();
    remove(vec![b]);
    let rows = list();
    let row = rows.first().unwrap();
    assert_eq!(row.id, second);
    assert_eq!(row.main, Some(c.min(d)));
    assert_eq!(row.parts, vec![c.min(d), c.max(d)]);
    assert_eq!(remove(vec![second]).id, second);
    assert!(list().is_empty());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_welded_and_bolted_assembly_is_deleted_whole_in_one_undo_step() {
    use beamcraft_commands::bolt::GroupInput;
    use beamcraft_commands::history::Direction;
    use beamcraft_commands::worker::{
        BoltEdit, EditBoltGroup, HistoryScope, HistoryStep, NewWeld, WeldPath, bolt_groups_at,
        create_weld_at, edit_bolt_group_at, step_history_at, welds_at,
    };
    use steel::model::command::{BoltSpacing, WeldContour, WeldLocation, WeldSide, WeldType};
    use steel::model::fastener::{HoleMode, HoleType};

    let worker = crate::support::worker_for(Path::new(env!("CARGO_BIN_EXE_beamcraft-ui")));
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("delete-connected-{}", crate::support::boot_nonce()));
    let store = root.join("model");
    std::fs::create_dir_all(&store).unwrap();
    let control = || Control::new(None, Cancellation::default()).unwrap();
    let [a, b, c] = std::array::from_fn(|_| {
        create_part_at(
            &worker,
            NewPart {
                store: store.clone(),
                actor: None,
                name: None,
                class: 1,
                material: None,
                plane: None,
                shape: Shape::Plate {
                    outline: Outline::Rectangle {
                        width_mm: 300.0,
                        length_mm: 250.0,
                    },
                    thickness_mm: 12.0,
                    thickness_side: None,
                },
            },
            &control(),
        )
        .unwrap()
        .id
    });
    let weld = |main, secondary, location| {
        create_weld_at(
            &worker,
            NewWeld {
                store: store.clone(),
                actor: None,
                name: "W".into(),
                main,
                secondary,
                weld_type: WeldType::Fillet,
                size_mm: Some(5.0),
                groove: None,
                location,
                side: WeldSide::Arrow,
                path: WeldPath::None,
                all_around: false,
                contour: WeldContour::None,
            },
            &control(),
        )
        .unwrap()
        .id
    };
    // The workshop weld puts its parts into an assembly; the site weld joins a plate that stays.
    weld(a, b, WeldLocation::Workshop);
    weld(b, c, WeldLocation::Site);
    edit_bolt_group_at(
        &worker,
        EditBoltGroup {
            store: store.clone(),
            actor: None,
            name: "Holes".into(),
            input: GroupInput {
                parts: vec![a, c],
                point1_mm: [50.0, 100.0, 0.0],
                point2_mm: [250.0, 100.0, 0.0],
                plane_normal_mm: [0.0, 0.0, 1.0],
                rotation_rad: 0.0,
                on_plane_mm: 0.0,
                depth_mm: 0.0,
                cut_depth_mm: None,
                offset_start_mm: 0.0,
                spacing: BoltSpacing::Spacings(vec![100.0]),
                row_spacings_mm: None,
                washer_under_head: None,
                washer_under_nut: None,
                length: None,
                hole_mode: Some(HoleMode::Only),
                hole_clearance_mm: None,
                hole_diameter_mm: Some(22.0),
                hole_type: Some(HoleType::Round),
            },
            edit: BoltEdit::Create(None),
        },
        &control(),
    )
    .unwrap();
    let counts = || {
        (
            assemblies_at(&worker, store.clone(), &control())
                .unwrap()
                .len(),
            welds_at(&worker, store.clone(), &control())
                .unwrap()
                .welds
                .len(),
            bolt_groups_at(&worker, store.clone(), &control())
                .unwrap()
                .groups
                .len(),
        )
    };
    assert_eq!(counts(), (1, 2, 1));
    let remove = |ids| {
        delete_selection_at(
            &worker,
            DeleteSelection {
                store: store.clone(),
                actor: None,
                ids,
            },
            &control(),
        )
    };

    // A refusal in the middle keeps the assembly, its connections and its parts.
    let missing = ElementId::parse("019a7bf0-0000-7000-8000-0000000000ff").unwrap();
    assert_eq!(
        remove(vec![a, b, missing]).unwrap_err().code,
        ErrorCode::NotFound
    );
    assert_eq!(counts(), (1, 2, 1));

    let undo = || {
        step_history_at(
            &worker,
            HistoryStep {
                scope: HistoryScope::Project(store.clone()),
                direction: Direction::Undo,
            },
            &control(),
        )
        .unwrap()
    };
    // The assembly alone takes its workshop weld; its parts, the site weld and the bolts stay.
    let assembly = assemblies_at(&worker, store.clone(), &control()).unwrap()[0].id;
    remove(vec![assembly]).unwrap();
    assert_eq!(counts(), (0, 1, 1));
    undo();
    assert_eq!(counts(), (1, 2, 1));
    remove(vec![assembly, a, b]).unwrap();
    assert_eq!(counts(), (0, 0, 0));
    undo();

    remove(vec![a, b]).unwrap();
    assert_eq!(counts(), (0, 0, 0));
    undo();
    assert_eq!(counts(), (1, 2, 1), "one undo restores the whole selection");
    // The plate that was only connected stays, without its connections.
    remove(vec![a, b]).unwrap();
    assert_eq!(remove(vec![c]).unwrap().id, c);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_new_assembly_with_its_parts_is_one_revision_and_one_undo_step() {
    use beamcraft_commands::history::Direction;
    use beamcraft_commands::worker::{HistoryScope, HistoryStep, step_history_at};

    let worker = crate::support::worker_for(Path::new(env!("CARGO_BIN_EXE_beamcraft-ui")));
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("assembly-gesture-{}", crate::support::boot_nonce()));
    let store = root.join("model");
    std::fs::create_dir_all(&store).unwrap();
    let control = || Control::new(None, Cancellation::default()).unwrap();
    let [a, b, c] = std::array::from_fn(|_| {
        create_part_at(
            &worker,
            NewPart {
                store: store.clone(),
                actor: None,
                name: None,
                class: 1,
                material: None,
                plane: None,
                shape: Shape::Plate {
                    outline: Outline::Rectangle {
                        width_mm: 300.0,
                        length_mm: 250.0,
                    },
                    thickness_mm: 12.0,
                    thickness_side: None,
                },
            },
            &control(),
        )
        .unwrap()
        .id
    });
    let gesture = |edits| {
        edit_assembly_at(
            &worker,
            EditAssembly {
                store: store.clone(),
                actor: None,
                edits,
            },
            &control(),
        )
    };
    let undo = || {
        step_history_at(
            &worker,
            HistoryStep {
                scope: HistoryScope::Project(store.clone()),
                direction: Direction::Undo,
            },
            &control(),
        )
        .unwrap();
    };
    let list = || assemblies_at(&worker, store.clone(), &control()).unwrap();
    let id = ElementId::parse("019a7bf0-0000-7000-8000-000000000003").unwrap();
    let create = vec![
        Edit::Create {
            id,
            name: "Frame".into(),
        },
        Edit::Attach {
            assembly: id,
            part: a,
        },
        Edit::SetMain {
            assembly: id,
            part: a,
        },
        Edit::Attach {
            assembly: id,
            part: b,
        },
    ];

    // A refused edit at the end leaves nothing of the gesture behind.
    let missing = ElementId::parse("019a7bf0-0000-7000-8000-0000000000ff").unwrap();
    let mut refused = create.clone();
    refused.push(Edit::Attach {
        assembly: id,
        part: missing,
    });
    assert_eq!(gesture(refused).unwrap_err().code, ErrorCode::NotFound);
    assert!(list().is_empty());
    assert_eq!(
        gesture(Vec::new()).unwrap_err().code,
        ErrorCode::InvalidArgument
    );

    let created = gesture(create).unwrap();
    assert_eq!(
        created.id, b,
        "the reply names the subject of the last edit"
    );
    let rows = list();
    let row = rows.first().unwrap();
    assert_eq!((row.id, row.main), (id, Some(a)));
    assert_eq!(row.parts, vec![a.min(b), a.max(b)]);

    // Moving the main part to a new member and taking the old one out is one step too.
    gesture(vec![
        Edit::Attach {
            assembly: id,
            part: c,
        },
        Edit::SetMain {
            assembly: id,
            part: c,
        },
        Edit::Detach { part: a },
    ])
    .unwrap();
    assert_eq!(list().first().unwrap().main, Some(c));
    undo();
    assert_eq!(
        list().first().unwrap().main,
        Some(a),
        "one undo per gesture"
    );
    undo();
    assert!(
        list().is_empty(),
        "one undo takes the whole new assembly back"
    );
    std::fs::remove_dir_all(root).unwrap();
}
