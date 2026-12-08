// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Fillets on curved edges of exact solids: an arc where a curved top meets a flat side, the saddle where two cylinders
// meet (inside and outside), the rim where a cut plane meets a loft's side, and a loft standing in a block. Each round
// is held to a true rolling ball: every point sampled on it is the radius from the line the ball's center runs along,
// that center the radius from both faces. Empty without the brep feature, so a workspace test run that names every
// test target passes over it.
#![cfg(feature = "brep")]
#![allow(
    clippy::many_single_char_names,
    reason = "points, centers and radii are named as in the geometry"
)]

use serde_json::{Value, json};
use sx_brep::{Face, Surface, Tessellation};
use sx_geom::exact as table;
use sx_geom::fm::Fm;

/// How far a round may stray from the true rolling ball, mm.
const BALL_MM: f64 = 0.01;

fn run(op: &str, req: &Value) -> Value {
    let reply = sx_geom::json::call(op, &req.to_string()).unwrap_or_else(|e| panic!("{op}: {e}"));
    serde_json::from_str(&reply).expect("a JSON reply")
}

fn refused(op: &str, req: &Value) -> String {
    sx_geom::json::call(op, &req.to_string())
        .expect_err("a refusal")
        .to_string()
}

fn body(v: &Value) -> u32 {
    u32::try_from(v["body"].as_u64().unwrap_or_else(|| panic!("no body in {v}"))).unwrap()
}

fn free(b: u32) {
    run("brep.free", &json!({ "body": b }));
}

type P = [f64; 3];

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: P, s: f64) -> P {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: P, b: P) -> P {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn len(a: P) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: P) -> P {
    scale(a, 1.0 / len(a))
}

/// The edge of body `b` nearest `near`, as a fillet request names it: its ends (the same point for a closed one).
fn edge_near(b: u32, near: P) -> Value {
    table::with(b, |held| {
        let edges = held.body.edges().unwrap();
        let e = edges
            .iter()
            .filter(|e| e.faces().len() == 2)
            .min_by(|x, y| {
                x.distance_to(near)
                    .unwrap()
                    .total_cmp(&y.distance_to(near).unwrap())
            })
            .unwrap();
        let (a, z) = e.ends().expect("ends");
        println!(
            "EDGE near {near:?}: {:?} closed {} ends {a:?} {z:?}",
            e.curve(),
            e.is_closed()
        );
        json!({ "a": a, "b": z })
    })
    .unwrap()
}

/// A point sampled on a round, with the round's outward normal there.
struct Sample {
    at: P,
    out: P,
}

/// Points on the faces body `after` has and body `before` had not (the rounds), from a fine tessellation: every
/// corner, and the middle of every triangle in the surface's own parameters.
fn rounds(before: u32, after: u32) -> Vec<Sample> {
    let old: Vec<Surface> = table::with(before, |h| {
        h.body.faces().unwrap().iter().map(Face::surface).collect()
    })
    .unwrap();
    let old_key: Vec<u64> = table::with(before, |h| h.keys.clone()).unwrap();
    table::with(after, |held| {
        let faces = held.body.faces().unwrap();
        let how = Tessellation {
            chord_mm: 0.002,
            ..Tessellation::default()
        };
        let mesh = held.body.tessellate(&how).unwrap();
        // a round is a face whose key is new, or without keys a blend
        let new: Vec<bool> = (0..faces.len())
            .map(|i| match held.keys.get(i) {
                Some(&k) if !old_key.is_empty() => k != 0 && !old_key.contains(&k),
                _ => matches!(mesh.surfaces[i], Surface::Blend),
            })
            .collect();
        println!(
            "FACES before {} {:?}\nFACES after {:?} new {:?}",
            old.len(),
            old,
            mesh.surfaces,
            new
        );
        let mut out = Vec::new();
        for (t, tri) in mesh.triangles.iter().enumerate() {
            let f = mesh.faces[t] as usize;
            if !new[f] {
                continue;
            }
            let corners = tri.map(|v| mesh.positions[v as usize]);
            let flat = unit(cross(sub(corners[1], corners[0]), sub(corners[2], corners[0])));
            let normals = mesh.normals[t].unwrap_or([flat; 3]);
            for k in 0..3 {
                out.push(Sample {
                    at: corners[k],
                    out: unit(normals[k]),
                });
            }
            if let Some(uv) = mesh.uvs[t] {
                let mid = [
                    (uv[0][0] + uv[1][0] + uv[2][0]) / 3.0,
                    (uv[0][1] + uv[1][1] + uv[2][1]) / 3.0,
                ];
                if let Ok(p) = faces[f].point_at(mid) {
                    let n = unit(add(add(normals[0], normals[1]), normals[2]));
                    out.push(Sample { at: p, out: n });
                }
            }
        }
        out
    })
    .unwrap()
}

/// How far samples are from a true rolling ball of `r` between the two faces of `before` either side of its edge
/// nearest `near`: the center that ball would have for each sample is found from the faces alone (the radius from
/// both, level with the sample along the line the centers run on), and the sample should be the radius from it. The
/// ball rolls in the material for a round that cuts (`cuts`), outside it for one that adds. At most `most` samples,
/// spread over all of them. Returns the farthest and how many were measured.
fn ball_error(before: u32, near: P, samples: &[Sample], r: f64, cuts: bool, most: usize) -> (f64, usize) {
    table::with(before, |held| {
        let edges = held.body.edges().unwrap();
        // a seam has one face; the edge rounded lies between two
        let e = edges
            .iter()
            .filter(|e| e.faces().len() == 2)
            .min_by(|x, y| {
                x.distance_to(near)
                    .unwrap()
                    .total_cmp(&y.distance_to(near).unwrap())
            })
            .unwrap();
        let faces = e.faces();
        let d = |k: usize, p: P| faces[k].distance_to(p).unwrap();
        let h = 1e-4;
        let grad = |k: usize, c: P| -> P {
            let mut g = [0.0; 3];
            for i in 0..3 {
                let (mut a, mut b) = (c, c);
                a[i] += h;
                b[i] -= h;
                g[i] = (d(k, a) - d(k, b)) / (2.0 * h);
            }
            g
        };
        let step = samples.len().div_ceil(most).max(1);
        let mut worst: f64 = 0.0;
        let mut solved = 0;
        for s in samples.iter().step_by(step) {
            let mut c = add(s.at, scale(s.out, if cuts { -r } else { r }));
            for _ in 0..30 {
                let (g0, g1) = (grad(0, c), grad(1, c));
                let t = unit(cross(g0, g1));
                let rhs = [r - d(0, c), r - d(1, c), -dot(sub(c, s.at), t)];
                // the rows are g0, g1 and t: dx = (rhs0 (g1 x t) + rhs1 (t x g0) + rhs2 (g0 x g1)) / det
                let det = dot(g0, cross(g1, t));
                if det.abs() < 1e-12 {
                    break;
                }
                let dx = scale(
                    add(
                        add(scale(cross(g1, t), rhs[0]), scale(cross(t, g0), rhs[1])),
                        scale(cross(g0, g1), rhs[2]),
                    ),
                    1.0 / det,
                );
                c = add(c, dx);
                if len(dx) < 1e-8 {
                    break;
                }
            }
            // at a round's end the center lies on the end face's plane, where a face's distance bends, and the steps
            // stop shrinking short of 1e-8: the center still holds when it is the radius from both faces
            let level = dot(sub(c, s.at), unit(cross(grad(0, c), grad(1, c))));
            let ok = (d(0, c) - r).abs() < 1e-6 && (d(1, c) - r).abs() < 1e-6 && level.abs() < 1e-6;
            assert!(
                ok,
                "no ball center for {:?}: {c:?}, {} {}",
                s.at,
                d(0, c) - r,
                d(1, c) - r
            );
            solved += 1;
            worst = worst.max((len(sub(s.at, c)) - r).abs());
        }
        (worst, solved)
    })
    .unwrap()
}

fn volume(b: u32) -> f64 {
    run("brep.info", &json!({ "body": b }))["volumeMm3"]
        .as_f64()
        .unwrap()
}

fn info(b: u32) -> Value {
    run("brep.info", &json!({ "body": b }))
}

/// A 20 by 10 block whose top is part of a cylinder of radius 20 along x: the edge where the top meets the end at
/// x 20 is an arc.
fn curved_top() -> u32 {
    let block = body(&run(
        "brep.box",
        &json!({ "min": [0, 0, 0], "max": [20, 10, 12], "keySalt": 1 }),
    ));
    let drum = body(&run(
        "brep.cylinder",
        &json!({ "origin": [-1, 5, -10], "axis": [1, 0, 0], "diameterMm": 40, "heightMm": 22, "keySalt": 2 }),
    ));
    let top = body(&run(
        "brep.boolean",
        &json!({ "op": "intersection", "a": block, "b": drum, "keySalt": 3 }),
    ));
    free(block);
    free(drum);
    top
}

#[test]
fn an_arc_between_a_curved_top_and_a_flat_end_rounds_true() {
    if !sx_brep::KERNEL {
        return;
    }
    let top = curved_top();
    println!("INFO top {}", info(top));
    let near = [20.0, 5.0, 10.0];
    let edge = edge_near(top, near);
    let r = 2.0;
    let round = body(&run(
        "brep.fillet",
        &json!({ "body": top, "edges": [edge], "radiusMm": r, "keySalt": 4 }),
    ));
    println!("INFO round {}", info(round));
    let samples = rounds(top, round);
    assert!(samples.len() > 100, "{}", samples.len());
    // the ball's center runs on a circle of radius 18 about the drum's axis, 2 mm in from the end
    let exact = samples
        .iter()
        .map(|s| {
            let q = sub(s.at, [18.0, 5.0, -10.0]);
            let rho = (q[1] * q[1] + q[2] * q[2]).sqrt();
            ((q[0] * q[0] + (rho - 18.0) * (rho - 18.0)).sqrt() - r).abs()
        })
        .fold(0.0, f64::max);
    // the round ends on the sides at y 0 and 10, where the end's center lies on the side of the flat end face and its
    // distance bends: the closed form above holds those points, the faces' own measure the ones between
    let inside: Vec<Sample> = samples
        .into_iter()
        .filter(|s| s.at[1] > 0.5 && s.at[1] < 9.5)
        .collect();
    let (found, n) = ball_error(top, near, &inside, r, true, 600);
    println!(
        "BALL arc on a curved top: closed form {exact:.2e} mm, from the faces {found:.2e} mm over {n} points"
    );
    assert!(exact <= BALL_MM, "{exact}");
    assert!(found <= BALL_MM, "{found}");
    free(top);
    free(round);
}

/// A post of radius 10 up z and an arm of radius 5 along x from its axis at z 20, joined (`join`) or the arm cut
/// through the post as a hole.
fn crossing(join: bool) -> u32 {
    let post = body(&run(
        "brep.cylinder",
        &json!({ "origin": [0, 0, 0], "axis": [0, 0, 1], "diameterMm": 20, "heightMm": 40, "keySalt": 1 }),
    ));
    let (from, length) = if join { (0.0, 25.0) } else { (-15.0, 30.0) };
    let arm = body(&run(
        "brep.cylinder",
        &json!({ "origin": [from, 0, 20], "axis": [1, 0, 0], "diameterMm": 10, "heightMm": length, "keySalt": 2 }),
    ));
    let op = if join { "union" } else { "difference" };
    let out = body(&run(
        "brep.boolean",
        &json!({ "op": op, "a": post, "b": arm, "keySalt": 3 }),
    ));
    free(post);
    free(arm);
    out
}

/// The farthest the samples are from the line a ball of `r` runs along between the post and the arm, less `r`: the
/// center is `post` from the post's axis and `arm` from the arm's, at x > 0.
fn off_the_saddle(samples: &[Sample], r: f64, post: f64, arm: f64) -> f64 {
    let at = |th: f64| -> P {
        let (y, z) = (arm * th.m_cos(), 20.0 + arm * th.m_sin());
        [(post * post - y * y).sqrt(), y, z]
    };
    samples
        .iter()
        .map(|s| {
            let n = 4000;
            let mut best = (f64::MAX, 0.0);
            for i in 0..n {
                let th = std::f64::consts::TAU * f64::from(i) / f64::from(n);
                let d = len(sub(s.at, at(th)));
                if d < best.0 {
                    best = (d, th);
                }
            }
            // golden section about the best sample
            let (mut lo, mut hi) = (best.1 - 0.01, best.1 + 0.01);
            for _ in 0..80 {
                let (m1, m2) = (lo + (hi - lo) * 0.382, lo + (hi - lo) * 0.618);
                if len(sub(s.at, at(m1))) < len(sub(s.at, at(m2))) {
                    hi = m2;
                } else {
                    lo = m1;
                }
            }
            (len(sub(s.at, at(f64::midpoint(lo, hi)))) - r).abs()
        })
        .fold(0.0, f64::max)
}

#[test]
fn the_saddle_where_an_arm_joins_a_post_rounds_true() {
    if !sx_brep::KERNEL {
        return;
    }
    let t = crossing(true);
    println!("INFO joined {}", info(t));
    let near = [(100.0f64 - 12.5).sqrt(), 12.5f64.sqrt(), 20.0 + 12.5f64.sqrt()];
    let edge = edge_near(t, near);
    let r = 1.5;
    let round = body(&run(
        "brep.fillet",
        &json!({ "body": t, "edges": [edge], "radiusMm": r, "keySalt": 4 }),
    ));
    println!("INFO round {}", info(round));
    assert!(volume(round) > volume(t));
    let samples = rounds(t, round);
    assert!(samples.len() > 100, "{}", samples.len());
    let exact = off_the_saddle(&samples, r, 10.0 + r, 5.0 + r);
    let (found, n) = ball_error(t, near, &samples, r, false, 600);
    println!("BALL saddle joined: closed form {exact:.2e} mm, from the faces {found:.2e} mm over {n} points");
    assert!(exact <= BALL_MM, "{exact}");
    assert!(found <= BALL_MM, "{found}");
    free(t);
    free(round);
}

#[test]
fn the_rim_of_a_hole_across_a_post_rounds_true() {
    if !sx_brep::KERNEL {
        return;
    }
    let t = crossing(false);
    println!("INFO bored {}", info(t));
    let near = [(100.0f64 - 12.5).sqrt(), 12.5f64.sqrt(), 20.0 + 12.5f64.sqrt()];
    let edge = edge_near(t, near);
    let r = 1.0;
    let round = body(&run(
        "brep.fillet",
        &json!({ "body": t, "edges": [edge], "radiusMm": r, "keySalt": 4 }),
    ));
    println!("INFO round {}", info(round));
    assert!(volume(round) < volume(t));
    let samples = rounds(t, round);
    assert!(samples.len() > 100, "{}", samples.len());
    let exact = off_the_saddle(&samples, r, 10.0 - r, 5.0 + r);
    let (found, n) = ball_error(t, near, &samples, r, true, 600);
    println!("BALL hole rim: closed form {exact:.2e} mm, from the faces {found:.2e} mm over {n} points");
    assert!(exact <= BALL_MM, "{exact}");
    assert!(found <= BALL_MM, "{found}");
    free(t);
    free(round);
}

fn level(z: f64, w: f64, h: f64) -> Value {
    json!({
        "frame": { "origin": [0, 0, z], "normal": [0, 0, 1], "u": [1, 0, 0], "v": [0, 1, 0] },
        "loops": [{ "type": "ellipse", "center": [0, 0], "widthMm": w, "heightMm": h, "angleDeg": 0 }],
    })
}

/// A smooth loft through three ellipses, from z `from` to 30.
fn ellipses(from: f64) -> u32 {
    let req = json!({
        "profiles": [level(from, 30.0, 20.0), level(15.0, 24.0, 16.0), level(30.0, 28.0, 18.0)],
        "smooth": true,
        "exact": true,
        "keySalt": 1,
    });
    body(&run("sketch.loft", &req))
}

#[test]
fn the_rim_a_slanted_cut_leaves_on_a_loft_rounds_true() {
    if !sx_brep::KERNEL {
        return;
    }
    let loft = ellipses(0.0);
    println!("INFO loft {}", info(loft));
    let n = unit([0.0, 0.4, 1.0]);
    let cut = run(
        "brep.cut",
        &json!({ "body": loft, "plane": { "point": [0, 0, 22], "normal": n }, "keySalt": 2 }),
    );
    println!("CUT {cut}");
    let below = u32::try_from(cut["below"].as_u64().unwrap()).unwrap();
    if let Some(a) = cut["above"].as_u64() {
        free(u32::try_from(a).unwrap());
    }
    // a point on the cut's rim: on the plane, at the loft's side toward +x
    let near = [13.0, 0.0, 22.0];
    let edge = edge_near(below, near);
    let r = 2.0;
    let reply = sx_geom::json::call(
        "brep.fillet",
        &json!({ "body": below, "edges": [edge], "radiusMm": r, "keySalt": 3 }).to_string(),
    );
    println!("FILLET loft rim: {reply:?}");
    let round = body(&serde_json::from_str(&reply.unwrap()).unwrap());
    println!("INFO round {}", info(round));
    let samples = rounds(below, round);
    assert!(samples.len() > 100, "{}", samples.len());
    let (found, k) = ball_error(below, near, &samples, r, true, 600);
    println!("BALL loft rim: from the faces {found:.2e} mm over {k} points");
    assert!(found <= BALL_MM, "{found}");
    free(loft);
    free(below);
    free(round);
}

#[test]
fn a_loft_standing_in_a_block_rounds_true_where_they_meet() {
    if !sx_brep::KERNEL {
        return;
    }
    let loft = ellipses(-2.0);
    let block = body(&run(
        "brep.box",
        &json!({ "min": [-25, -25, -5], "max": [25, 25, 0], "keySalt": 2 }),
    ));
    let joined = body(&run(
        "brep.boolean",
        &json!({ "op": "union", "a": block, "b": loft, "keySalt": 3 }),
    ));
    println!("INFO joined {}", info(joined));
    let near = [15.0, 0.0, 0.0];
    let edge = edge_near(joined, near);
    let r = 1.5;
    let reply = sx_geom::json::call(
        "brep.fillet",
        &json!({ "body": joined, "edges": [edge], "radiusMm": r, "keySalt": 4 }).to_string(),
    );
    println!("FILLET loft foot: {reply:?}");
    let round = body(&serde_json::from_str(&reply.unwrap()).unwrap());
    println!("INFO round {}", info(round));
    assert!(volume(round) > volume(joined));
    let samples = rounds(joined, round);
    assert!(samples.len() > 100, "{}", samples.len());
    let (found, k) = ball_error(joined, near, &samples, r, false, 600);
    println!("BALL loft foot: from the faces {found:.2e} mm over {k} points");
    assert!(found <= BALL_MM, "{found}");
    for b in [loft, block, joined, round] {
        free(b);
    }
}

#[test]
fn a_too_big_round_on_a_curved_edge_is_refused_in_words() {
    if !sx_brep::KERNEL {
        return;
    }
    let top = curved_top();
    let edge = edge_near(top, [20.0, 5.0, 10.0]);
    let why = refused(
        "brep.fillet",
        &json!({ "body": top, "edges": [edge], "radiusMm": 30 }),
    );
    assert_eq!(
        why,
        "brep: radiusMm: 30 mm does not fit along these edges; try a smaller radius"
    );
    free(top);
}

/// Body `b` as the app shows it: its triangles, each with its face, and the face table with the faces' keys.
fn shown(b: u32) -> Value {
    let t = run("brep.tessellate", &json!({ "body": b }));
    let faces = t["faces"].as_array().unwrap();
    json!({
        "positions": t["positions"],
        "indices": t["indices"],
        "faces": {
            "ids": t["faceIds"],
            "table": faces.iter().map(|f| f["surface"].clone()).collect::<Vec<_>>(),
            "keys": faces.iter().map(|f| f["key"].clone()).collect::<Vec<_>>(),
        },
    })
}

/// A triangle of `mesh` on a face of `kind` with a corner within `mm` of `near`, and that corner.
fn triangle_near(mesh: &Value, kind: &str, near: P, mm: f64) -> (usize, P) {
    let pos: Vec<f64> = mesh["positions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    let idx: Vec<usize> = mesh["indices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| usize::try_from(v.as_u64().unwrap()).unwrap())
        .collect();
    let ids = mesh["faces"]["ids"].as_array().unwrap();
    let table = mesh["faces"]["table"].as_array().unwrap();
    for t in 0..idx.len() / 3 {
        let face = usize::try_from(ids[t].as_u64().unwrap()).unwrap();
        if table[face]["kind"] != kind {
            continue;
        }
        for k in 0..3 {
            let v = idx[3 * t + k];
            let p = [pos[3 * v], pos[3 * v + 1], pos[3 * v + 2]];
            if len(sub(p, near)) <= mm {
                return (t, p);
            }
        }
    }
    panic!("no {kind} triangle near {near:?}");
}

#[test]
fn a_loft_rim_is_picked_on_either_face_and_rounded_only_on_the_exact_solid() {
    if !sx_brep::KERNEL {
        return;
    }
    let loft = ellipses(0.0);
    let n = unit([0.0, 0.4, 1.0]);
    let cut = run(
        "brep.cut",
        &json!({ "body": loft, "plane": { "point": [0, 0, 22], "normal": n }, "keySalt": 2 }),
    );
    let below = u32::try_from(cut["below"].as_u64().unwrap()).unwrap();
    free(u32::try_from(cut["above"].as_u64().unwrap()).unwrap());
    let mesh = shown(below);
    let rim = [12.6, 0.0, 22.0];
    let mut picks = Vec::new();
    for kind in ["other", "plane"] {
        let (triangle, corner) = triangle_near(&mesh, kind, rim, 1.0);
        // asked as a mesh, the pick answers as it always has: never a curved edge
        let plain = sx_geom::json::call(
            "edge.pick",
            &json!({ "mesh": mesh, "triangle": triangle, "at": corner }).to_string(),
        );
        if let Ok(plain) = plain {
            let plain: Value = serde_json::from_str(&plain).unwrap();
            assert!(
                plain["edge"].get("curved").is_none() && plain["supported"] == false,
                "{kind}: {plain}"
            );
        }
        let pick = run(
            "edge.pick",
            &json!({ "mesh": mesh, "triangle": triangle, "at": corner, "exact": true }),
        );
        println!(
            "PICK on the {kind} face: supported {} convex {} dihedral {} length {} keys {} path {}",
            pick["supported"],
            pick["convex"],
            pick["dihedralDeg"],
            pick["lengthMm"],
            pick["edge"]["keys"],
            pick["path"].as_array().map_or(0, Vec::len)
        );
        assert_eq!(pick["supported"], true, "{kind}: {}", pick["reason"]);
        assert_eq!(pick["edge"]["curved"], true);
        assert_eq!(pick["convex"], true);
        assert!(pick["edge"]["keys"].is_array());
        // a closed rim names itself by one of its points
        assert_eq!(pick["edge"]["a"], pick["edge"]["b"]);
        assert!(pick["path"].as_array().unwrap().len() > 16);
        assert_eq!(pick["maxRadiusMm"].as_f64(), Some(0.0));
        picks.push(pick);
    }
    // the same edge from either side, as a closed loop of about the ellipse's size
    let (a, b) = (&picks[0]["edge"]["keys"], &picks[1]["edge"]["keys"]);
    assert_eq!((a[0].clone(), a[1].clone()), (b[1].clone(), b[0].clone()));
    let length = picks[0]["lengthMm"].as_f64().unwrap();
    assert!((60.0..90.0).contains(&length), "{length}");
    let edge = picks[0]["edge"].clone();
    // the mesh does not round it, and a chamfer is refused in words
    let why = refused(
        "edge.fillet",
        &json!({ "mesh": mesh, "edges": [edge], "radiusMm": 2 }),
    );
    assert_eq!(why, "edges: edge 1 is curved; only an exact solid rounds it");
    let why = refused(
        "brep.chamfer",
        &json!({ "body": below, "edges": [edge], "distanceMm": 1 }),
    );
    assert_eq!(
        why,
        "brep: edges: edge 1 is curved; a chamfer takes straight edges only, so round it instead"
    );
    // the exact solid rounds it, as the history step sends it, true to a rolling ball
    let r = 2.0;
    let round = body(&run(
        "brep.fillet",
        &json!({ "body": below, "edges": [edge], "radiusMm": r, "keySalt": 3 }),
    ));
    assert!(volume(round) < volume(below));
    assert_eq!(info(round)["manifold"], true);
    let samples = rounds(below, round);
    let (found, k) = ball_error(below, rim, &samples, r, true, 300);
    println!("BALL picked loft rim: {found:.2e} mm over {k} points");
    assert!(found <= BALL_MM, "{found}");
    // a radius that does not fit is refused in words
    let why = refused(
        "brep.fillet",
        &json!({ "body": below, "edges": [edge], "radiusMm": 12 }),
    );
    assert_eq!(
        why,
        "brep: radiusMm: 12 mm does not fit along these edges; try a smaller radius"
    );
    for b in [loft, below, round] {
        free(b);
    }
}
