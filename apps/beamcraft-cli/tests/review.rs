// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! A fresh binary process opens the synthetic project for every command.
#![allow(clippy::unwrap_used)]
use crate::support::{StoreFixture, at, list, text};
use beamcraft_json::Json;

fn row<'a>(reply: &'a Json, key: &str, id: &str) -> &'a Json {
    list(reply, key)
        .iter()
        .find(|r| text(r, "id") == id)
        .unwrap()
}

#[test]
fn review_round_trip() {
    let f = StoreFixture::new("review");
    let run = |cmd: &str, args: &[&str]| {
        let (code, reply) = f.run(cmd, args);
        assert_eq!(code, 0, "{cmd} {args:?} {reply:?}");
        reply
    };
    let create = |args: &[&str]| text(&run("record-create", args), "element_id");
    let query = |stage: &str| run("record-list", &["--scope", stage]);
    let blocker = create(&[
        "--kind",
        "missing_input",
        "--name",
        "Future roof",
        "--scope",
        "roof",
        "--missing",
        "pitch",
        "--source",
        "schedule A",
        "--reason",
        "not issued",
    ]);
    let initial = query("roof");
    assert_eq!(at(&initial, &["missing_input_blocked"]), &Json::Bool(true));
    assert_eq!(
        at(&query("base"), &["missing_input_blocked"]),
        &Json::Bool(false)
    );
    let input = row(&initial, "records", &blocker);
    assert_eq!(text(input, "reason"), "not issued");
    assert_eq!(text(input, "missing"), "pitch");
    assert_eq!(text(input, "source"), "schedule A");
    let plate = run(
        "create-plate",
        &[
            "--width",
            "1000",
            "--length",
            "500",
            "--thickness",
            "10",
            "--translation",
            "0,0,0",
            "--name",
            "base",
        ],
    );
    let target = text(at(&plate, &["plate"]), "element_id");
    let file = f.root.join("views.usda");
    let path = file.to_str().unwrap();
    run(
        "save-view",
        &["--file", path, "--name", "Plan", "--parallel", "xy"],
    );
    let note = create(&[
        "--kind",
        "review_note",
        "--name",
        "Inspect base",
        "--target",
        &target,
        "--point",
        "1,2,0",
        "--views-file",
        path,
        "--view",
        "Plan",
    ]);
    std::fs::remove_file(file).unwrap();
    let listed = query("roof");
    let pin = row(&listed, "records", &note);
    assert_eq!(text(pin, "target"), target);
    assert_eq!(
        text(pin, "revision"),
        text(at(&plate, &["revision"]), "revision_id")
    );
    assert_eq!(text(at(pin, &["camera"]), "name"), "Plan");
    assert_eq!(
        list(pin, "point_mm")
            .iter()
            .map(|n| n.float().unwrap())
            .collect::<Vec<_>>(),
        [1., 2., 0.]
    );
    assert_eq!(text(row(&listed, "reviews", &note), "status"), "open");
    let change = |id: &str, previous: &str, status: &str, evidence: &str| {
        f.run(
            "record-create",
            &[
                "--kind",
                "review_status",
                "--name",
                "Decision",
                "--thread",
                id,
                "--previous",
                previous,
                "--status",
                status,
                "--evidence",
                evidence,
            ],
        )
    };
    assert_ne!(change(&blocker, &blocker, "approved", "").0, 0);
    assert_ne!(change(&blocker, &blocker, "resolved", "").0, 0);
    let (code, decision) = change(&note, &note, "approved", "");
    assert_eq!(code, 0, "{decision:?}");
    let approved = text(&decision, "element_id");
    assert_ne!(change(&note, &note, "rejected", "").0, 0);
    assert_eq!(
        text(row(&query("base"), "reviews", &note), "status"),
        "approved"
    );
    assert_eq!(change(&note, &approved, "rejected", "").0, 0);
    let (code, resolution) = change(&blocker, &blocker, "resolved", "schedule B");
    assert_eq!(code, 0, "{resolution:?}");
    let after = query("roof");
    assert_eq!(at(&after, &["missing_input_blocked"]), &Json::Bool(false));
    assert_eq!(
        text(
            row(&after, "records", &text(&resolution, "element_id")),
            "evidence"
        ),
        "schedule B"
    );
    assert_eq!(
        text(row(&after, "reviews", &note), "target_state"),
        "resolved"
    );
    // A matching target carries no reason.
    assert_eq!(
        at(row(&after, "reviews", &note), &["target_reason"]),
        &Json::Null
    );
    run(
        "update-element",
        &["--id", &target, "--translation", "5,0,0"],
    );
    // The note keeps its pin and names why the target no longer matches.
    let moved_state = query("base");
    let moved = row(&moved_state, "reviews", &note);
    assert_eq!(
        (text(moved, "target_state"), text(moved, "target_reason")),
        ("unresolved".to_owned(), "changed".to_owned())
    );
    run("delete-element", &["--id", &target]);
    let deleted = query("roof");
    let state = row(&deleted, "reviews", &note);
    assert_eq!(
        (text(state, "target_state"), text(state, "target_reason")),
        ("unresolved".to_owned(), "deleted".to_owned())
    );
    assert_eq!(text(state, "status"), "rejected");
    assert_eq!(list(state, "history").len(), 3);
    assert_eq!(row(&deleted, "records", &note), pin);
    assert_eq!(row(&deleted, "records", &blocker), input);
    assert_ne!(f.run("delete-element", &["--id", &approved]).0, 0);
}

/// A missing input is a statement about what is not known, not a finding about the model:
/// with a blocker open, the model checks answer exactly what they answered before it.
#[test]
fn a_missing_input_is_not_a_model_check() {
    let f = StoreFixture::new("review-checks");
    let run = |cmd: &str, args: &[&str]| {
        let (code, reply) = f.run(cmd, args);
        assert_eq!(code, 0, "{cmd} {args:?} {reply:?}");
        reply
    };
    run(
        "create-plate",
        &[
            "--width",
            "1000",
            "--length",
            "500",
            "--thickness",
            "10",
            "--name",
            "base",
        ],
    );
    // A red model makes `check-model` exit non-zero: the exit belongs to the comparison.
    let check = || f.run("check-model", &[]);
    let (exit, before) = check();
    assert_eq!(text(&before, "outcome"), "model_checked");
    let blockers = [run(
        "record-create",
        &[
            "--kind",
            "missing_input",
            "--name",
            "Roof",
            "--scope",
            "roof",
            "--missing",
            "pitch",
            "--source",
            "schedule A",
            "--reason",
            "not issued",
        ],
    )];
    let (exit_after, after) = check();
    assert_eq!(exit_after, exit);
    // Status, rule counts and findings are what they were: nothing was substituted for a
    // missing input, and a blocker became no finding. A record is an element of the model
    // scope, as any recorded input is: it is counted and listed as not a part.
    let count = |reply: &Json, path: &[&str]| at(reply, path).unsigned().unwrap();
    assert_eq!(text(&after, "status"), text(&before, "status"));
    for key in ["counts", "findings_total", "findings"] {
        assert_eq!(at(&after, &[key]), at(&before, &[key]), "{key}");
    }
    let added = blockers.len() as u64;
    let growth: [(&[&str], u64); 4] = [
        (&["scope", "elements"], added),
        (&["coverage", "not_applicable"], added),
        (&["coverage", "checked"], 0),
        (&["coverage", "unknown"], 0),
    ];
    for (path, grows) in growth {
        assert_eq!(
            count(&after, path),
            count(&before, path) + grows,
            "{path:?}"
        );
    }
    // The coverage rows of one `check-model` reply.
    fn rows(reply: &Json) -> &[Json] {
        list(at(reply, &["coverage"]), "elements")
    }
    let known = rows(&before).len();
    assert_eq!(rows(&after).len(), known + blockers.len());
    assert!(rows(&after).starts_with(rows(&before)));
    let not_a_part = (
        "record".to_owned(),
        "not_applicable".to_owned(),
        "not_a_part".to_owned(),
    );
    for row in rows(&after).iter().skip(known) {
        let state = (text(row, "kind"), text(row, "bucket"), text(row, "reason"));
        assert_eq!(state, not_a_part);
        let id = text(row, "id");
        assert!(blockers.iter().any(|b| text(b, "element_id") == id), "{id}");
    }
    // Each blocker's own reply carries the same rule counts for the revision it wrote.
    for blocker in &blockers {
        assert_eq!(at(blocker, &["checks", "counts"]), at(&before, &["counts"]));
    }
}
