// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
//! A15 grooves: a groove weld cuts the edges of its parts, through the CLI.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]
use crate::support;
use beamcraft_json::Json;
use support::StoreFixture;

const WELD: &str = "019a7bf0-0000-7000-8000-000000ed0001";

fn ok(f: &StoreFixture, command: &str, args: &[&str]) -> Json {
    let (code, reply) = f.run(command, args);
    assert_eq!(code, 0, "{command} {args:?}: {reply:?}");
    reply
}
fn text(json: &Json, path: &[&str]) -> String {
    let found = path
        .iter()
        .fold(json, |json, key| json.get(key).unwrap_or(&Json::Null));
    found
        .string()
        .unwrap_or_else(|_| panic!("{path:?} of {json:?}"))
        .to_owned()
}
/// A plate of these sizes on the plane `plane`, or on the ground at the origin.
fn plate(f: &StoreFixture, [width, length, thickness]: [&str; 3], plane: &str) -> String {
    let mut args = vec!["--width", width, "--length", length];
    args.extend(["--thickness", thickness]);
    if !plane.is_empty() {
        args.extend(["--plane", plane]);
    }
    text(&ok(f, "create-plate", &args), &["plate", "element_id"])
}

fn volume(f: &StoreFixture, id: &str) -> f64 {
    let plates = ok(f, "inspect-elements", &[]);
    let plates = plates.get("plates").unwrap().array().unwrap();
    let plate = plates.iter().find(|p| text(p, &["element_id"]) == id);
    let volume = ["quantities", "volume", "mm3"];
    let found = volume
        .iter()
        .fold(plate.unwrap(), |json, key| json.get(key).unwrap());
    found.float().unwrap()
}

/// Two parts and the weld between them.
struct Joint {
    f: StoreFixture,
    main: String,
    secondary: String,
}

impl Joint {
    /// Two plates of 200 by 100 by 10 end to end along X.
    fn butt() -> Self {
        Self::apart("200")
    }
    /// The same with the second plate starting at this X.
    fn apart(x: &str) -> Self {
        let f = StoreFixture::new("weld-grooves");
        let main = plate(&f, ["200", "100", "10"], "");
        let secondary = plate(&f, ["200", "100", "10"], &format!("{x},0,0,1,0,0,0,1,0"));
        Self { f, main, secondary }
    }
    /// A plate of 200 by 400 by 20 and a rib on it, 10 thick, 200 long and 80 high.
    fn tee() -> Self {
        let f = StoreFixture::new("weld-grooves");
        let main = plate(&f, ["200", "400", "20"], "");
        let secondary = plate(&f, ["200", "80", "10"], "95,100,20,0,1,0,0,0,1");
        Self { f, main, secondary }
    }
    fn weld(&self, extra: &[&str]) -> Json {
        let mut args = vec!["--name", "Weld", "--new-id", WELD, "--path", "contact"];
        args.extend(["--main", &self.main, "--secondary", &self.secondary]);
        args.extend(["--location", "site"]);
        args.extend(extra);
        ok(&self.f, "create-weld", &args)
    }
    fn update(&self, extra: &[&str]) -> Json {
        let mut args = vec!["--target", WELD];
        args.extend(extra);
        ok(&self.f, "update-weld", &args)
    }
    fn read(&self) -> Json {
        let reply = ok(&self.f, "welds", &[]);
        reply.get("welds").unwrap().array().unwrap()[0].clone()
    }
    fn filled(&self) -> f64 {
        text(&self.read(), &["volume_mm3"]).parse().unwrap()
    }
    /// The volumes of the main and the secondary part.
    fn volumes(&self) -> [f64; 2] {
        [&self.main, &self.secondary].map(|id| volume(&self.f, id))
    }
}

#[track_caller]
fn near(found: f64, expected: f64) {
    assert!((found - expected).abs() < 0.5, "{found} of {expected}");
}

#[test]
fn every_groove_takes_out_of_the_parts_what_the_weld_fills() {
    let whole = 200.0 * 100.0 * 10.0;
    for kind in ["v", "bevel", "u", "j"] {
        for size in ["full", "6"] {
            for side in ["arrow", "other", "both"] {
                if size == "6" && side == "both" {
                    continue;
                }
                let joint = Joint::butt();
                joint.weld(&["--type", kind, "--size", size, "--side", side]);
                let [main, secondary] = joint.volumes();
                let lost = [whole - main, whole - secondary];
                let case = format!("{kind} {size} {side}: {lost:?} {}", joint.filled());
                assert_eq!(joint.read().get("uncut"), Ok(&Json::Bool(false)), "{case}");
                // A groove that would thin the metal out to nothing keeps a hair at the root:
                // 0.02 mm, over the reach of the groove and the 100 mm of the seam.
                let slack = match (size, side) {
                    ("full", "both") => 60.0,
                    ("full", _) => 30.0,
                    _ => 0.5,
                };
                assert!((lost[0] + lost[1] - joint.filled()).abs() < slack, "{case}");
                // V and U cut both parts alike, bevel and J only the secondary one.
                if matches!(kind, "v" | "u") {
                    assert!((lost[0] - lost[1]).abs() < slack / 2.0, "{case}");
                } else {
                    assert!(lost[0] == 0.0 && lost[1] > 1.0, "{case}");
                }
            }
        }
    }
}

#[test]
fn a_gap_and_a_square_groove_part_the_plates() {
    let joint = Joint::butt();
    joint.weld(&[
        "--type", "square", "--size", "full", "--side", "arrow", "--gap", "2",
    ]);
    let [main, secondary] = joint.volumes();
    near(400_000.0 - main - secondary, 2.0 * 10.0 * 100.0);
    near(joint.filled(), 2000.0);
}

#[test]
fn a_rib_is_bevelled_and_the_plate_under_it_stays_whole() {
    for (side, both) in [("arrow", false), ("both", true)] {
        let joint = Joint::tee();
        joint.weld(&["--type", "bevel", "--size", "full", "--side", side]);
        let [main, secondary] = joint.volumes();
        near(main, 1_600_000.0);
        // 45 degrees through 10 mm from one side, through 5 mm from each of two.
        let area = if both { 25.0 } else { 50.0 };
        let lost = 160_000.0 - secondary;
        assert!((lost - area * 200.0).abs() < 45.0, "{side}: {lost}");
    }
}

#[test]
fn the_cuts_change_and_go_with_the_weld() {
    let joint = Joint::butt();
    let whole = joint.volumes();
    joint.weld(&["--type", "v", "--size", "full", "--side", "arrow"]);
    let cut = joint.volumes();
    assert!(cut[0] < whole[0] && cut[1] < whole[1]);
    // The groove is one revision and one undo step with its weld.
    ok(&joint.f, "undo-revision", &[]);
    assert_eq!(joint.volumes(), whole);
    ok(&joint.f, "redo-revision", &[]);
    assert_eq!(joint.volumes(), cut);
    // A wider groove cuts more, measured on the whole plates: the penetration stays 10 mm.
    joint.update(&["--angle-rad", "1.5"]);
    let wide = joint.volumes();
    assert!(wide[0] < cut[0] && wide[1] < cut[1]);
    near(400_000.0 - wide[0] - wide[1], joint.filled());
    // A property that does not shape the groove leaves the cuts alone.
    joint.update(&["--name", "Seam"]);
    assert_eq!(joint.volumes(), wide);
    joint.update(&["--prepare", "none"]);
    assert_eq!(joint.volumes(), whole);
    assert_eq!(joint.read().get("uncut"), Ok(&Json::Bool(false)));
    joint.update(&["--prepare", "auto"]);
    assert_eq!(joint.volumes(), wide);
    // A root face stays with the weld when it leaves the parts alone: they may be cut already.
    joint.update(&["--root-face", "2"]);
    let faced = joint.filled();
    joint.update(&["--prepare", "none"]);
    assert_eq!(joint.volumes(), whole);
    near(joint.filled(), faced);
    joint.update(&["--prepare", "auto"]);
    // A fillet has no groove.
    joint.update(&["--type", "bevel"]);
    assert_eq!(joint.volumes()[0], whole[0]);
    ok(&joint.f, "delete-element", &["--id", WELD]);
    assert_eq!(joint.volumes(), whole);
}

#[test]
fn the_cuts_follow_the_parts() {
    let joint = Joint::butt();
    let whole = joint.volumes();
    joint.weld(&["--type", "v", "--size", "full", "--side", "arrow"]);
    let cut = joint.volumes();
    let shift = |by: &str| {
        let args = [
            "--id",
            &joint.secondary,
            "--move-from",
            "0,0,0",
            "--move-to",
            by,
        ];
        ok(&joint.f, "update-element", &args);
    };
    // Half of the joint is left, then none of it, then all of it.
    shift("0,50,0");
    let half = joint.volumes();
    near(whole[0] - half[0], (whole[0] - cut[0]) / 2.0);
    near(whole[1] - half[1], (whole[1] - cut[1]) / 2.0);
    shift("0,200,0");
    assert_eq!(joint.volumes(), whole);
    shift("0,-250,0");
    assert_eq!(joint.volumes(), cut);
    // A thicker plate gets a deeper groove: the penetration is found again.
    let args = ["--id", joint.secondary.as_str(), "--thickness", "8"];
    ok(&joint.f, "update-element", &args);
    let thin = joint.volumes();
    assert!(thin[1] < cut[1] * 0.81, "{thin:?}");
    near(
        whole[0] - thin[0] + whole[1] * 0.8 - thin[1],
        joint.filled(),
    );
}

#[test]
fn a_copy_of_a_grooved_part_is_whole_and_its_cuts_answer_to_the_weld() {
    let joint = Joint::butt();
    let whole = joint.volumes();
    joint.weld(&["--type", "v", "--size", "full", "--side", "arrow"]);
    let args = ["--id", &joint.main, "--offset", "0,0,500"];
    let copy = ok(&joint.f, "copy-element", &args);
    let copy = text(&copy, &["element", "element_id"]);
    assert_eq!(volume(&joint.f, &copy), whole[0]);
}

#[test]
fn parts_modelled_with_a_gap_are_cut_from_their_own_edges() {
    let whole = 200.0 * 100.0 * 10.0;
    let tan = 30.0_f64.to_radians().tan();
    // The gap of the weld is there already, wider than it, and narrower.
    for (x, gap, reach) in [("202", 2.0, 0.0), ("202", 1.0, -0.5), ("201", 2.0, 0.5)] {
        let joint = Joint::apart(x);
        let size = ["--type", "v", "--size", "full", "--side", "arrow"];
        joint.weld(&[&size[..], &["--gap", &gap.to_string(), "--root-face", "2"]].concat());
        // The bevel over 8 mm and, where the edge has to go back, the strip beside the gap.
        let bevel = 8.0 * tan + f64::min(reach, 0.0);
        let area = bevel * bevel / tan / 2.0 + f64::max(reach, 0.0) * 10.0;
        for volume in joint.volumes() {
            near(whole - volume, area * 100.0);
        }
    }
    // A square groove finds its gap there and cuts nothing.
    let joint = Joint::apart("202");
    let square = ["--type", "square", "--size", "full", "--side", "arrow"];
    joint.weld(&[&square[..], &["--gap", "2"]].concat());
    assert_eq!(joint.volumes(), [whole; 2]);
    assert_eq!(joint.read().get("uncut"), Ok(&Json::Bool(false)));
}
