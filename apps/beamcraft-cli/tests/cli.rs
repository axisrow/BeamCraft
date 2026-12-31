// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Every real-binary integration suite of the CLI, linked into one test binary.
//!
//! Each suite keeps its own file and becomes a module of the same name, so a suite runs with
//! `cargo test -p beamcraft-cli --test cli -- <suite>::` and a single case with
//! `cargo test -p beamcraft-cli --test cli -- --exact <suite>::<case>`. A new suite file is
//! listed here; `macos_icon` checks the desktop app's icon and stays its own target.

mod support;

mod a13;
mod add_hole;
mod alpha_scenario;
mod alpha_scenario_expanded;
mod appdata_settings;
mod assemblies;
mod attributes;
mod australia_environment;
mod australia_fasteners;
mod australia_materials;
mod bent_plates;
mod bolt_groups;
mod bolt_groups_view;
mod bom;
mod brazil_environment;
mod calc;
mod canada_environment;
mod canada_fasteners;
mod canada_materials;
mod catalog_namespaces;
mod changeset;
mod changeset_base;
mod china_environment;
mod china_fasteners;
mod china_materials;
mod command_evidence;
mod compensation;
mod construction;
mod construction_input;
mod construction_snaps;
mod contour_plates;
mod coordination;
mod coordinator;
mod coordinator_rebase;
mod copy;
mod curved_members;
mod cut_removals;
mod cut_snaps;
mod cut_updates;
mod cuts;
mod deadline;
mod definitions;
mod drawing_codec;
mod drawing_drafting;
mod edge_chamfers;
mod element_filters;
mod environments;
mod europe_environment;
mod europe_fasteners;
mod europe_hollow_environment;
mod europe_materials;
mod export_ifc;
mod f04_cases;
mod f06_cases;
mod f06_member_cases;
mod f10_vocabulary;
mod fastener_geometry;
mod fastener_libraries;
mod firm_layer;
mod grid_geometry;
mod grid_lines;
mod grid_queries;
mod grid_updates;
mod grids;
mod help;
mod history_compact;
mod hole_removals;
mod hole_updates;
mod holes;
mod hostile_usd;
mod ids;
mod ifc_convert;
mod ifc_import;
mod ifc_inspect;
mod ifc_round_trip;
mod ifc_shapes;
mod import_elements;
mod independent_reader;
mod india_environment;
mod india_fasteners;
mod india_materials;
mod inspect_pages;
mod inspection_cache;
mod instance_group;
mod issue_555;
mod levels;
mod libraries;
mod listing_pages;
mod lofted_plates;
mod members;
mod middle_east_environment;
mod model_checks;
mod numbering;
mod numbering_approval;
mod offline_clients;
mod p_degenerate;
mod part_classes;
mod philippines_environment;
mod pick;
mod plate;
mod plate_contour_edits;
mod plate_corners;
mod plate_placement;
mod pmass;
mod polybeam;
mod prim_naming;
mod project_claim;
mod project_environment_warning;
mod publication_evidence;
mod publication_guard;
mod rebase;
mod rebase_receipt;
mod recovery;
mod reference;
mod reference_measure;
mod reference_reader;
mod registry;
mod relocate;
mod representation_levels;
mod resolve;
mod review;
mod revision;
mod russia_environment;
mod russia_fasteners;
mod russia_materials;
mod schedules;
mod schedules_store;
mod script;
mod sections;
mod session;
mod south_africa_environment;
mod south_america_environment;
mod south_america_materials;
mod start;
mod t015_grid_rights;
mod t018_magnetic;
mod task_checks;
mod transform;
mod u19_scopes;
mod undo;
mod update;
mod usa_environment;
mod usa_fasteners;
mod usa_materials;
mod validation_layer;
mod version;
mod video1;
mod view_clipping;
mod view_export;
mod view_presets;
mod view_snapshot;
mod views;
mod weld_grooves;
mod welds;
mod work_planes;
mod workspace;
mod workspace_state;
mod writer_acceptance;

/// With `autotests = false` a suite file missing from the list above would never build or run,
/// so every `tests/*.rs` file must be one of its modules (or the separate `macos_icon` target).
#[test]
fn every_suite_file_is_a_module_of_this_binary() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let listing = std::fs::read_to_string(dir.join("cli.rs")).unwrap();
    let mut suites = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let Some(name) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".rs"))
        else {
            continue;
        };
        if name == "cli" || name == "macos_icon" {
            continue;
        }
        assert!(
            listing.contains(&format!("\nmod {name};\n")),
            "tests/{name}.rs is not a module of tests/cli.rs"
        );
        suites += 1;
    }
    assert!(suites > 0, "no suite file found in {}", dir.display());
}
