// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// Contributor-original synthetic IFC text, MPL-2.0.

//! `import-ifc` end to end through the real CLI binary: a synthetic steel delivery imports
//! into a new project as one revision with its members, a retried operation replays, a
//! re-import refuses the members it would duplicate, a refused member is a listed loss,
//! and the destination options stay exclusive.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use crate::support::{self, StoreFixture, at};

use beamcraft_json::Json;
use std::fs;
use std::process::Command;

/// A contributor-original synthetic IFC4 steel file: one column over an I-shape profile
/// with the designation `HEA200`, one rotated beam over a circular hollow profile.
fn steel_file() -> String {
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

fn write_source(fixture: &StoreFixture, name: &str, text: &str) -> String {
    let path = fixture.root.join(name);
    fs::write(&path, text).unwrap();
    path.to_str().unwrap().to_owned()
}

/// Runs the CLI with `args` (no store prefix: the import names its own destination) and
/// decodes the JSON reply. The config directory is this process's fresh empty one: no
/// spawn reads the user's real application data.
fn run(args: &[&str]) -> (i32, Json) {
    let output = Command::new(env!("CARGO_BIN_EXE_beamcraft"))
        .args(args)
        .env("BEAMCRAFT_CONFIG_DIR", support::process_config_dir())
        .output()
        .unwrap();
    let body = beamcraft_json::decode(&output.stdout, &beamcraft_json::Limits::DEFAULT).unwrap();
    (output.status.code().unwrap(), body)
}

#[test]
fn a_steel_file_imports_into_a_new_project_as_one_revision() {
    let fixture = StoreFixture::new("ifc-import");
    let source = write_source(&fixture, "steel.ifc", &steel_file());
    let parent = fixture.root.to_str().unwrap().to_owned();
    let (code, body) = run(&[
        "import-ifc",
        "--source",
        &source,
        "--parent",
        &parent,
        "--name",
        "steel",
    ]);
    assert_eq!(code, 0, "{body:?}");
    assert_eq!(text(&body, &["outcome"]), "ifc_imported");
    assert_eq!(text(&body, &["source", "schema"]), "IFC4");
    assert_eq!(number(&body, &["counts", "imported"]), "2");
    assert_eq!(number(&body, &["counts", "beams"]), "1");
    assert_eq!(number(&body, &["counts", "columns"]), "1");
    assert_eq!(number(&body, &["counts", "skipped"]), "0");
    assert_eq!(number(&body, &["counts", "profiles_published"]), "2");
    assert_eq!(at(&body, &["losses"]).array().unwrap().len(), 0);
    let members = at(&body, &["members"]).array().unwrap();
    assert_eq!(members.len(), 2);
    // The column keeps its designation and its world axis from the section plane's
    // origin along the extrusion.
    assert_eq!(text(&members[0], &["kind"]), "column");
    assert_eq!(text(&members[0], &["designation"]), "HEA200");
    assert!(
        !at(&members[0], &["profile_from_catalogue"])
            .boolean()
            .unwrap()
    );
    let axis = at(&members[0], &["axis_world_mm"]).array().unwrap();
    assert_eq!(
        at(&axis[1], &[]).array().unwrap()[2],
        Json::Number("3000".into())
    );
    // The store holds the members as inspectable elements of the project.
    let store = fixture.root.join("steel").to_str().unwrap().to_owned();
    let (code, body) = StoreFixture::run_in(&store, "inspect-elements", &[]);
    assert_eq!(code, 0, "{body:?}");
    assert_eq!(text(&body, &["outcome"]), "plate_inspection");
    let members = at(&body, &["members"]).array().unwrap();
    assert_eq!(members.len(), 2);
}

#[test]
fn a_retried_import_with_the_same_operation_replays() {
    let fixture = StoreFixture::new("ifc-import-replay");
    let source = write_source(&fixture, "steel.ifc", &steel_file());
    let parent = fixture.root.to_str().unwrap().to_owned();
    let op = "019a7bf0-0000-7000-8000-00000000c900";
    let args = [
        "import-ifc",
        "--source",
        &source,
        "--parent",
        &parent,
        "--name",
        "steel",
        "--op-id",
        op,
    ];
    let (code, first) = run(&args);
    assert_eq!(code, 0, "{first:?}");
    assert_eq!(text(&first, &["outcome"]), "ifc_imported");
    let (code, second) = run(&args);
    assert_eq!(code, 0, "{second:?}");
    assert_eq!(text(&second, &["outcome"]), "ifc_import_replayed");
    assert_eq!(
        text(&first, &["revision", "revision_id"]),
        text(&second, &["revision", "revision_id"])
    );
    assert_eq!(number(&second, &["counts", "imported"]), "2");
}

#[test]
fn a_re_import_of_the_same_bytes_refuses_its_duplicates() {
    let fixture = StoreFixture::new("ifc-import-dup");
    let source = write_source(&fixture, "steel.ifc", &steel_file());
    let parent = fixture.root.to_str().unwrap().to_owned();
    let args = [
        "import-ifc",
        "--source",
        &source,
        "--parent",
        &parent,
        "--name",
        "steel",
    ];
    let (code, first) = run(&args);
    assert_eq!(code, 0, "{first:?}");
    let (code, second) = run(&args);
    // A fresh operation id over the same bytes derives the same identities and refuses
    // the whole import: every member is already in the model.
    assert_eq!(code, 2);
    assert_eq!(text(&second, &["code"]), "INVALID_ARGUMENT");
    assert!(
        text(&second, &["message"]).contains("every member of the file was refused"),
        "{second:?}"
    );
}

#[test]
fn a_refused_member_is_a_listed_loss_and_the_rest_imports() {
    let fixture = StoreFixture::new("ifc-import-loss");
    // A third member over a tapered-flange I profile: refused, not flattened. It joins
    // the DATA section before its ENDSEC.
    let delivery = steel_file().replace(
        "ENDSEC;\nEND-ISO-10303-21;",
        "#50=IFCBEAM('0YvucVMOX9kw8jhtQ9abcd',*,'B-2',$,$,#51,#52,$,.NOTDEFINED.);\n\
         #51=IFCLOCALPLACEMENT($,#23);\n\
         #52=IFCPRODUCTDEFINITIONSHAPE($,$,(#53));\n\
         #53=IFCSHAPEREPRESENTATION(#2,'Body','SweptSolid',(#54));\n\
         #54=IFCEXTRUDEDAREASOLID(#55,$,#27,2000.);\n\
         #55=IFCISHAPEPROFILEDEF(.AREA.,'INP200',$,200.,200.,8.5,12.,$,$,14.);\n\
         ENDSEC;\nEND-ISO-10303-21;",
    );
    let source = write_source(&fixture, "steel.ifc", &delivery);
    let parent = fixture.root.to_str().unwrap().to_owned();
    let (code, body) = run(&[
        "import-ifc",
        "--source",
        &source,
        "--parent",
        &parent,
        "--name",
        "steel",
    ]);
    assert_eq!(code, 0, "{body:?}");
    assert_eq!(number(&body, &["counts", "imported"]), "2");
    assert_eq!(number(&body, &["counts", "skipped"]), "1");
    let losses = at(&body, &["losses"]).array().unwrap();
    assert!(
        losses
            .iter()
            .any(|loss| text(loss, &["code"]) == "PROFILE_SLOPE_UNSUPPORTED"),
        "{losses:?}"
    );
}

#[test]
fn the_destination_options_stay_exclusive() {
    let fixture = StoreFixture::new("ifc-import-dest");
    let source = write_source(&fixture, "steel.ifc", &steel_file());
    let store = fixture.root.join("store").to_str().unwrap().to_owned();
    let parent = fixture.root.to_str().unwrap().to_owned();
    // Both destinations are refused.
    let (code, body) = run(&[
        "import-ifc",
        "--source",
        &source,
        "--store",
        &store,
        "--parent",
        &parent,
        "--name",
        "steel",
    ]);
    assert_eq!(code, 2);
    assert_eq!(text(&body, &["code"]), "INVALID_ARGUMENT");
    // Neither is refused.
    let (code, body) = run(&["import-ifc", "--source", &source]);
    assert_eq!(code, 2);
    assert_eq!(text(&body, &["code"]), "INVALID_ARGUMENT");
    // A name without a parent is refused.
    let (code, body) = run(&["import-ifc", "--source", &source, "--name", "steel"]);
    assert_eq!(code, 2);
    assert_eq!(text(&body, &["code"]), "INVALID_ARGUMENT");
}

#[test]
fn a_file_without_importable_members_is_refused_as_a_whole() {
    let fixture = StoreFixture::new("ifc-import-empty");
    let delivery = [
        "ISO-10303-21;",
        "HEADER;",
        "FILE_SCHEMA(('IFC4'));",
        "ENDSEC;",
        "DATA;",
        "#1=IFCPROJECT('0YvucVMOX9kw8jhtQ9abcd',*,$,$,$,$,$,(#2),#3);",
        "#2=IFCUNITASSIGNMENT((#3));",
        "#3=IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.);",
        "ENDSEC;",
        "END-ISO-10303-21;",
        "",
    ]
    .join("\n");
    let source = write_source(&fixture, "empty.ifc", &delivery);
    let parent = fixture.root.to_str().unwrap().to_owned();
    let (code, body) = run(&[
        "import-ifc",
        "--source",
        &source,
        "--parent",
        &parent,
        "--name",
        "empty",
    ]);
    assert_eq!(code, 2);
    assert_eq!(text(&body, &["code"]), "INVALID_ARGUMENT");
    assert!(
        text(&body, &["message"]).contains("no importable steel member"),
        "{body:?}"
    );
}

/// The text of a JSON string at a `path`.
fn text<'a>(json: &'a Json, path: &[&str]) -> &'a str {
    at(json, path).string().unwrap()
}

/// The text of a JSON number at a `path`.
fn number<'a>(json: &'a Json, path: &[&str]) -> &'a str {
    match at(json, path) {
        Json::Number(value) => value,
        other => panic!("a number at {path:?}: {other:?}"),
    }
}
