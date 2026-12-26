// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Fork issue 825: the member position marks reach a sheet export through the real binary.
//! The marks come from approved numbering (A09) and resolve at export time from the document's
//! own pinned source: every view draws one `membermark` layer with the mark of the primary
//! member and of each subject, the PDF paints the same fills, and a document pinned before the
//! approval stays unmarked while the live head is numbered.

use super::*;

const DRAWING: &str = "01900000-0000-7000-8000-000000000461";
const VIEW: &str = "01900000-0000-7000-8000-000000000462";
const DIMENSION: &str = "01900000-0000-7000-8000-000000000463";
const ACTOR: &str = "01900000-0000-7000-8000-000000000464";
const TOP: &str = "01900000-0000-7000-8000-000000000465";
/// A second member of the fixture model, copied beside the primary one.
const SECOND: &str = "019a7bf0-0000-7000-8000-000000700010";

/// An identity of a document journal (operation, revision or version): UUIDv7 number `n`.
fn id(n: u64) -> String {
    format!("01900000-0000-7000-8000-{n:012x}")
}

fn words(options: &[String]) -> Vec<&str> {
    options.iter().map(String::as_str).collect()
}

/// The intent every document of this suite is created with: the primary member on an A3
/// sheet, the primary view inside the frame.
fn intent() -> Vec<String> {
    [
        "--drawing-id",
        DRAWING,
        "--view-id",
        VIEW,
        "--dimension-id",
        DIMENSION,
        "--id",
        MEMBER,
        "--anchor-a",
        &format!("fid1:{MEMBER}:member:v.x0.y0.z0"),
        "--anchor-b",
        &format!("fid1:{MEMBER}:member:v.x0.y0.z1"),
        "--origin",
        "30,40",
        "--actor-id",
        ACTOR,
        "--sheet-size",
        "a3",
        "--sheet-project",
        "Marks",
        "--sheet-author",
        "Worker",
    ]
    .map(str::to_owned)
    .into()
}

/// Creates a document with the given subjects, places one plan view beside the primary view
/// and publishes it. `n` numbers the identities of its journal.
fn sheet_document(f: &Fixture, name: &str, n: u64, subjects: &[String]) -> (String, String) {
    let dir = f.shared.root.join(name).to_str().unwrap().to_owned();
    let mut options = vec![
        "--document-dir".to_owned(),
        dir.clone(),
        "--op-id".to_owned(),
        id(n),
        "--revision-id".to_owned(),
        id(n + 1),
    ];
    options.extend(intent());
    options.extend(
        subjects
            .iter()
            .flat_map(|value| ["--subject".to_owned(), value.clone()]),
    );
    let (code, created) = f.run("create-drawing", &words(&options));
    assert_eq!(code, 0, "{created:?}");

    let options = vec![
        "--document-dir".to_owned(),
        dir.clone(),
        "--expected-head".to_owned(),
        text(&created, "revision_id"),
        "--op-id".to_owned(),
        id(n + 2),
        "--revision-id".to_owned(),
        id(n + 3),
        "--actor-id".to_owned(),
        ACTOR.to_owned(),
        "--placed-view".to_owned(),
        format!("{TOP}:top:100:200,60"),
    ];
    let (code, placed) = f.run("edit-views", &words(&options));
    assert_eq!(code, 0, "{placed:?}");

    let version = id(n + 4);
    let options = vec![
        "--document-dir".to_owned(),
        dir.clone(),
        "--expected-head".to_owned(),
        text(&placed, "revision_id"),
        "--op-id".to_owned(),
        id(n + 5),
        "--revision-id".to_owned(),
        id(n + 6),
        "--actor-id".to_owned(),
        ACTOR.to_owned(),
        "--version-id".to_owned(),
        version.clone(),
    ];
    let (code, published) = f.run("publish-drawing", &words(&options));
    assert_eq!(code, 0, "{published:?}");
    (dir, version)
}

/// Exports a published version in `format` and returns the text of the file it wrote.
fn export(f: &Fixture, dir: &str, version: &str, format: &str, name: &str) -> String {
    let out = f.shared.root.join(name);
    let (code, exported) = f.run(
        "export-drawing",
        &[
            "--document-dir",
            dir,
            "--version-id",
            version,
            "--format",
            format,
            "--out",
            out.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "{exported:?}");
    fs::read_to_string(&out).unwrap()
}

/// The glyph path data of the `membermark` layer a view draws, or `None` when it draws none.
fn mark_path<'a>(svg: &'a str, view: &str) -> Option<&'a str> {
    let key = format!("class=\"membermark\" data-view=\"{view}\" d=\"");
    svg.split(&key).nth(1)?.split(" fill=").next()
}

/// The x coordinates the glyph contours of a mark layer paint at.
fn mark_x(path: &str) -> Vec<f64> {
    path.split(|c: char| !c.is_ascii_digit() && c != '.' && c != '-')
        .filter_map(|token| token.parse::<f64>().ok())
        .collect::<Vec<f64>>()
        .chunks(2)
        .filter_map(|point| point.first().copied())
        .collect()
}

#[test]
fn approved_marks_reach_every_view_of_the_sheet_export_from_the_pinned_source() {
    let f = Fixture::new();
    f.model();
    f.ok(
        "copy-element",
        &["--id", MEMBER, "--new-id", SECOND, "--offset", "4000,0,0"],
    );

    // A document captured before any approval pins an unnumbered source: it draws no mark,
    // not even once the live head is numbered below. Marks resolve from the pinned source at
    // export time, never from the head and never cached in the document.
    let subjects = [SECOND.to_owned()];
    let (early_dir, early_version) = sheet_document(&f, "early-doc", 0x480, &subjects);
    let token = text(&f.ok("preview-numbering", &[]), "preview_token");
    f.ok("approve-numbering", &["--preview-token", &token]);
    let early = export(&f, &early_dir, &early_version, "svg", "early.svg");
    assert!(!early.contains("membermark"), "{early}");

    // A document captured after the approval draws the marks of both members in every view:
    // the primary view and the placed plan view each carry one membermark layer, with a mark
    // at the top-left corner of each member's own outline. The copy sits 4000 mm beside the
    // primary member, 40 mm of paper at 1:100, in the front view and in the plan alike.
    let (numbered_dir, numbered_version) = sheet_document(&f, "numbered-doc", 0x490, &subjects);
    let svg = export(&f, &numbered_dir, &numbered_version, "svg", "numbered.svg");
    assert_eq!(svg.matches("class=\"membermark\"").count(), 2, "{svg}");
    for (view, origin) in [(VIEW, 30.0), (TOP, 200.0)] {
        let Some(path) = mark_path(&svg, view) else {
            panic!("no membermark layer for view {view}: {svg}");
        };
        for anchor in [origin, origin + 40.0] {
            assert!(
                mark_x(path)
                    .iter()
                    .any(|x| (anchor - 0.5..=anchor + 1.5).contains(x)),
                "{view}: no mark starts at x {anchor}: {path}"
            );
        }
    }

    // The PDF paints the same two mark layers as text fills: two more than the unmarked
    // document, whose layout is otherwise identical.
    let pdf = export(&f, &numbered_dir, &numbered_version, "pdf", "numbered.pdf");
    let early_pdf = export(&f, &early_dir, &early_version, "pdf", "early.pdf");
    assert_eq!(
        pdf.matches("\nf\n").count(),
        early_pdf.matches("\nf\n").count() + 2
    );
}
