// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! the edge between two faces of the mesh's face table where one of them is curved or the edge bends: a loft's rim
//! where a plane cut it, the saddle where an arm meets a post. the exact solid rounds these with a rolling ball; the
//! mesh ops do not, so the reference says so (`curved`)

use super::{EdgeFace, EdgePick, EdgeRef, LoopEdge, dist_to_segment, key};
use crate::faces::Surface;
use crate::fm::Fm;
use crate::measure::SHARP_DEG;
use crate::mesh::TriMesh;
use crate::vec3::{self, V3};
use std::collections::HashMap;

type Key = [u64; 3];

/// one side of a mesh edge on the boundary between two faces
#[derive(Clone, Copy)]
struct Side {
    a: V3,
    b: V3,
    /// the triangle on the picked face's side and the one across
    mine: usize,
    other: usize,
}

const TOO_FLAT: &str = "The faces along this edge meet at less than 30 degrees, too flat to round.";
const BOTH_WAYS: &str = "The edge is convex in places and concave in others, so one round cannot follow it.";

fn centroid(mesh: &TriMesh, t: usize) -> V3 {
    let c = mesh.corners(mesh.triangles[t]);
    vec3::scale(vec3::add(vec3::add(c[0], c[1]), c[2]), 1.0 / 3.0)
}

fn normal(mesh: &TriMesh, t: usize) -> V3 {
    vec3::normalize(mesh.normal(mesh.triangles[t])).unwrap_or([0.0; 3])
}

/// across a mesh edge: the angle inside the material (below 180 convex), and whether it is convex
fn fold(mesh: &TriMesh, s: &Side) -> Option<(f64, bool, bool)> {
    let d = vec3::normalize(vec3::sub(s.b, s.a))?;
    let (n0, n1) = (normal(mesh, s.mine), normal(mesh, s.other));
    let inward = |n: V3, t: usize| -> Option<V3> {
        let v = vec3::normalize(vec3::cross(n, d))?;
        Some(if vec3::dot(v, vec3::sub(centroid(mesh, t), s.a)) < 0.0 {
            vec3::scale(v, -1.0)
        } else {
            v
        })
    };
    let (t0, t1) = (inward(n0, s.mine)?, inward(n1, s.other)?);
    let phi = vec3::dot(t0, t1).clamp(-1.0, 1.0).m_acos().to_degrees();
    let convex = vec3::dot(n0, t1) < 0.0;
    let sharp = vec3::dot(n0, n1) < SHARP_DEG.to_radians().m_cos();
    Some((if convex { phi } else { 360.0 - phi }, convex, sharp))
}

/// the run of mesh edges between the two faces through the side nearest `at`, in order along it, and whether it
/// closes on itself
fn run(sides: &[Side], first: usize) -> (Vec<Side>, bool) {
    let mut at: HashMap<Key, Vec<usize>> = HashMap::new();
    for (i, s) in sides.iter().enumerate() {
        at.entry(key(s.a)).or_default().push(i);
        at.entry(key(s.b)).or_default().push(i);
    }
    let mut used = vec![false; sides.len()];
    used[first] = true;
    // walk on from a point: the next side through it, turned to start there
    let walk = |from: V3, used: &mut [bool]| -> Vec<Side> {
        let mut out = Vec::new();
        let mut p = from;
        while let Some(&j) = at.get(&key(p)).and_then(|l| l.iter().find(|&&j| !used[j])) {
            used[j] = true;
            let s = sides[j];
            let s = if key(s.a) == key(p) {
                s
            } else {
                Side { a: s.b, b: s.a, ..s }
            };
            p = s.b;
            out.push(s);
        }
        out
    };
    let ahead = walk(sides[first].b, &mut used);
    let closed = ahead.last().is_some_and(|s| key(s.b) == key(sides[first].a));
    let behind = if closed {
        Vec::new()
    } else {
        walk(sides[first].a, &mut used)
    };
    let mut out: Vec<Side> = behind
        .into_iter()
        .rev()
        .map(|s| Side { a: s.b, b: s.a, ..s })
        .collect();
    out.push(sides[first]);
    out.extend(ahead);
    (out, closed)
}

/// the picked face's edge nearest `at` when the mesh's face table says it is curved or runs along a curved face
#[allow(clippy::too_many_lines, reason = "one pick, sides to folds")]
pub(super) fn pick(mesh: &TriMesh, triangle: u32, at: V3) -> Option<EdgePick> {
    let faces = mesh.faces.as_ref().filter(|f| f.fit(mesh))?;
    let id = |t: usize| faces.ids[t];
    let mine = id(triangle as usize);
    let mut by_edge: HashMap<(Key, Key), Vec<usize>> = HashMap::with_capacity(mesh.triangles.len() * 2);
    for t in 0..mesh.triangles.len() {
        let c = mesh.corners(mesh.triangles[t]);
        for j in 0..3 {
            let (ka, kb) = (key(c[j]), key(c[(j + 1) % 3]));
            by_edge
                .entry(if ka <= kb { (ka, kb) } else { (kb, ka) })
                .or_default()
                .push(t);
        }
    }
    // the picked face's sides on its boundary with one other face
    let mut sides: Vec<(u32, Side)> = Vec::new();
    for t in (0..mesh.triangles.len()).filter(|&t| id(t) == mine) {
        let c = mesh.corners(mesh.triangles[t]);
        for j in 0..3 {
            let (a, b) = (c[j], c[(j + 1) % 3]);
            let (ka, kb) = (key(a), key(b));
            let Some(tris) = by_edge.get(&if ka <= kb { (ka, kb) } else { (kb, ka) }) else {
                continue;
            };
            let [t1, t2] = tris[..] else { continue };
            let other = if t1 == t { t2 } else { t1 };
            if id(other) != mine {
                sides.push((id(other), Side { a, b, mine: t, other }));
            }
        }
    }
    let near = (0..sides.len()).min_by(|&i, &j| {
        dist_to_segment(at, sides[i].1.a, sides[i].1.b).total_cmp(&dist_to_segment(
            at,
            sides[j].1.a,
            sides[j].1.b,
        ))
    })?;
    let across = sides[near].0;
    let between: Vec<Side> = sides
        .iter()
        .filter(|(f, _)| *f == across)
        .map(|(_, s)| *s)
        .collect();
    let first = between
        .iter()
        .position(|s| key(s.a) == key(sides[near].1.a) && key(s.b) == key(sides[near].1.b))?;
    let (path, closed) = run(&between, first);
    let points: Vec<V3> = std::iter::once(path[0].a)
        .chain(path.iter().map(|s| s.b))
        .collect();
    let (start, end) = (points[0], points[points.len() - 1]);
    let length: f64 = path.iter().map(|s| vec3::len(vec3::sub(s.b, s.a))).sum();
    let flat = |f: u32| matches!(faces.table.get(f as usize), Some(Surface::Plane { .. }));
    let chord = vec3::len(vec3::sub(end, start));
    let size = mesh.bounds().map_or(1.0, |b| b.diagonal()).max(1e-9);
    let straight = !closed
        && chord > 0.0
        && points
            .iter()
            .all(|&p| dist_to_segment(p, start, end) <= 1e-7 * size);
    // straight edges between flat faces are the flat pick's
    if straight && flat(mine) && flat(across) {
        return None;
    }
    let folds: Vec<(f64, bool, bool)> = path.iter().filter_map(|s| fold(mesh, s)).collect();
    let middle = path[path.len() / 2];
    let (dihedral, convex, _) = fold(mesh, &middle).or_else(|| folds.first().copied())?;
    let reason = if folds.iter().any(|f| !f.2) {
        Some(TOO_FLAT)
    } else if folds.iter().any(|f| f.1 != convex) {
        Some(BOTH_WAYS)
    } else {
        None
    };
    let key_of = |f: u32| faces.keys.get(f as usize).copied().filter(|&k| k != 0);
    let edge = EdgeRef {
        a: start,
        b: if closed { start } else { end },
        face: normal(mesh, middle.mine),
        moved: false,
        center: None,
        keys: key_of(mine).zip(key_of(across)).map(|(a, b)| [a, b]),
        curved: true,
    };
    #[allow(clippy::cast_possible_truncation, reason = "triangle counts fit u32")]
    let face_of = |f: u32, n: V3| EdgeFace {
        normal: n,
        curved: !flat(f),
        triangles: (0..mesh.triangles.len())
            .filter(|&t| id(t) == f)
            .map(|t| t as u32)
            .collect(),
    };
    let supported = reason.is_none();
    Some(EdgePick {
        edge,
        length_mm: length,
        faces: vec![
            face_of(mine, normal(mesh, middle.mine)),
            face_of(across, normal(mesh, middle.other)),
        ],
        dihedral_deg: dihedral,
        convex,
        supported,
        reason: reason.map(str::to_owned),
        max_distance_mm: [0.0; 2],
        max_radius_mm: 0.0,
        chain_max_distance_mm: [0.0; 2],
        chain_max_radius_mm: 0.0,
        loop_max_distance_mm: [0.0; 2],
        loop_max_radius_mm: 0.0,
        chain: vec![edge],
        ring: vec![LoopEdge { edge, supported }],
        path: points,
    })
}
