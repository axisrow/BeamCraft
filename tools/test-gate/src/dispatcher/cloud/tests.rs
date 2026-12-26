// SPDX-License-Identifier: MPL-2.0
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use serde_json::json;

fn run(id: u64, pr: u64) -> Value {
    json!({
        "id":id,"event":"pull_request","path":".github/workflows/ci.yml",
        "run_attempt":1,"head_sha":"a".repeat(40),"status":"queued",
        "head_repository":{"full_name":FORK},
        "pull_requests":[{"number":pr,"head":{"sha":"a".repeat(40)},"base":{"sha":"b".repeat(40)}}]
    })
}

#[test]
fn access_denied_or_malformed_responses_never_authorize_disconnected_work() {
    let live = response("{\n\"state\":\"open\"\n}\n200").unwrap();
    assert_eq!(live, Some(json!({"state":"open"})));
    for outage in ["408", "429", "500", "502", "503", "504"] {
        assert!(response(outage).unwrap().is_none());
        assert!(
            response(&format!("temporarily unavailable\n{outage}"))
                .unwrap()
                .is_none()
        );
    }
    for bad in [
        "missing",
        "no json\n200",
        "{}\n302",
        "{}\n401",
        "{}\n403",
        "{}\n404",
    ] {
        assert!(response(bad).is_err());
    }
}

#[test]
fn fallback_needs_the_exact_unstarted_run_and_a_current_open_pr() {
    let source = run(8, 3);
    let job = Job::queued(&source).unwrap();
    let mut pr = source["pull_requests"][0].clone();
    pr["state"] = json!("open");
    assert!(job.current(&pr));
    pr["base"]["sha"] = json!("c".repeat(40));
    assert!(!job.current(&pr));
    for (field, bad) in [
        ("event", json!("push")),
        ("status", json!("in_progress")),
        ("status", json!("completed")),
        ("run_attempt", json!(2)),
        ("head_repository", json!({"full_name":"another/fork"})),
        ("head_sha", json!("d".repeat(40))),
        ("path", json!(".github/workflows/other.yml")),
        ("pull_requests", json!([])),
    ] {
        let mut changed = source.clone();
        changed[field] = bad;
        assert!(Job::queued(&changed).is_none());
    }
    let mut cached = Cached {
        job,
        seen: 100,
        confirmed: 100,
    };
    assert!(!cached.eligible(999, false));
    assert!(cached.eligible(1000, false));
    assert!(cached.eligible(110, true));
    assert!(!cached.eligible(3700, true));
    assert!(!cached.eligible(80, true));
    cached.confirmed = 3700;
    assert!(cached.eligible(3701, false));
    assert!(cached.eligible(3701, true));
    assert!(!cached.eligible(3699, true));
    assert!(!cached.eligible(7300, true));
}

#[test]
fn latest_state_supersedes_stale_queued_work_and_a_local_attempt_is_unique() {
    let root = std::env::temp_dir().join(format!("beamcraft-fallback-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let mut failed = run(10, 4);
    failed["status"] = json!("completed");
    failed["conclusion"] = json!("failure");
    for conclusion in ["success", "failure"] {
        let mut old = failed.clone();
        old["conclusion"] = json!(conclusion);
        assert!(
            oldest(&json!({"workflow_runs":[run(11,4),old]}), &root)
                .unwrap()
                .is_none()
        );
    }
    let runs = json!({"workflow_runs":[failed, run(9,8),run(8,3),run(7,4)]});
    let next = oldest(&runs, &root).unwrap().unwrap();
    assert_eq!(next.pr, 3);
    fs::create_dir(root.join(next.key())).unwrap();
    assert!(oldest(&runs, &root).unwrap().is_none());
    let layout = Layout::new(&root);
    assert_eq!(
        outcome(&layout, &root, &next, "", INCOMPLETE).unwrap(),
        "INCOMPLETE"
    );
    fs::write(root.join("complete"), "FAIL").unwrap();
    assert_eq!(outcome(&layout, &root, &next, "", 0).unwrap(), "FAIL");
    fs::write(root.join("complete"), "PASS").unwrap();
    assert!(outcome(&layout, &root, &next, "", 0).is_err());
    fs::remove_dir_all(root).unwrap();
}
