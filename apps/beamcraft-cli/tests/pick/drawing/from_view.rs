// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! D04 slice 3: the drawing's subject set resolves from a model view's filter (fork issue
//! 825, epic 899 item 1). The named view of a views session file admits what the drawn scene
//! shows — kinds it hides are out, the first override whose filter matches an element decides,
//! an element no override matches stays visible — the member must be admitted, and every
//! refusal is typed: unknown view, empty admission, `--subject` and `--view` together, and
//! more than sixteen admitted subjects beside the member. The document records the resolved
//! set, never the filter, so refresh re-resolves with the same flags and drops the subjects
//! without them.

use super::*;

const DRAWING: &str = "01900000-0000-7000-8000-0000000003e1";
const VIEW: &str = "01900000-0000-7000-8000-0000000003e2";
const DIMENSION: &str = "01900000-0000-7000-8000-0000000003e3";
const ACTOR: &str = "01900000-0000-7000-8000-0000000003e4";
const VERSION: &str = "01900000-0000-7000-8000-0000000003e5";
const OP_CREATE: &str = "01900000-0000-7000-8000-0000000003e6";
const REV_CREATE: &str = "01900000-0000-7000-8000-0000000003e7";
const OP_REFRESH: &str = "01900000-0000-7000-8000-0000000003e8";
const REV_REFRESH: &str = "01900000-0000-7000-8000-0000000003e9";
const OP_PUBLISH: &str = "01900000-0000-7000-8000-0000000003ea";
const REV_PUBLISH: &str = "01900000-0000-7000-8000-0000000003eb";
/// A second plate of the test model, hidden by the view's filter beside the fixture's one.
const EXTRA_PLATE: &str = "019a7bf0-0000-7000-8000-000000700021";

fn argv(options: &[String]) -> Vec<&str> {
    options.iter().map(String::as_str).collect()
}

/// The intent options every document of this suite creates with: the primary member is an
/// explicit option even in the view-resolved mode, so a hidden member can be refused as it.
fn intent(primary: &str) -> Vec<String> {
    [
        "--drawing-id",
        DRAWING,
        "--view-id",
        VIEW,
        "--dimension-id",
        DIMENSION,
        "--id",
        primary,
        "--anchor-a",
        &format!("fid1:{primary}:member:v.x0.y0.z0"),
        "--anchor-b",
        &format!("fid1:{primary}:member:v.x0.y0.z1"),
        "--actor-id",
        ACTOR,
    ]
    .map(str::to_owned)
    .into()
}

/// Creates or refreshes one document whose subjects come from a model view (`view` given) or
/// from no source at all (refresh without the flags drops the subjects).
fn capture(
    f: &Fixture,
    command: &str,
    document_dir: &str,
    op: &str,
    revision: &str,
    expected: Option<&str>,
    view: Option<(&str, &str)>,
) -> (i32, Json) {
    let mut options = vec![
        "--document-dir".to_owned(),
        document_dir.to_owned(),
        "--op-id".to_owned(),
        op.to_owned(),
        "--revision-id".to_owned(),
        revision.to_owned(),
    ];
    if let Some(head) = expected {
        options.extend(["--expected-head".to_owned(), head.to_owned()]);
    }
    options.extend(intent(MEMBER));
    if let Some((file, selector)) = view {
        options.extend(["--views-file".to_owned(), file.to_owned()]);
        options.extend(["--view".to_owned(), selector.to_owned()]);
    }
    f.run(command, &argv(&options))
}

fn subjects_of(json: &Json) -> Vec<String> {
    list(json, "subjects")
        .iter()
        .map(|subject| subject.string().unwrap().to_owned())
        .collect()
}

/// The fixture's members beside the primary one: two copied beams at +4000 and +8000 mm,
/// a second plate, and the views file with its filter and the frame view that hides plates.
fn model_and_views(f: &Fixture) -> String {
    f.model();
    f.ok(
        "copy-element",
        &["--id", MEMBER, "--new-id", COPY, "--offset", "4000,0,0"],
    );
    f.ok(
        "copy-element",
        &["--id", MEMBER, "--new-id", IBEAM, "--offset", "8000,0,0"],
    );
    f.ok(
        "create-plate",
        &[
            "--width",
            "1000",
            "--length",
            "500",
            "--thickness",
            "10",
            "--new-id",
            EXTRA_PLATE,
        ],
    );
    let views_file = f
        .shared
        .root
        .join("views.json")
        .to_str()
        .unwrap()
        .to_owned();
    f.ok(
        "save-view-filter",
        &[
            "--file",
            &views_file,
            "--name",
            "Plates",
            "--conditions",
            "type eq plate",
        ],
    );
    f.ok(
        "save-view",
        &[
            "--file",
            &views_file,
            "--name",
            "Frame plan",
            "--parallel",
            "xz",
            "--hidden-kinds",
            "reference",
            "--overrides",
            "Plates|hide",
        ],
    );
    views_file
}

#[test]
fn the_subject_resolves_from_a_model_views_filter_and_draws_every_admitted_member() {
    let f = Fixture::new();
    let views_file = model_and_views(&f);
    let root = &f.shared.root;

    // The frame view admits exactly the three beams: the plates are hidden by its filter and
    // the reference kind is hidden by the view itself. The primary member stays the member;
    // the admitted rest becomes the subjects in element-id order.
    let document_dir = root.join("view-doc").to_str().unwrap().to_owned();
    let (code, created) = capture(
        &f,
        "create-drawing",
        &document_dir,
        OP_CREATE,
        REV_CREATE,
        None,
        Some((&views_file, "Frame plan")),
    );
    assert_eq!(code, 0, "{created:?}");
    assert_eq!(subjects_of(&created), [COPY.to_owned(), IBEAM.to_owned()]);
    let inspected = f.ok("inspect-drawing", &["--document-dir", &document_dir]);
    assert_eq!(subjects_of(&inspected), [COPY.to_owned(), IBEAM.to_owned()]);

    // Refresh re-resolves with the same flags: the subject set comes from the view again.
    let (code, refreshed) = capture(
        &f,
        "refresh-drawing",
        &document_dir,
        OP_REFRESH,
        REV_REFRESH,
        Some(&text(&created, "revision_id")),
        Some((&views_file, "Frame plan")),
    );
    assert_eq!(code, 0, "{refreshed:?}");
    assert_eq!(subjects_of(&refreshed), [COPY.to_owned(), IBEAM.to_owned()]);

    // The multi-member drawing renders both admitted members beside the primary one: the
    // copies span world x 4000..7000 and 8000..11000, so their front projections end at
    // paper x 70 and 110 at 1:100.
    f.ok(
        "publish-drawing",
        &argv(&[
            "--document-dir".to_owned(),
            document_dir.to_owned(),
            "--expected-head".to_owned(),
            text(&refreshed, "revision_id"),
            "--op-id".to_owned(),
            OP_PUBLISH.to_owned(),
            "--revision-id".to_owned(),
            REV_PUBLISH.to_owned(),
            "--actor-id".to_owned(),
            ACTOR.to_owned(),
            "--version-id".to_owned(),
            VERSION.to_owned(),
        ]),
    );
    let out = root.join("frame.svg");
    f.ok(
        "export-drawing",
        &argv(&[
            "--document-dir".to_owned(),
            document_dir.to_owned(),
            "--version-id".to_owned(),
            VERSION.to_owned(),
            "--out".to_owned(),
            out.to_str().unwrap().to_owned(),
        ]),
    );
    let svg = fs::read_to_string(&out).unwrap();
    assert!(svg.contains("70.0000") && svg.contains("110.0000"), "{svg}");

    // Every refusal is typed and refuses before anything is committed.
    let (code, refusal) = capture(
        &f,
        "create-drawing",
        &root.join("unknown-doc").to_str().unwrap().to_owned(),
        OP_CREATE,
        REV_CREATE,
        None,
        Some((&views_file, "No such view")),
    );
    assert_eq!(code, 2, "{refusal:?}");
    assert_eq!(text(&refusal, "code"), "NOT_FOUND");

    // One subject source: --subject and --view refuse each other, and a views file without
    // its view is nothing.
    let both = [
        intent(MEMBER),
        vec![
            "--subject".to_owned(),
            COPY.to_owned(),
            "--views-file".to_owned(),
            views_file.to_owned(),
            "--view".to_owned(),
            "Frame plan".to_owned(),
        ],
    ]
    .concat();
    let (code, refusal) = f.run(
        "create-drawing",
        &argv(
            &[
                vec![
                    "create-drawing".to_owned(),
                    "--document-dir".to_owned(),
                    root.join("both-doc").to_str().unwrap().to_owned(),
                    "--op-id".to_owned(),
                    OP_CREATE.to_owned(),
                    "--revision-id".to_owned(),
                    REV_CREATE.to_owned(),
                ],
                both,
            ]
            .concat(),
        ),
    );
    assert_eq!(code, 2, "{refusal:?}");
    assert_eq!(text(&refusal, "code"), "INVALID_ARGUMENT");

    let lonely = [
        intent(MEMBER),
        vec!["--views-file".to_owned(), views_file.to_owned()],
    ]
    .concat();
    let (code, refusal) = f.run(
        "create-drawing",
        &argv(
            &[
                vec![
                    "create-drawing".to_owned(),
                    "--document-dir".to_owned(),
                    root.join("lonely-doc").to_str().unwrap().to_owned(),
                    "--op-id".to_owned(),
                    OP_CREATE.to_owned(),
                    "--revision-id".to_owned(),
                    REV_CREATE.to_owned(),
                ],
                lonely,
            ]
            .concat(),
        ),
    );
    assert_eq!(code, 2, "{refusal:?}");
    assert_eq!(text(&refusal, "code"), "INVALID_ARGUMENT");

    // The primary member is not admitted: the plate the view hides cannot anchor the drawing.
    let hidden = [
        intent(EXTRA_PLATE),
        vec![
            "--views-file".to_owned(),
            views_file.to_owned(),
            "--view".to_owned(),
            "Frame plan".to_owned(),
        ],
    ]
    .concat();
    let (code, refusal) = f.run(
        "create-drawing",
        &argv(
            &[
                vec![
                    "create-drawing".to_owned(),
                    "--document-dir".to_owned(),
                    root.join("hidden-doc").to_str().unwrap().to_owned(),
                    "--op-id".to_owned(),
                    OP_CREATE.to_owned(),
                    "--revision-id".to_owned(),
                    REV_CREATE.to_owned(),
                ],
                hidden,
            ]
            .concat(),
        ),
    );
    assert_eq!(code, 2, "{refusal:?}");
    assert_eq!(text(&refusal, "code"), "INVALID_ARGUMENT");

    // A view that hides every kind admits nothing.
    f.ok(
        "save-view",
        &[
            "--file",
            &views_file,
            "--name",
            "Nothing",
            "--parallel",
            "xz",
            "--hidden-kinds",
            "beam,plate",
        ],
    );
    let (code, refusal) = capture(
        &f,
        "create-drawing",
        &root.join("empty-doc").to_str().unwrap().to_owned(),
        OP_CREATE,
        REV_CREATE,
        None,
        Some((&views_file, "Nothing")),
    );
    assert_eq!(code, 2, "{refusal:?}");
    assert_eq!(text(&refusal, "code"), "NOT_FOUND");
}

#[test]
fn more_than_sixteen_admitted_subjects_refuse() {
    let f = Fixture::new();
    f.model();
    // Seventeen copies beside the primary member: eighteen beams the all-members view admits,
    // one more subject than the sixteen cap carries.
    let copies: Vec<String> = (0..17)
        .map(|i| format!("019a7bf0-0000-7000-8000-{:012}", 0x710 + i))
        .collect();
    for (i, id) in copies.iter().enumerate() {
        f.ok(
            "copy-element",
            &[
                "--id",
                MEMBER,
                "--new-id",
                id,
                "--offset",
                &format!("{},0,0", 4000 * (i + 1)),
            ],
        );
    }
    let views_file = f
        .shared
        .root
        .join("views.json")
        .to_str()
        .unwrap()
        .to_owned();
    f.ok(
        "save-view",
        &[
            "--file",
            &views_file,
            "--name",
            "All members",
            "--parallel",
            "xz",
            "--hidden-kinds",
            "plate",
        ],
    );
    let document_dir = f.shared.root.join("cap-doc").to_str().unwrap().to_owned();
    let (code, refusal) = capture(
        &f,
        "create-drawing",
        &document_dir,
        OP_CREATE,
        REV_CREATE,
        None,
        Some((&views_file, "All members")),
    );
    assert_eq!(code, 2, "{refusal:?}");
    assert_eq!(text(&refusal, "code"), "LIMIT_EXCEEDED");
}
