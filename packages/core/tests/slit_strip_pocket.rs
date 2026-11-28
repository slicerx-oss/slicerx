// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! The strip of sparse infill a one-wall top leaves on each layer under a sloped top, between the band of solid under
//! the slope and the line under the slit of the layer above, follows `minimum_sparse_infill_area` as any other sparse
//! pocket does: solid under the minimum, sparse from it up. The shape is a wedge 40 mm along X and 20 mm along Y whose
//! top rises from z 2 to z 12, on the stock P1S request with classic walls
//! (fixtures/surface-walls/p1s-x-mark.json: two loops, 5 top layers, 15% sparse infill, `only_one_wall_top`). On it
//! the strip is about 0.42 mm wide and 9.4 mm2 on every layer up the slope.
//!
//! The beads of a layer are read along the wedge's middle (Y 128): where the layer's solid beads, past its walls,
//! leave a hole more than 0.15 mm wide before its sparse infill starts. Arcs are read along the arc.
#![allow(
    clippy::disallowed_methods,
    clippy::cast_possible_truncation,
    clippy::float_cmp,
    reason = "a G-code reader for the test: plate coordinates in mm"
)]

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use sx_core::api::{self, Mesh, MeshPart, SliceRequest};

const REQUEST: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/surface-walls/p1s-x-mark.json"
);

/// The wedge: 40 mm along X, 20 mm along Y, its top rising from z 2 at the left end to z 12 at the right end.
fn wedge() -> Arc<Mesh> {
    let (hx, hy) = (20.0f32, 10.0f32);
    let profile = [(-hx, 0.0), (hx, 0.0), (hx, 12.0), (-hx, 2.0)];
    let k = profile.len() as u32;
    let mut positions = Vec::new();
    for y in [-hy, hy] {
        for (x, z) in profile {
            positions.push([x, y, z]);
        }
    }
    let mut triangles = Vec::new();
    for i in 1..k - 1 {
        triangles.push([0, i, i + 1]);
        triangles.push([k, k + i + 1, k + i]);
    }
    for i in 0..k {
        let n = (i + 1) % k;
        triangles.push([i, k + n, n]);
        triangles.push([i, k + i, k + n]);
    }
    Arc::new(Mesh {
        name: "wedge".into(),
        parts: vec![MeshPart {
            name: "wedge".into(),
            slot: 1,
            color: None,
            positions,
            triangles,
            paint: Vec::new(),
            support_paint: Vec::new(),
            seam_paint: Vec::new(),
            fuzzy_paint: Vec::new(),
            paint_texts: Vec::new(),
        }],
        ..Mesh::default()
    })
}

/// The wedge's G-code on the stock P1S request with classic walls and `edits`.
fn slice(edits: &[(&str, Value)]) -> String {
    let mut req: Value = serde_json::from_slice(&std::fs::read(REQUEST).unwrap()).unwrap();
    req["config"]["wall_generator"] = json!("classic");
    for (k, v) in edits {
        req["config"][*k] = v.clone();
    }
    let req: SliceRequest = serde_json::from_value(req).unwrap();
    let mesh = wedge();
    let run = api::run_request(&req, &move |_: &str| Ok(mesh.clone())).unwrap();
    String::from_utf8(run.gcode).unwrap()
}

fn word(code: &str, key: char) -> Option<f64> {
    code.split_whitespace()
        .find_map(|w| w.strip_prefix(key).and_then(|v| v.parse().ok()))
}

/// Per layer (z in hundredths of a mm), the X spans the beads cover where they cross Y `y0`, with their features.
fn crossings(gcode: &str, y0: f64) -> BTreeMap<i32, Vec<(f64, f64, String)>> {
    let (mut feature, mut z, mut at, mut width) = (String::new(), 0i32, (0.0f64, 0.0f64), 0.42f64);
    let mut out: BTreeMap<i32, Vec<(f64, f64, String)>> = BTreeMap::new();
    for line in gcode.lines() {
        let text = line.trim();
        if let Some(f) = text.strip_prefix("; FEATURE:") {
            f.trim().clone_into(&mut feature);
            continue;
        }
        if let Some(h) = text.strip_prefix("; Z_HEIGHT:") {
            z = (h.trim().parse::<f64>().unwrap() * 100.0).round() as i32;
            continue;
        }
        if let Some(w) = text.strip_prefix("; LINE_WIDTH:") {
            width = w.trim().parse().unwrap();
            continue;
        }
        let code = text.split(';').next().unwrap_or("").trim();
        let Some(kind) = ["G0 ", "G1 ", "G2 ", "G3 "]
            .iter()
            .position(|prefix| code.starts_with(prefix))
        else {
            continue;
        };
        let to = (word(code, 'X').unwrap_or(at.0), word(code, 'Y').unwrap_or(at.1));
        let mut points = vec![at, to];
        if kind >= 2 {
            // an arc about the center at I, J from the start, clockwise for G2, read as short chords
            let center = (
                at.0 + word(code, 'I').unwrap_or(0.0),
                at.1 + word(code, 'J').unwrap_or(0.0),
            );
            let radius = (at.0 - center.0).hypot(at.1 - center.1);
            let (a0, a1) = (
                (at.1 - center.1).atan2(at.0 - center.0),
                (to.1 - center.1).atan2(to.0 - center.0),
            );
            let mut sweep = if kind == 2 { a0 - a1 } else { a1 - a0 };
            while sweep <= 1e-9 {
                sweep += std::f64::consts::TAU;
            }
            let chords = ((radius * sweep / 0.1).ceil() as i32).max(2);
            let turn = if kind == 2 { -1.0 } else { 1.0 };
            points = (0..=chords)
                .map(|k| {
                    let angle = turn * sweep * f64::from(k) / f64::from(chords) + a0;
                    (center.0 + radius * angle.cos(), center.1 + radius * angle.sin())
                })
                .collect();
        }
        if word(code, 'E').is_some_and(|e| e > 0.0) {
            for p in points.windows(2) {
                let ((x1, y1), (x2, y2)) = (p[0], p[1]);
                let (dy, len) = (y2 - y1, (x2 - x1).hypot(y2 - y1));
                if len == 0.0 {
                    continue;
                }
                let span = if (y1 - y0) * (y2 - y0) <= 0.0 && dy.abs() / len >= 0.2 {
                    let cross = (y0 - y1) / dy * (x2 - x1) + x1;
                    let half = width / 2.0 / (dy.abs() / len);
                    Some((cross - half, cross + half))
                } else if (y1 - y0).abs() < width / 2.0 && (y2 - y0).abs() < width / 2.0 {
                    Some((x1.min(x2) - width / 2.0, x1.max(x2) + width / 2.0))
                } else {
                    None
                };
                if let Some((a, b)) = span {
                    out.entry(z).or_default().push((a, b, feature.clone()));
                }
            }
        }
        at = to;
    }
    out
}

/// Per layer up the slope (z 2.2 to 9.6), the holes over 0.15 mm wide between the solid beads before the sparse
/// infill along the wedge's middle, as (z, from, to).
fn holes(gcode: &str) -> Vec<(f64, f64, f64)> {
    let mut found = Vec::new();
    for (z, mut spans) in crossings(gcode, 128.0) {
        if !(220..=960).contains(&z) {
            continue;
        }
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let sparse = spans
            .iter()
            .filter(|s| s.2 == "Sparse infill")
            .map(|s| s.0)
            .fold(f64::INFINITY, f64::min);
        let mut reach: Option<f64> = None;
        for (a, b, _) in spans.iter().filter(|s| s.0 < sparse && s.2 != "Sparse infill") {
            if let Some(r) = reach
                && *a > r + 0.15
            {
                found.push((f64::from(z) / 100.0, r, *a));
            }
            reach = Some(reach.map_or(*b, |r| r.max(*b)));
        }
    }
    found
}

#[test]
fn the_strip_under_the_slit_is_solid_under_the_minimum_area() {
    // the default 15 mm2, and a high value: no hole across the band on any layer up the slope.
    for area in [json!(15), json!(100)] {
        let found = holes(&slice(&[("minimum_sparse_infill_area", area.clone())]));
        assert!(found.is_empty(), "minimum area {area}: holes {found:?}");
    }
}

#[test]
fn the_strip_under_the_slit_stays_sparse_from_the_minimum_area_up() {
    // at 0 and at 5 mm2, under the strip's own area, the strip stays sparse: a hole about 0.42 mm wide across the band
    // on layers up the slope.
    for area in [json!(0), json!(5)] {
        let found = holes(&slice(&[("minimum_sparse_infill_area", area.clone())]));
        let wide = found.iter().filter(|h| h.2 - h.1 > 0.3).count();
        assert!(
            wide >= 15,
            "minimum area {area}: {wide} layers with the strip open, {found:?}"
        );
    }
}
