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
                edit,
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
