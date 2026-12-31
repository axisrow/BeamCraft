// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! "Model in clicks": the part list of the clip against a frame built from the EN library.

use super::{Demo, MATERIALS, PROFILES, STEEL, mass_kg, number, scripted};

use crate::support::{list, script_lines, text};

use beamcraft_json::Json;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

/// The clip prints a mass to 0.1 kg.
const SHOWN_KG: f64 = 0.05;
/// The clip weighs a column at its catalogue's nominal 125.0 kg/m, 750.0 kg. BeamCraft derives
/// 124.815 kg/m from the section area, 1.11 kg less over six metres. That gap is PARTIAL, not a
/// match, and it is nearly the whole difference of the total: 29186.9 kg against 29206.7 kg.
const NOMINAL_KG: f64 = 1.2;

/// The three rows of the clip's part list: kind, name, profile and length in millimetres
/// (frames 750 and 930).
const COLUMN: (&str, &str, &str, f64) = ("column", "COLUMN", "HEA400", 6000.0);
const LONG: (&str, &str, &str, f64) = ("beam", "RAFTER", "IPE400", 12093.4);
const SHORT: (&str, &str, &str, f64) = ("beam", "RAFTER", "IPE400", 7648.5);

const COLUMNS: [&str; 3] = [
    "019a7bf0-0000-7000-8000-000000962001",
    "019a7bf0-0000-7000-8000-000000962002",
    "019a7bf0-0000-7000-8000-000000962003",
];
const RAFTERS: [&str; 4] = [
    "019a7bf0-0000-7000-8000-000000962004",
    "019a7bf0-0000-7000-8000-000000962005",
    "019a7bf0-0000-7000-8000-000000962006",
    "019a7bf0-0000-7000-8000-000000962007",
];

/// A point of a reply.
fn coords(point: &Json) -> [f64; 3] {
    let values: Vec<f64> = point
        .array()
        .unwrap()
        .iter()
        .map(|value| value.float().unwrap())
        .collect();
    [values[0], values[1], values[2]]
}

/// The start and the end of a member's axis in the world. A copy keeps the axis points of its
/// source and stands where its placement puts it.
fn axis(member: &Json) -> Vec<[f64; 3]> {
    let shift = coords(
        member
            .get("placement")
            .unwrap()
            .get("translation_mm")
            .unwrap(),
    );
    list(member, "axis_points_mm")
        .iter()
        .map(|point| {
            let own = coords(point);
            [own[0] + shift[0], own[1] + shift[1], own[2] + shift[2]]
        })
        .collect()
}

/// One row of the clip's part list: `qty` members of a kind, a name, a profile and a length, all
/// in S355J2, weighing together what the clip shows, to the tolerance per member.
fn row(members: &[Json], part: (&str, &str, &str, f64), qty: usize, shown_kg: f64, tol_kg: f64) {
    let (kind, name, profile, length) = part;
    let found: Vec<&Json> = members
        .iter()
        .filter(|member| {
            text(member, "kind") == kind
                && text(member, "name") == name
                && text(member, "profile_name") == profile
                && (number(member, "axis_length_mm") - length).abs() < 0.001
        })
        .collect();
    assert_eq!(found.len(), qty, "{name} {profile} {length}");
    assert!(
        found
            .iter()
            .all(|member| text(member, "material_name") == STEEL),
        "{name} {profile}: material"
    );
    let mass: f64 = found.iter().map(|member| mass_kg(member)).sum();
    assert!(
        (mass - shown_kg).abs() < tol_kg * qty as f64,
        "{name} {profile}: {mass} kg against {shown_kg}"
    );
}

#[test]
fn the_frame_and_its_five_copies_match_the_part_list() {
    let f = Demo::new();
    let steel = f.define("define-material", "--library", MATERIALS, STEEL);
    let hea = f.define("define-profile", "--library", PROFILES, "HEA400");
    let ipe = f.define("define-profile", "--library", PROFILES, "IPE400");
    // Frame 1980 (33.0 s): beam 5 rises 1261.25 over 12000, the only slope the clip shows. The
    // clip gives lengths, not end points: the frame is the fixture's own, two naves whose
    // rafters run from column top to ridge at that slope.
    let slope: f64 = 1261.25 / 12000.0;
    let run = |length: f64| length / slope.hypot(1.0);
    let (long, short) = (12093.4, 7648.5);
    let (x_ridge, x_middle, x_ridge_far, x_far) = (
        run(long),
        2.0 * run(long),
        2.0 * run(long) + run(short),
        2.0 * (run(long) + run(short)),
    );
    let (eave, ridge, ridge_far) = (
        6000.0,
        6000.0 + run(long) * slope,
        6000.0 + run(short) * slope,
    );
    let store = f.store();
    let point = |x: f64, z: f64| format!("{x},0,{z}");
    let column = |id: &str, x: f64| {
        scripted(&format!(
            "create-member --store {store} --new-id {id} --kind column --name COLUMN \
             --start {} --end {} --profile-digest {hea} --material-digest {steel}",
            point(x, 0.0),
            point(x, eave)
        ))
    };
    let rafter = |id: &str, from: (f64, f64), to: (f64, f64)| {
        scripted(&format!(
            "create-member --store {store} --new-id {id} --kind beam --name RAFTER \
             --start {} --end {} --profile-digest {ipe} --material-digest {steel}",
            point(from.0, from.1),
            point(to.0, to.1)
        ))
    };
    script_lines(
        &f.shared.root,
        &store,
        &[
            column(COLUMNS[0], 0.0),
            column(COLUMNS[1], x_middle),
            column(COLUMNS[2], x_far),
            rafter(RAFTERS[0], (0.0, eave), (x_ridge, ridge)),
            rafter(RAFTERS[1], (x_ridge, ridge), (x_middle, eave)),
            rafter(RAFTERS[2], (x_middle, eave), (x_ridge_far, ridge_far)),
            rafter(RAFTERS[3], (x_ridge_far, ridge_far), (x_far, eave)),
        ],
    );

    // Frame 750 (12.5 s), the part list of one frame: B1 3 x COLUMN HEA400 6000, B2 2 x RAFTER
    // IPE400 12093.4, B3 2 x RAFTER IPE400 7648.5; 2250.0, 1603.6 and 1014.2 kg.
    let one = f.members(&store);
    assert_eq!(
        one.len(),
        7,
        "the copy dialog of frames 795 and 825 selects 7 objects"
    );
    row(&one, COLUMN, 3, 2250.0, NOMINAL_KG);
    row(&one, LONG, 2, 1603.6, SHOWN_KG);
    row(&one, SHORT, 2, 1014.2, SHOWN_KG);

    // Frames 795 and 825 (13.25 and 13.75 s): Move / copy of the 7 objects, dX 0, dY 6000, dZ 0,
    // 5 copies, each one a step further.
    let ids = [COLUMNS.as_slice(), RAFTERS.as_slice()].concat().join(",");
    let arrayed = f.ok(
        "array-linear",
        &[
            "--id",
            &ids,
            "--direction",
            "0,1,0",
            "--distances",
            "5*6000",
        ],
    );
    assert_eq!(text(&arrayed, "outcome"), "element_arrayed");
    assert_eq!(list(&arrayed, "elements").len(), 35);

    // Frame 930 (15.5 s): B1 18, B2 12, B3 12; 13500.0, 9621.5 and 6085.2 kg, 29206.7 in total.
    let all = f.members(&store);
    assert_eq!(all.len(), 42);
    row(&all, COLUMN, 18, 13500.0, NOMINAL_KG);
    row(&all, LONG, 12, 9621.5, SHOWN_KG);
    row(&all, SHORT, 12, 6085.2, SHOWN_KG);

    // Each of the seven stands once in every frame: the same X and Z, 6000 further along Y.
    for source in &one {
        let from = axis(source);
        let mut steps: Vec<f64> = all
            .iter()
            .filter_map(|member| {
                let to = axis(member);
                (0..2)
                    .all(|end| {
                        (from[end][0] - to[end][0]).abs() < 1e-6
                            && (from[end][2] - to[end][2]).abs() < 1e-6
                    })
                    .then(|| to[0][1])
            })
            .collect();
        steps.sort_by(f64::total_cmp);
        assert_eq!(steps.len(), 6, "{}", text(source, "element_id"));
        for (step, k) in steps.iter().zip(0..6) {
            assert!((step - 6000.0 * f64::from(k)).abs() < 1e-6, "{steps:?}");
        }
    }
    let distinct: BTreeSet<String> = all
        .iter()
        .map(|member| text(member, "element_id"))
        .collect();
    assert_eq!(distinct.len(), 42, "no copy is duplicated and none is lost");

    // Not parity: the answers of the two exports the clip's part list would come from. The clip
    // lists three marks, B1, B2 and B3 with 18, 12 and 12, each with its length, a surface area
    // and a weight (frame 930). `export-bom` groups by kind, profile and material, so one row
    // holds both rafter lengths, and its area is a sum of section areas, not a surface.
    let (elements, summary) = (
        f.shared.root.join("bom.csv"),
        f.shared.root.join("bom-summary.csv"),
    );
    f.ok(
        "export-bom",
        &[
            "--out",
            elements.to_str().unwrap(),
            "--summary",
            summary.to_str().unwrap(),
        ],
    );
    let listed = fs::read_to_string(&summary).unwrap();
    assert_eq!(listed.trim().lines().count(), 3, "{listed}");
    for (prefix, count, length_mm, area_m2, mass_kg) in [
        ("beam,IPE400,S355J2,", 24u64, 236902.8, 0.2027, 15706.92),
        ("column,HEA400,S355J2,", 18, 108000.0, 0.2862, 13480.02),
    ] {
        let line = listed
            .lines()
            .find(|line| line.starts_with(prefix))
            .unwrap();
        let fields: Vec<&str> = line.split(',').collect();
        assert_eq!(fields[3].parse::<u64>().unwrap(), count, "{line}");
        assert!(
            (fields[4].parse::<f64>().unwrap() - length_mm).abs() < 0.1,
            "{line}"
        );
        assert!(
            (fields[5].parse::<f64>().unwrap() - area_m2).abs() < 0.0001,
            "{line}"
        );
        assert!(
            (fields[7].parse::<f64>().unwrap() - mass_kg).abs() < SHOWN_KG,
            "{line}"
        );
    }
    // `preview-numbering` gives the eighteen columns one mark and a rising and a falling rafter
    // of one length a mark each, four of six. It writes nothing.
    let before = text(&f.ok("open-revision", &[]), "revision_id");
    let preview = f.ok("preview-numbering", &[]);
    let marks: BTreeMap<String, u64> = list(&preview, "groups")
        .iter()
        .map(|group| {
            (
                text(group, "position"),
                group.get("count").unwrap().unsigned().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        marks,
        [
            ("B1".to_owned(), 6),
            ("B2".to_owned(), 6),
            ("B3".to_owned(), 6),
            ("B4".to_owned(), 6),
            ("C1".to_owned(), 18)
        ]
        .into_iter()
        .collect()
    );
    assert_eq!(text(&f.ok("open-revision", &[]), "revision_id"), before);
}
