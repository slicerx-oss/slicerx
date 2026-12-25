// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! heimdall's collision check through whole requests: each kind of collision on a plate built for it, the fixes
//! it offers, shards, and no strike on plates the makers' own rules accept, for every shipped printer.

use serde_json::{Value, json};
use std::sync::Arc;
mod common;

use sx_core::api::{self, Mesh, MeshPart, SliceRequest, SliceRun};
use sx_core::collide::report::FixKind;
use sx_core::collide::{Kind, Part, Severity};

fn cuboid(x: [f32; 2], y: [f32; 2], z: [f32; 2], slot: u8) -> MeshPart {
    let mut positions = Vec::new();
    for zi in z {
        for (xi, yi) in [(x[0], y[0]), (x[1], y[0]), (x[1], y[1]), (x[0], y[1])] {
            positions.push([xi, yi, zi]);
        }
    }
    let mut triangles = vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7]];
    for k in 0..4u32 {
        let n = (k + 1) % 4;
        triangles.push([k, n, 4 + n]);
        triangles.push([k, 4 + n, 4 + k]);
    }
    MeshPart {
        name: format!("part {slot}"),
        slot,
        color: None,
        positions,
        triangles,
        paint: Vec::new(),
        support_paint: Vec::new(),
        seam_paint: Vec::new(),
        fuzzy_paint: Vec::new(),
        paint_texts: Vec::new(),
    }
}

fn mesh(parts: Vec<MeshPart>) -> Arc<Mesh> {
    Arc::new(Mesh {
        name: "box".into(),
        parts,
        ..Mesh::default()
    })
}

/// A box `w` by `d` by `h` mm with its front left corner at the origin.
fn block(w: f32, d: f32, h: f32) -> Arc<Mesh> {
    mesh(vec![cuboid([0.0, w], [0.0, d], [0.0, h], 1)])
}

/// Slices `objects` (name, mesh, x, y) by object, in that order, with `extra` settings and options.
fn run(objects: &[(&str, Arc<Mesh>, f32, f32)], extra: Value, options: Value) -> SliceRun {
    let (req, load) = request(objects, extra, options);
    common::run_request(&req, &load).unwrap()
}

/// The request [`run`] slices (its config before the test base) and its mesh loader.
fn request(
    objects: &[(&str, Arc<Mesh>, f32, f32)],
    extra: Value,
    options: Value,
) -> (SliceRequest, impl Fn(&str) -> sx_core::Result<Arc<Mesh>> + use<>) {
    let mut cfg = json!({"brim_width": 0, "skirt_loops": 0, "print_sequence": "by object"});
    if let Value::Object(m) = extra {
        cfg.as_object_mut().unwrap().extend(m);
    }
    let list: Vec<Value> = objects
        .iter()
        .map(|(name, _, x, y)| json!({"id": name, "name": name, "mesh": name, "transform": [1,0,0,0, 0,1,0,0, 0,0,1,0, x,y,0,1]}))
        .collect();
    let mut req = json!({"plate": {"objects": list}, "config": cfg});
    req["options"] = options;
    let req: SliceRequest = serde_json::from_value(req).unwrap();
    let meshes: Vec<(String, Arc<Mesh>)> = objects
        .iter()
        .map(|(n, m, _, _)| ((*n).to_owned(), m.clone()))
        .collect();
    let load = move |id: &str| {
        Ok(meshes
            .iter()
            .find(|(n, _)| n == id)
            .map(|(_, m)| m.clone())
            .unwrap())
    };
    (req, load)
}

fn kinds(r: &SliceRun) -> Vec<(Kind, Part, Severity, String, String)> {
    r.report
        .collisions
        .iter()
        .map(|c| (c.kind, c.part, c.severity, c.object_id.clone(), c.hit_id.clone()))
        .collect()
}

#[test]
fn the_gantry_clips_a_tall_object_printed_first_and_printing_it_last_clears_it() {
    let rod = json!({"extruder_clearance_height_to_rod": 10, "extruder_clearance_dist_to_rod": 40});
    let r = run(
        &[
            ("tall", block(20.0, 20.0, 20.0), 60.0, 100.0),
            ("low", block(20.0, 20.0, 6.0), 140.0, 100.0),
        ],
        rod.clone(),
        json!({}),
    );
    assert_eq!(
        kinds(&r),
        [(
            Kind::Gantry,
            Part::Gantry,
            Severity::Hit,
            "low".into(),
            "tall".into()
        )]
    );
    let c = &r.report.collisions[0];
    assert!(
        (c.limit_mm - 10.0).abs() < 1e-6 && (c.hit_height_mm - 20.0).abs() < 0.1,
        "{c:?}"
    );
    // 20 mm against a beam 10 mm over the first layer's nozzle: about 9.8 mm deep, from the low box's first layer.
    assert!((c.depth_mm - 9.8).abs() < 0.3, "{}", c.depth_mm);
    assert!(c.time_s > 0.0 && c.time_s < r.report.stats.time_s);
    // The low box's first layer comes after the tall box's last.
    assert!(c.layer >= 100, "{}", c.layer);
    let order = r
        .report
        .collision_fixes
        .iter()
        .find(|f| f.kind == FixKind::Reorder)
        .unwrap();
    assert_eq!(order.order, ["low", "tall"]);
    assert!(order.one_click && order.clears == [0]);
    assert!(
        r.report
            .collision_fixes
            .iter()
            .any(|f| f.kind == FixKind::ByLayer && f.one_click)
    );
    // In that order nothing meets: the tall box prints over the finished low one, which is under the rod.
    let r = run(
        &[
            ("low", block(20.0, 20.0, 6.0), 140.0, 100.0),
            ("tall", block(20.0, 20.0, 20.0), 60.0, 100.0),
        ],
        rod,
        json!({}),
    );
    assert!(r.report.collisions.is_empty(), "{:?}", kinds(&r));
}

#[test]
fn the_gantry_counts_only_within_its_reach_and_the_frame_counts_everywhere() {
    let tall = json!({"extruder_clearance_height_to_rod": 10, "extruder_clearance_dist_to_rod": 40});
    // 100 mm apart in y, past the 40 mm reach of the beam
    let far = [
        ("first", block(20.0, 20.0, 20.0), 60.0, 40.0),
        ("second", block(20.0, 20.0, 6.0), 60.0, 160.0),
    ];
    assert!(run(&far, tall.clone(), json!({})).report.collisions.is_empty());
    let r = run(
        &far,
        json!({"extruder_clearance_height_to_rod": 10, "extruder_clearance_height_to_lid": 15}),
        json!({}),
    );
    assert_eq!(
        kinds(&r),
        [(
            Kind::Gantry,
            Part::Lid,
            Severity::Hit,
            "second".into(),
            "first".into()
        )]
    );
    assert!((r.report.collisions[0].limit_mm - 15.0).abs() < 1e-6);
    // 30 mm apart in y is within it
    let near = [
        ("first", block(20.0, 20.0, 20.0), 60.0, 40.0),
        ("second", block(20.0, 20.0, 6.0), 60.0, 90.0),
    ];
    let r = run(&near, tall, json!({}));
    assert!(
        kinds(&r)
            .iter()
            .any(|k| k.0 == Kind::Gantry && k.2 == Severity::Hit)
    );
}

#[test]
fn objects_under_the_hotend_need_no_clearance_and_taller_ones_inside_the_radius_are_close_calls() {
    // Two 2 mm plates 10 mm apart: only the nozzle could reach them, and it does not.
    let thin = [
        ("a", block(20.0, 20.0, 2.0), 60.0, 100.0),
        ("b", block(20.0, 20.0, 2.0), 90.0, 100.0),
    ];
    assert!(run(&thin, json!({}), json!({})).report.collisions.is_empty());
    // The first one 2 mm and the second 6 mm: the hotend passes over the first (Orca and Bambu Studio refuse it).
    let mixed = [
        ("a", block(20.0, 20.0, 2.0), 60.0, 100.0),
        ("b", block(20.0, 20.0, 6.0), 90.0, 100.0),
    ];
    assert!(run(&mixed, json!({}), json!({})).report.collisions.is_empty());
    // 30 mm apart against a 40 mm radius: the generic head clears, the profile's margin does not.
    let apart = |gap: f32| {
        [
            ("tall", block(20.0, 20.0, 20.0), 60.0, 100.0),
            ("short", block(20.0, 20.0, 6.0), 80.0 + gap, 100.0),
        ]
    };
    let r = run(&apart(30.0), json!({}), json!({}));
    assert_eq!(
        kinds(&r),
        [(
            Kind::Hotend,
            Part::Toolhead,
            Severity::Close,
            "short".into(),
            "tall".into()
        )]
    );
    assert!((r.report.collisions[0].limit_mm - 40.0).abs() < 1e-6);
    assert!(
        r.report
            .collision_fixes
            .iter()
            .any(|f| f.kind == FixKind::Spread && f.mm == Some(11.0))
    );
    assert!(
        run(&apart(41.0), json!({}), json!({}))
            .report
            .collisions
            .is_empty()
    );
    let r = run(&apart(41.0), json!({"extruder_clearance_radius": 60}), json!({}));
    assert_eq!(r.report.collisions.len(), 1);
    // A skirt around each object that reaches toward the other brings the nozzle inside the radius.
    let six = [
        ("a", block(20.0, 20.0, 6.0), 60.0, 100.0),
        ("b", block(20.0, 20.0, 6.0), 125.0, 100.0),
    ];
    assert!(run(&six, json!({}), json!({})).report.collisions.is_empty());
    let skirt = json!({"skirt_type": "perobject", "skirt_loops": 2, "skirt_distance": 25});
    assert_eq!(run(&six, skirt, json!({})).report.collisions.len(), 1);
}

#[test]
fn the_strike_sits_on_the_parts_material_where_the_gantry_meets_it() {
    // A T: a stem 10 mm wide up to 30 mm under a slab 50 mm wide from 30 to 40 mm. The beam 10 mm over the low box's
    // nozzle meets the stem only; the slab's columns stand taller but hold nothing at that height.
    let tee = mesh(vec![
        cuboid([20.0, 30.0], [0.0, 20.0], [0.0, 30.0], 1),
        cuboid([0.0, 50.0], [0.0, 20.0], [30.0, 40.0], 1),
    ]);
    let rod = json!({"extruder_clearance_height_to_rod": 10, "extruder_clearance_dist_to_rod": 40});
    let r = run(
        &[
            ("tee", tee, 40.0, 100.0),
            ("low", block(20.0, 20.0, 4.0), 140.0, 100.0),
        ],
        rod,
        json!({}),
    );
    let c = r
        .report
        .collisions
        .iter()
        .find(|c| c.kind == Kind::Gantry)
        .expect("the gantry strike");
    for p in [c.point, c.worst_point] {
        // inside the stem's cross-section at the beam's height (the tee's own frame: x 60 to 70, y 100 to 120)
        assert!(p[0] >= 60.0 - 0.01 && p[0] <= 70.0 + 0.01, "{p:?}");
        assert!(p[1] >= 100.0 - 0.01 && p[1] <= 120.0 + 0.01, "{p:?}");
        assert!(p[2] >= 10.0 && p[2] < 11.0, "{p:?}");
    }
}

#[test]
fn a_delta_has_no_gantry_to_strike() {
    let plate = [
        ("tall", block(20.0, 20.0, 20.0), 60.0, 100.0),
        ("low", block(20.0, 20.0, 6.0), 140.0, 100.0),
    ];
    let rod = json!({"extruder_clearance_height_to_rod": 10, "extruder_clearance_dist_to_rod": 40});
    let gantry = |r: &SliceRun| {
        r.report
            .collisions
            .iter()
            .filter(|c| c.part == Part::Gantry)
            .count()
    };
    assert_eq!(gantry(&run(&plate, rod.clone(), json!({}))), 1);
    let mut delta = rod.clone();
    delta["printer_structure"] = json!("delta");
    assert_eq!(gantry(&run(&plate, delta, json!({}))), 0);
    // FLSun's profiles leave the structure out
    assert_eq!(gantry(&run(&plate, rod, json!({"printerId": "flsun-v400"}))), 0);
}

/// The A1 and A1 mini as the app sends them: Orca's Bambu Lab profiles carry the max radius in
/// `extruder_clearance_radius`, so `extruder_clearance_max_radius` is left at its default.
fn a1(mini: bool) -> (Value, Value) {
    let cfg = json!({
        "printer_model": if mini { "Bambu Lab A1 mini" } else { "Bambu Lab A1" },
        "extruder_clearance_radius": 73, "extruder_clearance_height_to_rod": 25,
        "extruder_clearance_dist_to_rod": 56.5, "extruder_clearance_height_to_lid": if mini { 180 } else { 256 },
        "nozzle_height": 4.76,
        "printable_area": if mini { json!(["0x0", "180x0", "180x180", "0x180"]) } else { json!(["0x0", "256x0", "256x256", "0x256"]) },
    });
    (
        cfg,
        json!({"printerId": if mini { "bambu-a1-mini" } else { "bambu-a1" }}),
    )
}

/// The A1's head is drawn from photos, not measured, so its shape decides nothing: the profile's 73 mm radius blocks a
/// pair closer than that, as Bambu Studio refuses it, with no new order offered that would only swap the pair, and
/// past the radius nothing of the head strikes.
#[test]
fn an_estimated_head_is_held_to_the_profiles_radius() {
    let blocks = |r: &SliceRun| {
        kinds(r)
            .into_iter()
            .filter(|k| k.2 == Severity::Hit && k.1 == Part::Clearance)
            .count()
    };
    let shaped = |r: &SliceRun| {
        kinds(r)
            .into_iter()
            .filter(|k| k.2 == Severity::Hit && k.1 == Part::Toolhead)
            .count()
    };
    let (cfg, opts) = a1(false);
    // QA's 3 mm layout: a 64 mm plinth, 40 mm tall, printed last between two short parts 3 mm away
    let r = run(
        &[
            ("cylinder", block(20.0, 20.0, 10.0), 73.0, 118.0),
            ("box", block(20.0, 20.0, 10.0), 163.0, 118.0),
            ("plinth", block(64.0, 20.0, 40.0), 96.0, 118.0),
        ],
        cfg.clone(),
        opts.clone(),
    );
    assert!(blocks(&r) > 0, "{:?}", kinds(&r));
    let c = r
        .report
        .collisions
        .iter()
        .find(|c| c.part == Part::Clearance)
        .unwrap();
    assert!((c.limit_mm - 73.0).abs() < 1e-6, "{c:?}");
    // no order clears a pair held to a radius both ways; printing by layer does
    assert!(
        !r.report
            .collision_fixes
            .iter()
            .any(|f| f.kind == FixKind::Reorder)
    );
    assert!(
        r.report
            .collision_fixes
            .iter()
            .any(|f| f.kind == FixKind::ByLayer && f.one_click)
    );
    // the same plate with the plinth first: its gantry strikes could be cleared by printing it last, but that order
    // still breaks the radius, so no reorder is offered there either
    let (cfg2, opts2) = a1(false);
    let r = run(
        &[
            ("plinth", block(64.0, 20.0, 40.0), 96.0, 118.0),
            ("cylinder", block(20.0, 20.0, 10.0), 73.0, 118.0),
            ("box", block(20.0, 20.0, 10.0), 163.0, 118.0),
        ],
        cfg2,
        opts2,
    );
    assert!(blocks(&r) > 0, "{:?}", kinds(&r));
    assert!(
        !r.report
            .collision_fixes
            .iter()
            .any(|f| f.kind == FixKind::Reorder),
        "{:?}",
        r.report.collision_fixes
    );
    // QA's 25 mm and 32 mm gaps: inside 73 mm, blocked the same way
    for gap in [25.0, 32.0] {
        let r = run(
            &[
                ("tall", block(20.0, 20.0, 20.0), 60.0, 100.0),
                ("low", block(20.0, 20.0, 6.0), 80.0 + gap, 100.0),
            ],
            cfg.clone(),
            opts.clone(),
        );
        assert_eq!(blocks(&r), 1, "{gap}: {:?}", kinds(&r));
        assert_eq!(shaped(&r), 0, "{gap}: {:?}", kinds(&r));
    }
    // 80 mm apart: outside the radius, nothing
    let r = run(
        &[
            ("tall", block(20.0, 20.0, 20.0), 20.0, 100.0),
            ("low", block(20.0, 20.0, 6.0), 120.0, 100.0),
        ],
        cfg,
        opts,
    );
    assert!(r.report.collisions.is_empty(), "{:?}", kinds(&r));
    // the A1 mini, a row with the tall part first: the gantry meets it, the drawn head never does
    let (cfg, opts) = a1(true);
    let r = run(
        &[
            ("tall", block(20.0, 20.0, 60.0), 80.0, 80.0),
            ("left", block(20.0, 20.0, 10.0), 15.0, 80.0),
            ("right", block(20.0, 20.0, 10.0), 145.0, 80.0),
        ],
        cfg,
        opts,
    );
    assert_eq!(shaped(&r), 0, "{:?}", kinds(&r));
    assert!(kinds(&r).iter().any(|k| k.0 == Kind::Gantry), "{:?}", kinds(&r));
    // every gantry strike sits on the tall part, never at the nozzle
    for c in r.report.collisions.iter().filter(|c| c.kind == Kind::Gantry) {
        assert!(
            c.point[0] >= 79.9 && c.point[0] <= 100.1 && c.point[2] > 20.0,
            "{c:?}"
        );
    }
}

/// The showcase's layout: two short parts forward of a tall one, past the A1's 73 mm radius and at the edge of its
/// gantry's 56.5 mm band. The gantry strikes land on the tall part, never at the nozzle, and printing it last clears
/// them.
#[test]
fn a_strike_at_the_edge_of_the_gantry_band_lands_on_the_part() {
    let (cfg, opts) = a1(false);
    let r = run(
        &[
            ("tall", block(64.0, 22.0, 60.0), 96.0, 117.0),
            ("left", block(20.0, 20.0, 10.0), 6.0, 50.0),
            ("right", block(20.0, 20.0, 10.0), 230.0, 50.0),
        ],
        cfg,
        opts,
    );
    let gantry: Vec<_> = r
        .report
        .collisions
        .iter()
        .filter(|c| c.kind == Kind::Gantry)
        .collect();
    assert_eq!(gantry.len(), 2, "{:?}", kinds(&r));
    for c in gantry {
        assert!(
            c.point[0] >= 95.9 && c.point[0] <= 160.1 && c.point[1] >= 116.9 && c.point[2] > 20.0,
            "{c:?}"
        );
    }
    assert!(
        !r.report.collisions.iter().any(|c| c.part == Part::Clearance),
        "{:?}",
        kinds(&r)
    );
    let order = r
        .report
        .collision_fixes
        .iter()
        .find(|f| f.kind == FixKind::Reorder)
        .expect("a new order");
    assert_eq!(order.order, ["left", "right", "tall"]);
}

/// A box of the head ends at its top: a part that reaches past the top only above the head does not meet it.
#[test]
fn the_head_has_a_top() {
    // a shelf from 120 to 124 mm on a thin post at its far side: the X1's head, under 100 mm tall, runs beneath it
    let shelf = mesh(vec![
        cuboid([0.0, 4.0], [0.0, 40.0], [0.0, 124.0], 1),
        cuboid([4.0, 60.0], [0.0, 40.0], [120.0, 124.0], 1),
    ]);
    let r = run(
        &[
            ("shelf", shelf, 40.0, 100.0),
            ("low", block(10.0, 10.0, 2.0), 80.0, 115.0),
        ],
        json!({"extruder_clearance_height_to_rod": 150, "extruder_clearance_height_to_lid": 200}),
        json!({"printerId": "bambu-x1-carbon"}),
    );
    let head = kinds(&r)
        .into_iter()
        .filter(|k| k.0 == Kind::Hotend && k.2 == Severity::Hit)
        .count();
    assert_eq!(head, 0, "{:?}", kinds(&r));
}

/// A part narrow below and wide above can clear the lower piece of the head and still stand in the way of the one over it.
#[test]
fn a_wide_top_over_a_thin_stem_meets_the_upper_part_of_the_head() {
    // A 60 mm cap from 26 to 33 mm on a 10 mm stem: beside it the P1S's hotend (up to 20 mm over the nozzle) finds only
    // air under the cap, and the body above it runs into the cap, which ends below the 34 mm of the gantry.
    let mushroom = mesh(vec![
        cuboid([25.0, 35.0], [25.0, 35.0], [0.0, 26.0], 1),
        cuboid([0.0, 60.0], [0.0, 60.0], [26.0, 33.0], 1),
    ]);
    let r = run(
        &[
            ("mushroom", mushroom, 70.0, 70.0),
            ("tile", block(15.0, 15.0, 4.0), 135.0, 92.5),
        ],
        json!({
            "printer_model": "Bambu Lab P1S", "extruder_clearance_max_radius": 68, "extruder_clearance_height_to_rod": 34,
            "extruder_clearance_dist_to_rod": 33, "extruder_clearance_height_to_lid": 90, "nozzle_height": 4.2,
            "printable_area": ["0x0", "256x0", "256x256", "0x256"], "printable_height": 250,
        }),
        json!({"printerId": "bambu-p1s"}),
    );
    let hit = (
        Kind::Hotend,
        Part::Toolhead,
        Severity::Hit,
        "tile".into(),
        "mushroom".into(),
    );
    assert!(kinds(&r).contains(&hit), "{:?}", kinds(&r));
}

#[test]
fn the_nozzle_strikes_only_where_it_touches_the_part() {
    // A low box 3 mm beside a tall one printed before it: the toolhead's body reaches the tall box, the nozzle tip does
    // not, and no travel runs through it.
    let r = run(
        &[
            ("tall", block(20.0, 20.0, 20.0), 60.0, 100.0),
            ("low", block(20.0, 20.0, 2.0), 83.0, 100.0),
        ],
        json!({}),
        json!({}),
    );
    let tip: Vec<_> = kinds(&r)
        .into_iter()
        .filter(|k| k.1 == Part::Nozzle || k.0 == Kind::NozzleTravelThroughPart)
        .collect();
    assert!(tip.is_empty(), "{tip:?}");
}

#[test]
fn the_toolhead_hits_a_tall_neighbor_and_the_order_that_clears_it_is_offered() {
    // A 5 mm box 8 mm beside a 30 mm one: the generic head's body (from 12 mm up, 22 mm to the side) meets it; the
    // other way round nothing as low as the box reaches past the nozzle's sock.
    let objects = [
        ("tall", block(20.0, 20.0, 30.0), 60.0, 100.0),
        ("low", block(20.0, 20.0, 5.0), 88.0, 100.0),
    ];
    let r = run(&objects, json!({}), json!({}));
    let hit = r
        .report
        .collisions
        .iter()
        .find(|c| c.kind == Kind::Hotend && c.severity == Severity::Hit)
        .expect("a toolhead hit");
    assert_eq!(
        (hit.object_id.as_str(), hit.hit_id.as_str(), hit.part),
        ("low", "tall", Part::Toolhead)
    );
    assert!(hit.push_mm > 5.0, "{}", hit.push_mm);
    // The strike sits on the tall box's side facing the low one.
    assert!(hit.point[0] > 75.0 && hit.point[0] < 81.0, "{:?}", hit.point);
    let order = r
        .report
        .collision_fixes
        .iter()
        .find(|f| f.kind == FixKind::Reorder)
        .unwrap();
    assert_eq!(order.order, ["low", "tall"]);
}

/// A box `w` by `d` by `h` mm whose every face is cut into an `n` by `n` grid of squares (`12 n^2` triangles), the
/// way a scanned or sculpted part is finely meshed.
fn fine_block(width: f32, depth: f32, height: f32, cuts: u32) -> Arc<Mesh> {
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut triangles: Vec<[u32; 3]> = Vec::new();
    #[allow(clippy::cast_precision_loss, reason = "a grid of a few hundred steps")]
    let step = |i: u32| i as f32 / cuts as f32;
    // Each face: an origin and two edges; the corners are listed so the normal points out.
    let faces: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
        ([0.0, 0.0, 0.0], [0.0, depth, 0.0], [width, 0.0, 0.0]),
        ([0.0, 0.0, height], [width, 0.0, 0.0], [0.0, depth, 0.0]),
        ([0.0, 0.0, 0.0], [width, 0.0, 0.0], [0.0, 0.0, height]),
        ([0.0, depth, 0.0], [0.0, 0.0, height], [width, 0.0, 0.0]),
        ([0.0, 0.0, 0.0], [0.0, 0.0, height], [0.0, depth, 0.0]),
        ([width, 0.0, 0.0], [0.0, depth, 0.0], [0.0, 0.0, height]),
    ];
    for (origin, a, b) in faces {
        let base = u32::try_from(positions.len()).unwrap();
        for row in 0..=cuts {
            for col in 0..=cuts {
                let (along, up) = (step(col), step(row));
                positions.push([0, 1, 2].map(|k| origin[k] + along * a[k] + up * b[k]));
            }
        }
        let corner = |col: u32, row: u32| base + row * (cuts + 1) + col;
        for row in 0..cuts {
            for col in 0..cuts {
                triangles.push([corner(col, row), corner(col + 1, row), corner(col + 1, row + 1)]);
                triangles.push([corner(col, row), corner(col + 1, row + 1), corner(col, row + 1)]);
            }
        }
    }
    let mut part = cuboid([0.0, 1.0], [0.0, 1.0], [0.0, 1.0], 1);
    part.positions = positions;
    part.triangles = triangles;
    mesh(vec![part])
}

/// [`run`] on a session kept after the run, and how much work the run's collision walks did
/// ([`api::Prepared::collide_work`]).
fn counted(objects: &[(&str, Arc<Mesh>, f32, f32)]) -> (SliceRun, sx_core::collide::Work) {
    let (mut req, load) = request(objects, json!({}), json!({}));
    req.config = common::with_base(&req.config);
    let prepared = api::prepare(&req, &load).unwrap();
    let r = api::run_prepared(&req, &prepared, &api::NoProgress).unwrap();
    (r, prepared.collide_work())
}

#[test]
fn a_toolhead_hit_on_a_finely_meshed_neighbor_is_found_as_on_a_plain_box_and_quickly() {
    // The toolhead hit of the test above, with the tall box cut into 43,200 triangles. Where the head meets the part
    // is looked up on the mesh at every probe that may strike, so the check must not scan the whole mesh each time:
    // before, a plate like this took minutes. The counts of the check's work, kept in a test build, are the bound;
    // a clock moves with the machine's load. On this plate the walks read 34,318 triangles of the box's surface and
    // test 7,826,460 by their box (8,416 and 48,232 on the plain box). With every query walking the whole mesh, as
    // before, they read about 569 million and test about 182 million; with the cell lists gone but the box tests
    // kept, they read about 387 million and test the same 182 million. Making the obstacles' surface cell lists
    // takes 65,932 entries and their height grids sample 65,932 cells; each time either is made again adds tens of
    // thousands, and listing or sampling every cell for every triangle takes about 19 million.
    // Only the slicing of the mesh itself is not counted. The clock guards that alone, at 120 s, about 6 times the
    // 20.3 s a hosted Windows runner once took for the whole slice.
    let started = std::time::Instant::now();
    let plain = run(
        &[
            ("tall", block(20.0, 20.0, 30.0), 60.0, 100.0),
            ("low", block(20.0, 20.0, 5.0), 88.0, 100.0),
        ],
        json!({}),
        json!({}),
    );
    let fine_plate = [
        ("tall", fine_block(20.0, 20.0, 30.0, 60), 60.0, 100.0),
        ("low", block(20.0, 20.0, 5.0), 88.0, 100.0),
    ];
    let fine_started = std::time::Instant::now();
    let fine = run(&fine_plate, json!({}), json!({}));
    let took = fine_started.elapsed().as_secs_f64();
    let (counted_run, work) = counted(&fine_plate);
    assert_eq!(kinds(&counted_run), kinds(&fine));
    let hit = |r: &SliceRun| {
        r.report
            .collisions
            .iter()
            .find(|c| c.kind == Kind::Hotend && c.severity == Severity::Hit)
            .cloned()
            .expect("a toolhead hit")
    };
    let (a, b) = (hit(&plain), hit(&fine));
    assert_eq!(kinds(&plain), kinds(&fine));
    assert_eq!(
        (b.object_id.as_str(), b.hit_id.as_str(), b.part),
        ("low", "tall", Part::Toolhead)
    );
    // The same box, so the same strike: where it lands, how deep and how far the head must move.
    for k in 0..3 {
        assert!(
            (a.point[k] - b.point[k]).abs() < 0.05,
            "{:?} against {:?}",
            a.point,
            b.point
        );
    }
    assert!(
        (a.depth_mm - b.depth_mm).abs() < 0.05,
        "{} against {}",
        a.depth_mm,
        b.depth_mm
    );
    assert!(
        (a.push_mm - b.push_mm).abs() < 0.05,
        "{} against {}",
        a.push_mm,
        b.push_mm
    );
    let sx_core::collide::Work {
        reads,
        looks,
        listed,
        raised,
    } = work;
    eprintln!(
        "fine plate: {took:.2} s, whole test {:.2} s, {reads} reads, {looks} box tests, {listed} cell list entries, \
         {raised} grid cells",
        started.elapsed().as_secs_f64()
    );
    // Counted only in a build with debug assertions, as the tests run; a release build reads 0 and fails here.
    assert!(reads > 0 && reads <= 36_000, "{reads} triangle reads");
    assert!(looks <= 8_100_000, "{looks} triangle box tests");
    assert!(listed > 0 && listed <= 69_000, "{listed} cell list entries");
    assert!(raised > 0 && raised <= 69_000, "{raised} grid cells");
    // The slicing of the mesh, which nothing counts.
    assert!(took < 120.0, "{took:.1} s");
}

#[test]
fn copies_of_a_finely_meshed_part_stacked_in_one_place_are_checked_quickly() {
    // Parts added to a by-object plate land on one spot until Arrange moves them. Each copy's walk meets every other
    // copy at every layer, and each probe asks a copy's mesh whether a point is inside it. Before, the same point was
    // asked again for every copy and every row, and this plate took about 30 s in a test build (12 copies of a
    // 4,800-triangle block); now each answer is kept for the layer, and it takes about 4 s. The bound is on the work
    // instead of the clock, which moves with the machine's load: the check reads about 48.2 million triangles of the
    // copies' surfaces here, and about 388 million when nothing is kept and the inside test searches the surface first.
    let part = fine_block(20.0, 20.0, 12.0, 20);
    let names: Vec<String> = (0..12).map(|k| format!("copy {k}")).collect();
    let objects: Vec<(&str, Arc<Mesh>, f32, f32)> = names
        .iter()
        .map(|name| (name.as_str(), part.clone(), 100.0, 100.0))
        .collect();
    let (req, load) = request(&objects, json!({}), json!({}));
    let (check, reads) = api::check_plate_counted(&req, &load, &|| false).unwrap();
    assert!(!check.collisions.is_empty(), "the stacked copies meet");
    // Counted only in a build with debug assertions, as the tests run; a release build reads 0 and fails here.
    assert!(reads > 0 && reads <= 50_000_000, "{reads} triangle reads");
}

#[test]
fn a_travel_between_the_islands_of_one_object_runs_through_the_object_printed_before() {
    // Two 4 mm feet 120 mm apart, one object, with a 15 mm box between them printed first.
    let feet = mesh(vec![
        cuboid([0.0, 15.0], [0.0, 15.0], [0.0, 4.0], 1),
        cuboid([120.0, 135.0], [0.0, 15.0], [0.0, 4.0], 1),
    ]);
    let r = run(
        &[
            ("box", block(15.0, 15.0, 15.0), 90.0, 100.0),
            ("feet", feet, 30.0, 100.0),
        ],
        json!({"extruder_clearance_height_to_rod": 60}),
        json!({}),
    );
    let travel = r
        .report
        .collisions
        .iter()
        .find(|c| c.kind == Kind::NozzleTravelThroughPart)
        .unwrap_or_else(|| panic!("{:?}", kinds(&r)));
    assert_eq!(
        (travel.object_id.as_str(), travel.hit_id.as_str()),
        ("feet", "box")
    );
    assert!(travel.depth_mm > 10.0);
    assert!(
        r.report
            .collision_fixes
            .iter()
            .any(|f| f.kind == FixKind::RaiseLift && !f.one_click)
    );
}

/// A U1 plate: a 30 mm box at the back in the way to the dock, printed first, then a two-color box at the front.
fn u1_plate(change: &str) -> SliceRun {
    let (objects, cfg, options) = u1_request(change);
    run(&objects, cfg, options)
}

/// A plate's objects (name, mesh, x, y), settings and options, as [`run`] takes them.
type PlateRequest<const N: usize> = ([(&'static str, Arc<Mesh>, f32, f32); N], Value, Value);

/// [`u1_plate`]'s objects, settings and options.
fn u1_request(change: &str) -> PlateRequest<2> {
    let two = mesh(vec![
        cuboid([0.0, 14.0], [0.0, 14.0], [0.0, 3.0], 1),
        cuboid([14.0, 28.0], [0.0, 14.0], [0.0, 3.0], 2),
    ]);
    (
        [
            ("back", block(30.0, 20.0, 30.0), 25.0, 200.0),
            ("front", two, 30.0, 40.0),
        ],
        json!({
            "printer_model": "Snapmaker U1",
            "nozzle_diameter": [0.4, 0.4, 0.4, 0.4],
            "printable_area": ["0.5x1", "270.5x1", "270.5x271", "0.5x271"],
            "printable_height": 270,
            "enable_prime_tower": false,
            "change_filament_gcode": change,
        }),
        json!({"printerId": "snapmaker-u1"}),
    )
}

#[test]
fn a_tool_change_to_the_u1_dock_crosses_a_box_printed_before_unless_the_change_lifts_over_it() {
    let r = u1_plate("T[next_extruder]");
    let trip = r
        .report
        .collisions
        .iter()
        .find(|c| matches!(c.kind, Kind::ToolChange | Kind::Dock))
        .unwrap_or_else(|| panic!("{:?}", kinds(&r)));
    assert_eq!((trip.object_id.as_str(), trip.hit_id.as_str()), ("front", "back"));
    assert!(trip.change.is_some());
    assert!(trip.hit_height_mm > 29.0, "{trip:?}");
    assert!(
        r.report
            .collision_fixes
            .iter()
            .any(|f| f.kind == FixKind::MoveObject && f.object_id.as_deref() == Some("back"))
    );
    // The maker's change G-code lifts over the highest layer printed so far.
    let r = u1_plate("G1 Z{max_layer_z + 2}\nT[next_extruder]");
    assert!(
        !r.report
            .collisions
            .iter()
            .any(|c| matches!(c.kind, Kind::ToolChange | Kind::Dock)),
        "{:?}",
        kinds(&r)
    );
}

#[test]
fn shards_report_the_same_collisions_as_one_run() {
    let rod = json!({"extruder_clearance_height_to_rod": 10});
    let objects = [
        ("tall", block(20.0, 20.0, 20.0), 60.0, 100.0),
        ("low", block(20.0, 20.0, 6.0), 140.0, 100.0),
    ];
    let one = run(&objects, rod.clone(), json!({"shards": 1}));
    let four = run(&objects, rod, json!({"shards": 4}));
    assert!(!one.report.collisions.is_empty());
    assert_eq!(one.report.collisions, four.report.collisions);
    assert_eq!(one.report.collision_fixes, four.report.collision_fixes);
}

/// The G-code, preview and report of a run, the report without its wall time.
fn output(run: &SliceRun) -> (Vec<u8>, Vec<u8>, Value) {
    let mut report = serde_json::to_value(&run.report).unwrap();
    if let Some(m) = report.as_object_mut() {
        m.remove("wallMs");
        m.remove("stageMicros");
    }
    (run.gcode.clone(), run.preview.clone(), report)
}

/// Each edit of `edits` on a session kept from the plate's first request: the same session key, and the kept
/// session gives a fresh slice's G-code, preview and report. Returns the edits that did not.
fn kept_session_misses(
    objects: &[(&str, Arc<Mesh>, f32, f32)],
    extra: Value,
    options: Value,
    edits: &[(&str, Value)],
) -> Vec<String> {
    let (mut req, load) = request(objects, extra, options);
    req.config = common::with_base(&req.config);
    let hash = |id: &str| load(id).ok().map(|m| m.content_hash());
    let prepared = api::prepare(&req, &load).unwrap();
    let first = api::run_prepared(&req, &prepared, &sx_core::NoProgress).unwrap();
    assert!(!first.report.collisions.is_empty());
    let mut missed = Vec::new();
    for (key, value) in edits {
        let mut edited = req.clone();
        edited.config[*key] = value.clone();
        assert_eq!(
            api::session_key(&edited, &hash),
            api::session_key(&req, &hash),
            "{key}"
        );
        let fresh = api::run_request(&edited, &load).unwrap();
        let kept = api::run_prepared(&edited, &prepared, &sx_core::NoProgress).unwrap();
        let (fresh, kept) = (output(&fresh), output(&kept));
        if kept.0 != fresh.0 {
            missed.push(format!("{key}: other G-code"));
        }
        if kept.1 != fresh.1 {
            missed.push(format!("{key}: other preview"));
        }
        if kept.2 != fresh.2 {
            missed.push(format!(
                "{key}: other report, kept {} {}, fresh {} {}",
                kept.2["collisions"],
                kept.2["collisionFixes"],
                fresh.2["collisions"],
                fresh.2["collisionFixes"]
            ));
        }
    }
    missed
}

/// Travel, retraction, Z hop, Z speed and the change G-code are read every run, not when the session was prepared:
/// on a session a host keeps, an edit of one reports the collisions and fixes a fresh slice does.
#[test]
fn a_kept_session_reports_collisions_with_the_edited_travel_lift_and_change_settings() {
    let mut missed = Vec::new();
    // The gantry plate: printing by layer is offered, its cost from travel, retraction, Z hop and Z speed.
    missed.extend(kept_session_misses(
        &[
            ("tall", block(20.0, 20.0, 20.0), 60.0, 100.0),
            ("low", block(20.0, 20.0, 6.0), 140.0, 100.0),
        ],
        json!({"extruder_clearance_height_to_rod": 10, "extruder_clearance_dist_to_rod": 40}),
        json!({}),
        &[
            ("travel_speed", json!([60])),
            ("retraction_length", json!([3])),
            ("retraction_speed", json!([10])),
            ("z_hop", json!([2])),
            ("machine_max_speed_z", json!([4, 4])),
        ],
    ));
    // A travel through the part printed before: the raised lift offered, its height from Z hop, its cost from Z speed.
    let feet = mesh(vec![
        cuboid([0.0, 15.0], [0.0, 15.0], [0.0, 4.0], 1),
        cuboid([120.0, 135.0], [0.0, 15.0], [0.0, 4.0], 1),
    ]);
    missed.extend(kept_session_misses(
        &[
            ("box", block(15.0, 15.0, 15.0), 90.0, 100.0),
            ("feet", feet, 30.0, 100.0),
        ],
        json!({"extruder_clearance_height_to_rod": 60}),
        json!({}),
        &[("z_hop", json!([1.5])), ("machine_max_speed_z", json!([4, 4]))],
    ));
    // The U1 dock trip crosses the back box until the change G-code lifts over what is printed.
    let (objects, cfg, options) = u1_request("T[next_extruder]");
    missed.extend(kept_session_misses(
        &objects,
        cfg,
        options,
        &[(
            "change_filament_gcode",
            json!("G1 Z{max_layer_z + 2}\nT[next_extruder]"),
        )],
    ));
    assert!(missed.is_empty(), "{}", missed.join("\n"));
}

#[test]
fn printing_by_layer_has_nothing_to_check() {
    let objects = [
        ("tall", block(20.0, 20.0, 20.0), 60.0, 100.0),
        ("low", block(20.0, 20.0, 6.0), 85.0, 100.0),
    ];
    let r = run(
        &objects,
        json!({"print_sequence": "by layer", "extruder_clearance_height_to_rod": 5}),
        json!({}),
    );
    assert!(r.report.collisions.is_empty());
}

/// An object of a test plate: its name (also its mesh id), mesh and place, mm.
type Placed = (String, Arc<Mesh>, f32, f32);

/// A number of a profile value as Orca writes them: a string, or the first of a list.
fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Array(a) => a.first().and_then(num),
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

/// A by-object row of 12 mm boxes along the middle of the bed of `machine`, spaced as the maker's rule asks
/// (`extruder_clearance_max_radius` on a Bambu Lab printer, `extruder_clearance_radius` elsewhere), the last one taller
/// than the gantry and printed last. None when the bed holds fewer than two.
fn makers_plate(id: &str, m: &serde_json::Map<String, Value>) -> Option<Vec<Placed>> {
    let get = |k: &str, d: f64| m.get(k).and_then(num).unwrap_or(d);
    let radius = if id.starts_with("bambu-") {
        get("extruder_clearance_max_radius", 68.0)
    } else {
        get("extruder_clearance_radius", 40.0)
    };
    let rod = get("extruder_clearance_height_to_rod", 40.0);
    let area: Vec<[f64; 2]> = m["printable_area"]
        .as_array()?
        .iter()
        .filter_map(|p| {
            let (x, y) = p.as_str()?.split_once('x')?;
            Some([x.parse().ok()?, y.parse().ok()?])
        })
        .collect();
    let (x0, x1) = area
        .iter()
        .fold((f64::MAX, f64::MIN), |a, p| (a.0.min(p[0]), a.1.max(p[0])));
    let (y0, y1) = area
        .iter()
        .fold((f64::MAX, f64::MIN), |a, p| (a.0.min(p[1]), a.1.max(p[1])));
    let size = 12.0;
    let gap = radius + 2.0;
    let fits = |n: u32| f64::from(n) * size + f64::from(n - 1) * gap + 20.0 <= x1 - x0;
    let n = if fits(3) {
        3
    } else if fits(2) {
        2
    } else {
        return None;
    };
    let tall = (rod * 1.3).min(get("printable_height", 250.0) - 10.0).max(12.0);
    #[allow(clippy::cast_possible_truncation, reason = "plate positions in mm")]
    Some(
        (0..n)
            .map(|i| {
                let h = if i + 1 == n { tall } else { 8.0 };
                let x = x0 + 10.0 + f64::from(i) * (size + gap);
                (
                    format!("o{i}"),
                    block(size as f32, size as f32, h as f32),
                    x as f32,
                    f64::midpoint(y0, y1) as f32,
                )
            })
            .collect(),
    )
}

/// For every shipped printer: a by-object row of boxes spaced as the maker's own rule asks, the tallest last,
/// meets nothing.
#[test]
fn no_strike_on_plates_the_makers_rules_accept() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../profiles/machine.json");
    let file: Value = serde_json::from_slice(&std::fs::read(root).unwrap()).unwrap();
    let mut checked = 0;
    for (id, model) in file["models"].as_object().unwrap() {
        let m = model["machine"].as_object().unwrap();
        let Some(objects) = makers_plate(id, m) else {
            continue;
        };
        let mut cfg = Value::Object(m.clone());
        cfg.as_object_mut().unwrap().extend(
            json!({"brim_width": 0, "skirt_loops": 0, "print_sequence": "by object", "enable_prime_tower": false})
                .as_object()
                .unwrap()
                .clone(),
        );
        let list: Vec<Value> = objects
            .iter()
            .map(|(name, _, x, y)| json!({"id": name, "name": name, "mesh": name, "transform": [1,0,0,0, 0,1,0,0, 0,0,1,0, x,y,0,1]}))
            .collect();
        let req: SliceRequest = serde_json::from_value(json!({
            "plate": {"objects": list},
            "config": cfg,
            "options": {"printerId": id, "emitPreview": false},
        }))
        .unwrap();
        let r = match common::run_request(&req, &move |k: &str| {
            Ok(objects
                .iter()
                .find(|(n, ..)| n == k)
                .map(|(_, m, ..)| m.clone())
                .unwrap())
        }) {
            Ok(r) => r,
            // A profile this engine cannot slice by object is no plate to check.
            Err(api::Error::Config { .. }) => continue,
            Err(e) => panic!("{id}: {e}"),
        };
        let hits: Vec<_> = r
            .report
            .collisions
            .iter()
            .filter(|c| c.severity == Severity::Hit)
            .map(|c| format!("{:?} {:?} {}", c.kind, c.part, c.hit_id))
            .collect();
        assert!(hits.is_empty(), "{id}: {hits:?}");
        checked += 1;
    }
    assert!(checked > 40, "{checked}");
}

#[test]
fn overlapping_objects_printed_by_layer_report_their_crossing_paths_and_the_arrange_fix() {
    // Different settings keep the objects apart in slicing, so their walls cross where they overlap.
    let req: SliceRequest = serde_json::from_value(json!({
        "plate": {"objects": [
            {"id": "a", "name": "a", "mesh": "a", "transform": [1,0,0,0, 0,1,0,0, 0,0,1,0, 60,100,0,1]},
            {"id": "b", "name": "b", "mesh": "a", "transform": [1,0,0,0, 0,1,0,0, 0,0,1,0, 70,105,0,1], "settings": {"wall_loops": 3}},
            {"id": "c", "name": "c", "mesh": "a", "transform": [1,0,0,0, 0,1,0,0, 0,0,1,0, 160,100,0,1]},
        ]},
        "config": {"brim_width": 0, "skirt_loops": 0},
    }))
    .unwrap();
    let cube = block(20.0, 20.0, 4.0);
    let r = common::run_request(&req, &move |_: &str| Ok(cube.clone())).unwrap();
    let pairs: Vec<_> = kinds(&r)
        .into_iter()
        .filter(|k| k.0 == Kind::PathConflict)
        .collect();
    assert_eq!(pairs.len(), 1, "{:?}", kinds(&r));
    assert_eq!((pairs[0].3.as_str(), pairs[0].4.as_str()), ("b", "a"));
    let c = r
        .report
        .collisions
        .iter()
        .find(|c| c.kind == Kind::PathConflict)
        .unwrap();
    assert!(
        c.last_layer > c.layer,
        "every layer is counted, not only the first"
    );
    assert!(
        r.report
            .collision_fixes
            .iter()
            .any(|f| f.kind == FixKind::Arrange && f.one_click)
    );
    assert!(
        !r.report
            .collision_fixes
            .iter()
            .any(|f| f.kind == FixKind::ByLayer)
    );
}

/// The X1's exclusion area (the cutter and purge corner) and bed, from the shipped profile.
fn x1_bed() -> Value {
    let root = format!("{}/../..", env!("CARGO_MANIFEST_DIR"));
    let all: Value = serde_json::from_slice(
        &std::fs::read(format!("{root}/packages/profiles/resolved/bambu-lab.json")).unwrap(),
    )
    .unwrap();
    let machine = &all["models"]["bambu-x1"]["machine"];
    assert!(
        machine["bed_exclude_area"]
            .as_array()
            .is_some_and(|z| z.len() == 4)
    );
    json!({
        "bed_exclude_area": machine["bed_exclude_area"],
        "printable_area": machine["printable_area"],
        "print_sequence": "by layer",
    })
}

/// The travels of `gcode`'s layers (from the first layer change on), as XY segments, mm.
fn travels(gcode: &[u8]) -> Vec<([f64; 2], [f64; 2])> {
    let text = String::from_utf8_lossy(gcode);
    let mut at: Option<[f64; 2]> = None;
    let mut started = false;
    let mut out = Vec::new();
    for line in text.lines() {
        if line.starts_with(";LAYER_CHANGE") || line.starts_with("; CHANGE_LAYER") {
            started = true;
        }
        let code = line.split(';').next().unwrap_or("");
        if !(code.starts_with("G0") || code.starts_with("G1")) {
            continue;
        }
        let word = |c: char| {
            code.split_whitespace()
                .find_map(|w| w.strip_prefix(c).and_then(|v| v.parse::<f64>().ok()))
        };
        let (x, y) = (word('X'), word('Y'));
        let next = match (x, y, at) {
            (None, None, _) => continue,
            (x, y, Some(p)) => [x.unwrap_or(p[0]), y.unwrap_or(p[1])],
            (Some(x), Some(y), None) => [x, y],
            _ => continue,
        };
        if started
            && word('E').is_none_or(|e| e <= 0.0)
            && let Some(p) = at
        {
            out.push((p, next));
        }
        at = Some(next);
    }
    out
}

/// The nearest a segment comes to the box `[x0, y0, x1, y1]` (0 inside), sampled at 2000 points along it.
fn nearest_to_box(from: [f64; 2], to: [f64; 2], area: [f64; 4]) -> f64 {
    (0..=2000_u32)
        .map(|k| {
            let t = f64::from(k) / 2000.0;
            let at = [from[0] + t * (to[0] - from[0]), from[1] + t * (to[1] - from[1])];
            let dx = (area[0] - at[0]).max(at[0] - area[2]).max(0.0);
            let dy = (area[1] - at[1]).max(at[1] - area[3]).max(0.0);
            (dx * dx + dy * dy).sqrt()
        })
        .fold(f64::INFINITY, f64::min)
}

#[test]
fn a_travel_across_the_x1_exclusion_area_goes_round_it() {
    // The X1 keeps 0 to 18 mm by 0 to 28 mm clear. One box stands over that corner and one to its right: printed by
    // layer, the straight travel between them would cut across the corner, though neither box prints in it.
    let corner = run(
        &[
            ("over", block(10.0, 10.0, 1.0), 2.0, 32.0),
            ("right", block(10.0, 10.0, 1.0), 30.0, 2.0),
        ],
        x1_bed(),
        json!({}),
    );
    assert!(
        corner.report.collisions.iter().all(|c| c.kind != Kind::KeepOut),
        "{:?}",
        kinds(&corner)
    );
    // Every travel keeps the nozzle's width (0.4 mm) from the corner and stays on the bed.
    let moves = travels(&corner.gcode);
    assert!(!moves.is_empty());
    for (a, b) in moves {
        assert!(
            nearest_to_box(a, b, [0.0, 0.0, 18.0, 28.0]) >= 0.4 - 0.05,
            "{a:?} to {b:?}"
        );
        for p in [a, b] {
            assert!(
                (0.0..=256.0).contains(&p[0]) && (0.0..=256.0).contains(&p[1]),
                "{p:?}"
            );
        }
    }
}

#[test]
fn a_zone_across_the_bed_is_lifted_over_or_still_reported() {
    // A band from edge to edge, a box on each side: no way round stays on the bed.
    let band = |hop: f64| {
        json!({
            "bed_exclude_area": [[0, 100], [256, 100], [256, 110], [0, 110]],
            "printable_area": [[0, 0], [256, 0], [256, 256], [0, 256]],
            "print_sequence": "by layer",
            "z_hop": hop,
        })
    };
    let plate = [
        ("below", block(10.0, 10.0, 1.0), 50.0, 80.0),
        ("above", block(10.0, 10.0, 1.0), 50.0, 120.0),
    ];
    // With a travel lift in the profile, the travel lifts over the band: no hit, and a lift on every layer.
    let lifted = run(&plate, band(0.4), json!({}));
    assert!(
        lifted.report.collisions.iter().all(|c| c.kind != Kind::KeepOut),
        "{:?}",
        kinds(&lifted)
    );
    // Every travel across the band runs above the layer by the lift.
    let text = String::from_utf8_lossy(&lifted.gcode);
    let (mut layer_z, mut z, mut at) = (0.0_f64, 0.0_f64, None::<f64>);
    let mut crossings = 0;
    for line in text.lines() {
        if let Some(v) = line.strip_prefix(";Z:") {
            layer_z = v.trim().parse().unwrap_or(layer_z);
        }
        let code = line.split(';').next().unwrap_or("");
        let word = |c: char| {
            code.split_whitespace()
                .find_map(|w| w.strip_prefix(c).and_then(|v| v.parse::<f64>().ok()))
        };
        if !(code.starts_with("G0") || code.starts_with("G1")) {
            continue;
        }
        if let Some(v) = word('Z') {
            z = v;
        }
        if let Some(y) = word('Y') {
            if let Some(y0) = at
                && word('E').is_none()
                && (y0 - 105.0) * (y - 105.0) < 0.0
                && layer_z > 0.0
            {
                crossings += 1;
                assert!(
                    z >= layer_z + 0.4 - 1e-6,
                    "a travel across the band at Z {z} on the layer at {layer_z}"
                );
            }
            at = Some(y);
        }
    }
    assert!(crossings > 0);
    // Without one, it cannot be cleared: reported as before.
    let flat = run(&plate, band(0.0), json!({}));
    let hits: Vec<_> = flat
        .report
        .collisions
        .iter()
        .filter(|c| c.kind == Kind::KeepOut)
        .collect();
    assert!(!hits.is_empty(), "{:?}", kinds(&flat));
    assert!(hits.iter().all(|c| c.hit_id == "exclusion-area"));
}

#[test]
fn a_print_in_the_a1_wrap_check_corner_is_no_keep_out_hit() {
    // An object in the nozzle wrap check corner prints there: the printer skips its check on such a plate
    // (`in_head_wrap_detect_zone`), so neither its paths nor its travels into the corner are a collision.
    let zone = json!({"head_wrap_detect_zone": ["226x224", "256x224", "256x256", "226x256"], "printable_area": ["0x0", "256x0", "256x256", "0x256"]});
    // Wholly in the corner by layer and by object, and across its edge (220 to 235).
    for (at, sequence) in [(235.0, "by layer"), (235.0, "by object"), (220.0, "by layer")] {
        let mut settings = zone.clone();
        settings["print_sequence"] = json!(sequence);
        let corner = run(
            &[
                ("box", block(15.0, 15.0, 4.0), at, at),
                ("away", block(15.0, 15.0, 4.0), 100.0, 100.0),
            ],
            settings,
            json!({}),
        );
        assert!(
            !corner.report.collisions.iter().any(|c| c.kind == Kind::KeepOut),
            "{at} {sequence}: {:?}",
            kinds(&corner)
        );
        assert!(
            !corner
                .report
                .collision_fixes
                .iter()
                .any(|f| f.kind == FixKind::MoveObject && f.object_id.as_deref() == Some("box")),
            "{at} {sequence}"
        );
    }
    let away = run(&[("box", block(15.0, 15.0, 4.0), 100.0, 100.0)], zone, json!({}));
    assert!(away.report.collisions.is_empty());
}

#[test]
fn a_print_in_an_excluded_area_at_the_a1_corner_is_still_blocked() {
    // The same box and corner as an excluded area (`bed_exclude_area`): the safety preflight blocks it, as before.
    let zone = json!({"bed_exclude_area": ["226x224", "256x224", "256x256", "226x256"], "printable_area": ["0x0", "256x0", "256x256", "0x256"]});
    let (req, load) = request(&[("box", block(15.0, 15.0, 4.0), 235.0, 235.0)], zone, json!({}));
    let Err(sx_core::Error::Blocked(why)) = common::run_request(&req, &load) else {
        panic!("not blocked")
    };
    assert!(why.contains("toolpaths enter an excluded bed area"), "{why}");
}

/// A collision as the result JSON writes it, for the fields a reader picks the struck part and its region by.
fn written(c: &sx_core::collide::Collision) -> Value {
    serde_json::to_value(c).unwrap()
}

/// The struck region a collision writes, `[min, max]` mm, or a message naming what is missing.
fn contact(c: &sx_core::collide::Collision) -> [[f64; 3]; 2] {
    let v = written(c);
    let corner = |key: &str| -> [f64; 3] {
        let p = v[key].as_array().unwrap_or_else(|| panic!("no {key}: {v}"));
        [0, 1, 2].map(|i| p[i].as_f64().unwrap())
    };
    [corner("contactMin"), corner("contactMax")]
}

#[test]
fn the_gantry_contact_box_spans_the_part_above_the_rod() {
    let rod = json!({"extruder_clearance_height_to_rod": 10, "extruder_clearance_dist_to_rod": 40});
    let r = run(
        &[
            ("tall", block(20.0, 20.0, 20.0), 60.0, 100.0),
            ("low", block(20.0, 20.0, 6.0), 140.0, 100.0),
        ],
        rod,
        json!({}),
    );
    let c = r
        .report
        .collisions
        .iter()
        .find(|c| c.kind == Kind::Gantry)
        .expect("the gantry strike");
    // The beam meets the tall box, which printed first: that box is the part struck.
    assert_eq!(written(c)["damagedId"], "tall", "{}", written(c));
    let [lo, hi] = contact(c);
    // Across the tall box's footprint (the beam's band holds all of it), from the beam's underside over the low box's
    // first layer up to the tall box's top.
    assert!(
        (lo[0] - 60.0).abs() < 0.01 && (hi[0] - 80.0).abs() < 0.01,
        "{lo:?} {hi:?}"
    );
    assert!(
        (lo[1] - 100.0).abs() < 0.01 && (hi[1] - 120.0).abs() < 0.01,
        "{lo:?} {hi:?}"
    );
    assert!(lo[2] > 10.0 && lo[2] < 10.6, "{lo:?}");
    assert!((hi[2] - 20.0).abs() < 0.1, "{hi:?}");
    // The deepest moment lies inside it.
    for i in 0..3 {
        let p = f64::from(c.worst_point[i]);
        assert!(
            p >= lo[i] - 0.01 && p <= hi[i] + 0.01,
            "{:?} outside {lo:?} {hi:?}",
            c.worst_point
        );
    }
}

#[test]
fn a_toolhead_hit_names_the_damaged_object() {
    let objects = [
        ("tall", block(20.0, 20.0, 30.0), 60.0, 100.0),
        ("low", block(20.0, 20.0, 5.0), 88.0, 100.0),
    ];
    let r = run(&objects, json!({}), json!({}));
    let hit = r
        .report
        .collisions
        .iter()
        .find(|c| c.kind == Kind::Hotend && c.severity == Severity::Hit)
        .expect("a toolhead hit");
    assert_eq!(hit.object_id, "low");
    assert_eq!(written(hit)["damagedId"], "tall", "{}", written(hit));
    // The region of the tall box inside the head's body at the deepest moment: on its side facing the low box, above
    // the body's underside and no higher than its top.
    let [lo, hi] = contact(hit);
    assert!(
        lo[0] >= 60.0 - 0.01 && (hi[0] - 80.0).abs() < 0.01,
        "{lo:?} {hi:?}"
    );
    assert!(
        lo[1] >= 100.0 - 0.01 && hi[1] <= 120.0 + 0.01 && hi[1] > lo[1],
        "{lo:?} {hi:?}"
    );
    assert!(
        lo[2] > 5.0 && hi[2] <= 30.0 + 0.01 && hi[2] > lo[2],
        "{lo:?} {hi:?}"
    );
}

#[test]
fn crossing_paths_strike_the_later_object_and_box_every_crossing() {
    let req: SliceRequest = serde_json::from_value(json!({
        "plate": {"objects": [
            {"id": "a", "name": "a", "mesh": "a", "transform": [1,0,0,0, 0,1,0,0, 0,0,1,0, 60,100,0,1]},
            {"id": "b", "name": "b", "mesh": "a", "transform": [1,0,0,0, 0,1,0,0, 0,0,1,0, 70,105,0,1], "settings": {"wall_loops": 3}},
        ]},
        "config": {"brim_width": 0, "skirt_loops": 0},
    }))
    .unwrap();
    let cube = block(20.0, 20.0, 4.0);
    let r = common::run_request(&req, &move |_: &str| Ok(cube.clone())).unwrap();
    let c = r
        .report
        .collisions
        .iter()
        .find(|c| c.kind == Kind::PathConflict)
        .expect("crossing paths");
    assert_eq!(written(c)["damagedId"], "b", "{}", written(c));
    // The crossings lie where the two cubes overlap (x 70 to 80, y 105 to 120), from the first layer they cross on to
    // the last.
    let [lo, hi] = contact(c);
    assert!(lo[0] >= 69.0 && hi[0] <= 81.0 && hi[0] > lo[0], "{lo:?} {hi:?}");
    assert!(lo[1] >= 104.0 && hi[1] <= 121.0 && hi[1] > lo[1], "{lo:?} {hi:?}");
    assert!(hi[2] > lo[2] + 1.0, "{lo:?} {hi:?}");
}

#[test]
fn a_keep_out_hit_strikes_the_object_printing_in_the_zone() {
    // A band excluded from edge to edge, a box on each side and no travel lift: the travels across it are hits of the
    // box each one leaves, boxed where they cross the band.
    let band = json!({
        "bed_exclude_area": [[0, 100], [256, 100], [256, 110], [0, 110]],
        "printable_area": [[0, 0], [256, 0], [256, 256], [0, 256]],
        "print_sequence": "by layer",
        "z_hop": 0,
    });
    let r = run(
        &[
            ("below", block(10.0, 10.0, 1.0), 50.0, 80.0),
            ("above", block(10.0, 10.0, 1.0), 50.0, 120.0),
        ],
        band,
        json!({}),
    );
    let hits: Vec<_> = r
        .report
        .collisions
        .iter()
        .filter(|c| c.kind == Kind::KeepOut)
        .collect();
    assert!(!hits.is_empty(), "{:?}", kinds(&r));
    for c in hits {
        assert_eq!(written(c)["damagedId"], c.object_id.as_str(), "{}", written(c));
        let [lo, hi] = contact(c);
        // In the band, between the boxes.
        assert!(lo[0] >= 50.0 - 0.5 && hi[0] <= 60.0 + 0.5, "{lo:?} {hi:?}");
        assert!(lo[1] >= 100.0 - 0.5 && hi[1] <= 110.0 + 0.5, "{lo:?} {hi:?}");
    }
}

#[test]
fn collision_positions_are_machine_coordinates_on_a_bed_that_does_not_start_at_zero() {
    // A bed whose printable area is centered on 0, 0: the plate's 0, 0 is the machine's -128, -128. The objects go out
    // in machine coordinates, as the app sends them, and every position comes back in them.
    let bed = json!({
        "printable_area": ["-128x-128", "128x-128", "128x128", "-128x128"],
        "extruder_clearance_height_to_rod": 10, "extruder_clearance_dist_to_rod": 40,
    });
    let r = run(
        &[
            ("tall", block(20.0, 20.0, 20.0), -60.0, -10.0),
            ("low", block(20.0, 20.0, 6.0), 20.0, -10.0),
        ],
        bed,
        json!({}),
    );
    let c = r
        .report
        .collisions
        .iter()
        .find(|c| c.kind == Kind::Gantry)
        .expect("the gantry strike");
    for p in [c.point, c.worst_point] {
        assert!(
            p[0] >= -60.01 && p[0] <= -39.99 && p[1] >= -10.01 && p[1] <= 10.01,
            "{p:?}"
        );
    }
    let [lo, hi] = contact(c);
    assert!(
        (lo[0] + 60.0).abs() < 0.01 && (hi[0] + 40.0).abs() < 0.01,
        "{lo:?} {hi:?}"
    );
    assert!(
        (lo[1] + 10.0).abs() < 0.01 && (hi[1] - 10.0).abs() < 0.01,
        "{lo:?} {hi:?}"
    );
}

#[test]
fn a_report_with_collisions_carries_the_plate_they_are_on_and_a_clean_one_none() {
    let cfg = json!({
        "extruder_clearance_height_to_rod": 10, "extruder_clearance_dist_to_rod": 40,
        "printable_area": ["0x0", "256x0", "256x256", "0x256"],
        "bed_exclude_area": ["0x0", "18x0", "18x28", "0x28"],
    });
    let r = run(
        &[
            ("tall", block(20.0, 20.0, 20.0), 60.0, 100.0),
            ("low", block(20.0, 20.0, 6.0), 140.0, 100.0),
        ],
        cfg.clone(),
        json!({}),
    );
    assert!(!r.report.collisions.is_empty());
    let plate = r
        .report
        .collision_plate
        .as_ref()
        .expect("the plate of the collisions");
    assert_eq!(
        plate.bed,
        [[0.0, 0.0], [256.0, 0.0], [256.0, 256.0], [0.0, 256.0]]
    );
    // Every object the collisions name is on it, under the same id, with its footprint where the request put it.
    let ids: Vec<&str> = plate.objects.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(ids, ["tall", "low"]);
    for c in &r.report.collisions {
        assert!(
            ids.contains(&c.object_id.as_str()) && ids.contains(&c.hit_id.as_str()),
            "{c:?}"
        );
    }
    let tall = &plate.objects[0];
    assert_eq!(tall.name, "tall");
    let (xs, ys): (Vec<f64>, Vec<f64>) = tall.hull.iter().map(|p| (p[0], p[1])).unzip();
    let span = |v: &[f64]| {
        [
            v.iter().copied().fold(f64::MAX, f64::min),
            v.iter().copied().fold(f64::MIN, f64::max),
        ]
    };
    assert_eq!(
        (span(&xs), span(&ys)),
        ([60.0, 80.0], [100.0, 120.0]),
        "{:?}",
        tall.hull
    );
    assert_eq!(plate.zones.len(), 1);
    assert_eq!(plate.zones[0].id, "exclusion-area");
    assert_eq!(plate.zones[0].outline.len(), 4);
    let written = serde_json::to_value(&r.report).unwrap();
    assert_eq!(
        written["collisionPlate"]["objects"][1]["id"], "low",
        "{}",
        written["collisionPlate"]
    );

    // In the order that clears it, the report has no plate and its JSON no key for one.
    let r = run(
        &[
            ("low", block(20.0, 20.0, 6.0), 140.0, 100.0),
            ("tall", block(20.0, 20.0, 20.0), 60.0, 100.0),
        ],
        cfg,
        json!({}),
    );
    assert!(r.report.collisions.is_empty() && r.report.collision_plate.is_none());
    assert!(
        serde_json::to_value(&r.report)
            .unwrap()
            .get("collisionPlate")
            .is_none()
    );
}

/// A one-shot run lets go of the last object's mesh in the collision model once no walk reads it; a session a host
/// keeps for later runs never does. The kept session's runs and a one-shot run report the same hits, G-code and
/// preview.
#[test]
fn a_kept_session_keeps_the_last_mesh_and_one_shot_runs_report_the_same_hits() {
    let rod = json!({"extruder_clearance_height_to_rod": 10, "extruder_clearance_dist_to_rod": 40});
    let low = block(20.0, 20.0, 6.0);
    let objects = [
        ("tall", block(20.0, 20.0, 20.0), 60.0, 100.0),
        ("low", low.clone(), 140.0, 100.0),
    ];
    let (mut req, load) = request(&objects, rod, json!({}));
    req.config = common::with_base(&req.config);
    let before = Arc::strong_count(&low);
    let prepared = api::prepare(&req, &load).unwrap();
    let held = Arc::strong_count(&low);
    assert!(held > before, "the collision model holds the mesh");
    let first = api::run_prepared(&req, &prepared, &sx_core::NoProgress).unwrap();
    assert_eq!(Arc::strong_count(&low), held, "a kept session keeps the mesh");
    let again = api::run_prepared(&req, &prepared, &sx_core::NoProgress).unwrap();
    assert_eq!(Arc::strong_count(&low), held, "a kept session keeps the mesh");
    let once = api::run_request(&req, &load).unwrap();
    assert!(!first.report.collisions.is_empty());
    let (first, again, once) = (output(&first), output(&again), output(&once));
    assert!(first.0 == again.0 && first.0 == once.0, "other G-code");
    assert!(first.1 == again.1 && first.1 == once.1, "other preview");
    assert_eq!(first.2, again.2);
    assert_eq!(first.2, once.2);
}
