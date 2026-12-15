// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! D04 slice 2: the CLI authors the document's assembly subjects. `--subject` is repeatable
//! document intent on `create-drawing`/`refresh-drawing` only, `inspect-drawing` reports it,
//! a resolvable subject member draws in the export beside the primary member, and one
//! unresolvable subject refuses the publication instead of drawing a partial assembly.

use super::*;

const DRAWING: &str = "01900000-0000-7000-8000-000000000351";
const VIEW: &str = "01900000-0000-7000-8000-000000000352";
const DIMENSION: &str = "01900000-0000-7000-8000-000000000353";
const ACTOR: &str = "01900000-0000-7000-8000-000000000354";
const VERSION: &str = "01900000-0000-7000-8000-000000000355";
const OP_CREATE: &str = "01900000-0000-7000-8000-000000000356";
const REV_CREATE: &str = "01900000-0000-7000-8000-000000000357";
const OP_REFRESH: &str = "01900000-0000-7000-8000-000000000358";
const REV_REFRESH: &str = "01900000-0000-7000-8000-000000000359";
const OP_REFRESH_2: &str = "01900000-0000-7000-8000-00000000035a";
const REV_REFRESH_2: &str = "01900000-0000-7000-8000-00000000035b";
const OP_PUBLISH: &str = "01900000-0000-7000-8000-00000000035c";
const REV_PUBLISH: &str = "01900000-0000-7000-8000-00000000035d";
/// A second member of the fixture model, copied beside the primary one.
const SECOND: &str = "019a7bf0-0000-7000-8000-000000700010";
/// A subject identity that claims no element: admission grants no claim it exists.
const ABSENT: &str = "01900000-0000-7000-8000-0000000003d1";

fn argv(options: &[String]) -> Vec<&str> {
    options.iter().map(String::as_str).collect()
}

/// The intent options every document of this suite creates with.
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
        "--actor-id",
        ACTOR,
    ]
    .map(str::to_owned)
    .into()
}

/// Creates or refreshes one document with the given subject identities.
fn capture(
    f: &Fixture,
    command: &str,
    document_dir: &str,
    op: &str,
    revision: &str,
    expected: Option<&str>,
    subjects: &[String],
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
    options.extend(intent());
    options.extend(
        subjects
            .iter()
            .flat_map(|value| ["--subject".to_owned(), value.clone()]),
    );
    f.run(command, &argv(&options))
}

fn publish(f: &Fixture, document_dir: &str, head: &str) -> (i32, Json) {
    f.run(
        "publish-drawing",
        &argv(&[
            "--document-dir".to_owned(),
            document_dir.to_owned(),
            "--expected-head".to_owned(),
            head.to_owned(),
            "--op-id".to_owned(),
            OP_PUBLISH.to_owned(),
            "--revision-id".to_owned(),
            REV_PUBLISH.to_owned(),
            "--actor-id".to_owned(),
            ACTOR.to_owned(),
            "--version-id".to_owned(),
            VERSION.to_owned(),
        ]),
    )
}

fn export(f: &Fixture, document_dir: &str, out: &std::path::Path) -> (i32, Json) {
    f.run(
        "export-drawing",
        &argv(&[
            "--document-dir".to_owned(),
            document_dir.to_owned(),
            "--version-id".to_owned(),
            VERSION.to_owned(),
            "--out".to_owned(),
            out.to_str().unwrap_or_default().to_owned(),
        ]),
    )
}

fn subjects_of(json: &Json) -> Vec<String> {
    list(json, "subjects")
        .iter()
        .map(|subject| subject.string().unwrap().to_owned())
        .collect()
}

#[test]
fn subjects_are_authored_by_create_and_refresh_and_refused_outside_their_bounds() {
    let f = Fixture::new();
    f.model();
    let document_dir = f
        .shared
        .root
        .join("subjects-doc")
        .to_str()
        .unwrap()
        .to_owned();

    // The intent response carries the subjects, and inspect-drawing reports the same list.
    let (code, created) = capture(
        &f,
        "create-drawing",
        &document_dir,
        OP_CREATE,
        REV_CREATE,
        None,
        &[SECOND.to_owned()],
    );
    assert_eq!(code, 0, "{created:?}");
    assert_eq!(subjects_of(&created), [SECOND.to_owned()]);
    let inspected = f.ok("inspect-drawing", &["--document-dir", &document_dir]);
    assert_eq!(subjects_of(&inspected), [SECOND.to_owned()]);

    // Refresh re-specifies the whole intent: without --subject the document is back to the
    // single-member subject, with it the list returns. The edit commands are unchanged: the
    // subject is document intent, not a paper object, so changing it means a fresh
    // create-drawing, exactly like changing the member.
    let head = text(&created, "revision_id");
    let (code, refreshed) = capture(
        &f,
        "refresh-drawing",
        &document_dir,
        OP_REFRESH,
        REV_REFRESH,
        Some(&head),
        &[],
    );
    assert_eq!(code, 0, "{refreshed:?}");
    assert_eq!(subjects_of(&refreshed), Vec::<String>::new());
    let (code, restored) = capture(
        &f,
        "refresh-drawing",
        &document_dir,
        OP_REFRESH_2,
        REV_REFRESH_2,
        Some(&text(&refreshed, "revision_id")),
        &[SECOND.to_owned()],
    );
    assert_eq!(code, 0, "{restored:?}");
    assert_eq!(subjects_of(&restored), [SECOND.to_owned()]);

    // Admission bounds, each refusing before anything is committed: a repeated subject and
    // a subject equal to the primary member.
    for subjects in [
        vec![SECOND.to_owned(), SECOND.to_owned()],
        vec![MEMBER.to_owned()],
    ] {
        let (code, refusal) = capture(
            &f,
            "create-drawing",
            &document_dir,
            OP_CREATE,
            REV_CREATE,
            None,
            &subjects,
        );
        assert_eq!(code, 2, "{subjects:?}: {refusal:?}");
        assert_eq!(text(&refusal, "code"), "INVALID_ARGUMENT");
    }

    // One subject over the sixteen cap refuses; sixteen distinct ones are admitted, and a
    // malformed identity is an INVALID_ID refusal at the CLI parse.
    let cap = (0..17)
        .map(|i| format!("01900000-0000-7000-8000-{:012}", 0x3b0 + i))
        .collect::<Vec<_>>();
    let (code, refusal) = capture(
        &f,
        "create-drawing",
        &document_dir,
        OP_CREATE,
        REV_CREATE,
        None,
        &cap,
    );
    assert_eq!(code, 2, "{refusal:?}");
    assert_eq!(text(&refusal, "code"), "LIMIT_EXCEEDED");
    let (code, refusal) = capture(
        &f,
        "create-drawing",
        &document_dir,
        OP_CREATE,
        REV_CREATE,
        None,
        &["not-a-uuid".to_owned()],
    );
    assert_eq!(code, 2, "{refusal:?}");
    assert_eq!(text(&refusal, "code"), "INVALID_ID");

    let cap_dir = f.shared.root.join("cap-doc").to_str().unwrap().to_owned();
    let (code, capped) = capture(
        &f,
        "create-drawing",
        &cap_dir,
        OP_CREATE,
        REV_CREATE,
        None,
        &cap[..16],
    );
    assert_eq!(code, 0, "{capped:?}");
    assert_eq!(subjects_of(&capped).len(), 16);
}

#[test]
fn a_subject_member_draws_beside_the_primary_and_an_unresolvable_one_refuses() {
    let f = Fixture::new();
    f.model();
    f.ok(
        "copy-element",
        &["--id", MEMBER, "--new-id", SECOND, "--offset", "4000,0,0"],
    );
    let root = &f.shared.root;

    // The empty-subject document: no subject content ever reaches its export, which stays
    // the exact single-member surface the earlier slices pinned.
    let plain_dir = root.join("plain-doc").to_str().unwrap().to_owned();
    let (code, plain) = capture(
        &f,
        "create-drawing",
        &plain_dir,
        OP_CREATE,
        REV_CREATE,
        None,
        &[],
    );
    assert_eq!(code, 0, "{plain:?}");
    assert_eq!(subjects_of(&plain), Vec::<String>::new());
    let (code, published) = publish(&f, &plain_dir, &text(&plain, "revision_id"));
    assert_eq!(code, 0, "{published:?}");
    let plain_out = root.join("plain.svg");
    let (code, exported) = export(&f, &plain_dir, &plain_out);
    assert_eq!(code, 0, "{exported:?}");
    let plain_bytes = fs::read(&plain_out).unwrap();
    let plain_svg = std::str::from_utf8(&plain_bytes).unwrap();
    assert!(plain_svg.contains("label_mm=3000"));
    assert!(!plain_svg.contains("70.0000"));

    // The canonical intent bytes of a single-member document are exactly the frozen ones:
    // an empty subject authors no subjects attribute, through the real binary too. The
    // fixture injects its own --store for the read-only preview.
    let intent_out = root.join("plain-intent.usda");
    f.ok(
        "preview-drawing",
        &argv(&[
            "--drawing-id".to_owned(),
            DRAWING.to_owned(),
            "--view-id".to_owned(),
            VIEW.to_owned(),
            "--dimension-id".to_owned(),
            DIMENSION.to_owned(),
            "--id".to_owned(),
            MEMBER.to_owned(),
            "--anchor-a".to_owned(),
            format!("fid1:{MEMBER}:member:v.x0.y0.z0"),
            "--anchor-b".to_owned(),
            format!("fid1:{MEMBER}:member:v.x0.y0.z1"),
            "--intent-out".to_owned(),
            intent_out.to_str().unwrap().to_owned(),
        ]),
    );
    let intent = fs::read_to_string(&intent_out).unwrap();
    assert!(intent.contains("drawing:member"), "{intent}");
    assert!(!intent.contains("drawing:subjects"));

    // The assembly document draws the subject member beside the primary one: the copied
    // member spans world x 4000..7000, so its front projection spans paper x 40..70 at 1:100.
    let joined_dir = root.join("joined-doc").to_str().unwrap().to_owned();
    let (code, joined) = capture(
        &f,
        "create-drawing",
        &joined_dir,
        OP_CREATE,
        REV_CREATE,
        None,
        &[SECOND.to_owned()],
    );
    assert_eq!(code, 0, "{joined:?}");
    let (code, published) = publish(&f, &joined_dir, &text(&joined, "revision_id"));
    assert_eq!(code, 0, "{published:?}");
    let joined_out = root.join("joined.svg");
    let (code, exported) = export(&f, &joined_dir, &joined_out);
    assert_eq!(code, 0, "{exported:?}");
    let joined_bytes = fs::read(&joined_out).unwrap();
    let joined_svg = std::str::from_utf8(&joined_bytes).unwrap();
    assert!(joined_svg.contains("70.0000"), "{joined_svg}");

    // One unresolvable subject — an absent element, a non-member plate, or a valid member
    // mixed with an absent one — refuses the publication as unresolved, and nothing ever
    // publishes under the version: a partial assembly is never drawn.
    for (name, subjects) in [
        ("absent-doc", vec![ABSENT.to_owned()]),
        ("plate-doc", vec![PLATE.to_owned()]),
        ("mixed-doc", vec![SECOND.to_owned(), ABSENT.to_owned()]),
    ] {
        let dir = root.join(name).to_str().unwrap().to_owned();
        let (code, created) = capture(
            &f,
            "create-drawing",
            &dir,
            OP_CREATE,
            REV_CREATE,
            None,
            &subjects,
        );
        assert_eq!(code, 0, "{created:?}");
        let head = text(&created, "revision_id");
        let (code, refusal) = publish(&f, &dir, &head);
        assert_eq!(code, 2, "{subjects:?}: {refusal:?}");
        assert_eq!(text(&refusal, "code"), "INVALID_ARGUMENT");
        let inspected = f.ok("inspect-drawing", &["--document-dir", &dir]);
        assert_eq!(text(&inspected, "state"), "draft");
        assert_eq!(subjects_of(&inspected), subjects);
        let never = root.join(name).join("never.svg");
        let (code, refusal) = export(&f, &dir, &never);
        assert_eq!(code, 2, "{refusal:?}");
        assert_eq!(text(&refusal, "code"), "NOT_FOUND");
        assert!(!never.exists());
    }
}
