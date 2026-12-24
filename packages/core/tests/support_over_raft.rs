// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! Normal support prints the same interface and ironing over a raft as on the bed.
#![allow(
    clippy::disallowed_methods,
    reason = "a G-code reader for the test: positions and lengths in mm"
)]

mod common;

use serde_json::{Value, json};
use std::sync::Arc;

use sx_core::api::{Mesh, MeshPart, SliceRequest};

fn cuboid(lo: [f32; 3], hi: [f32; 3]) -> MeshPart {
    common::organic_models::cuboid("part", lo, hi)
}

/// The extruding moves of `feature`, from and to, mm, for each layer that has some, from the bed up.
fn moves(mesh: &Arc<Mesh>, feature: &str, config: &Value) -> Vec<Vec<[f64; 4]>> {
    let req: SliceRequest = serde_json::from_value(json!({
        "plate": {"objects": [{"mesh": "m", "transform": [1,0,0,0, 0,1,0,0, 0,0,1,0, 100,100,0,1]}]},
        "config": config,
    }))
    .unwrap();
    let r = common::run_request(&req, &|_: &str| Ok(mesh.clone())).unwrap();
    let g = String::from_utf8(r.gcode).unwrap();
    let mut out = Vec::new();
    let (mut x, mut y, mut on) = (0.0, 0.0, false);
    for layer in g.split(sx_core::extras::layer_mark(&g)) {
        let mut found = Vec::new();
        for l in layer.lines() {
            if let Some(t) = l.strip_prefix(";TYPE:") {
                on = t == feature;
            }
            if !l.starts_with("G1 ") && !l.starts_with("G0 ") {
                continue;
            }
            let at = |k: char| {
                l.split_whitespace()
                    .find_map(|w| w.strip_prefix(k))
                    .and_then(|v| v.parse::<f64>().ok())
            };
            let (nx, ny) = (at('X').unwrap_or(x), at('Y').unwrap_or(y));
            if on && at('E').is_some_and(|e| e > 0.0) && (nx, ny) != (x, y) {
                found.push([x, y, nx, ny]);
            }
            (x, y) = (nx, ny);
        }
        if !found.is_empty() {
            out.push(found);
        }
    }
    out
}

fn config(raft: u32, extra: &Value) -> Value {
    let mut c = json!({"enable_support": true, "support_type": "normal(auto)", "raft_layers": raft,
        "independent_support_layer_height": false});
    for (k, v) in extra.as_object().unwrap() {
        c[k] = v.clone();
    }
    c
}

#[test]
fn snug_interface_lines_turn_on_every_layer_over_a_raft() {
    // A slab on two pillars 24 mm apart.
    let table = Arc::new(Mesh {
        name: "table".into(),
        parts: vec![
            cuboid([0.0, 0.0, 0.0], [8.0, 20.0, 10.0]),
            cuboid([32.0, 0.0, 0.0], [40.0, 20.0, 10.0]),
            cuboid([0.0, 0.0, 10.0], [40.0, 20.0, 12.0]),
        ],
        ..Mesh::default()
    });
    for raft in [0, 1, 3] {
        let style = json!({"support_style": "snug", "support_interface_top_layers": 3});
        let layers = moves(&table, "Support interface", &config(raft, &style));
        // The way the long lines of the top layers run: true for +45 degrees, false for -45.
        let ways: Vec<bool> = layers[layers.len() - 3..]
            .iter()
            .map(|l| {
                let sum: f64 = l
                    .iter()
                    .map(|m| (m[2] - m[0]) * (m[3] - m[1]))
                    .filter(|a| a.abs() > 4.0)
                    .sum();
                sum > 0.0
            })
            .collect();
        assert!(
            ways[0] != ways[1] && ways[1] != ways[2],
            "{raft} raft layers: {ways:?}"
        );
    }
}

#[test]
fn support_ironing_over_a_raft_leaves_out_what_more_support_covers() {
    // Two ledges off one post, the outer one a layer higher: its support stands on part of the inner one's contact.
    let ledges = Arc::new(Mesh {
        name: "ledges".into(),
        parts: vec![
            cuboid([0.0, 0.0, 0.0], [8.0, 20.0, 14.0]),
            cuboid([0.0, 0.0, 10.0], [20.0, 20.0, 14.0]),
            cuboid([0.0, 0.0, 10.2], [32.0, 20.0, 14.0]),
        ],
        ..Mesh::default()
    });
    let ironed = |raft: u32, own: bool| -> f64 {
        let iron = json!({"support_ironing": true, "support_ironing_spacing": 0.15,
            "independent_support_layer_height": own});
        moves(&ledges, "Ironing", &config(raft, &iron))
            .iter()
            .flatten()
            .map(|m| (m[2] - m[0]).hypot(m[3] - m[1]))
            .sum()
    };
    // On the object's layers, then on layers of its own height.
    for own in [false, true] {
        let on_bed = ironed(0, own);
        assert!(on_bed > 1000.0, "{on_bed}");
        for raft in [1, 3] {
            let over = ironed(raft, own);
            assert!(
                (over / on_bed - 1.0).abs() < 0.01,
                "own layers {own}, {raft} raft layers: {over} mm of ironing against {on_bed} on the bed"
            );
        }
    }
}
