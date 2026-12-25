// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! face identity: which triangles of a mesh form one face of the model, and what surface that face is
//!
//! A mesh may carry a face id per triangle and a table of faces. Ops that make geometry tag what they make (a box
//! has six planes), booleans carry the ids through manifold's per-triangle face ids, and a mesh that arrives
//! without them gets them by recognition: coplanar neighbors form a plane, the rest smooth regions.
// triangle and face indices are checked by `Faces::check` when a mesh enters the crate
#![allow(clippy::indexing_slicing)]
#![allow(
    clippy::cast_possible_truncation,
    reason = "triangle and face counts stay below 2^32, checked by `TriMesh::validate`"
)]

use crate::error::{Error, Result};
use crate::mesh::TriMesh;
use crate::vec3::{self, V3};
use crate::xform::{self, Mat4};
#[cfg(feature = "cad")]
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// The surface a face lies on. Plane normals point out of the solid; the other kinds say nothing about the side.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "cad", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "cad", serde(tag = "kind", rename_all = "camelCase"))]
pub enum Surface {
    /// Points `p` with `dot(normal, p) == offset`.
    Plane {
        normal: V3,
        offset: f64,
    },
    /// Points at `radius` from the line through `origin` along the unit `axis`.
    Cylinder {
        origin: V3,
        axis: V3,
        radius: f64,
    },
    /// Points on the cone with its tip at `apex`, opening along the unit `axis` at `half_angle` radians.
    Cone {
        apex: V3,
        axis: V3,
        #[cfg_attr(feature = "cad", serde(rename = "halfAngle"))]
        half_angle: f64,
    },
    Sphere {
        center: V3,
        radius: f64,
    },
    /// A face with no known surface: a smooth region of an imported mesh, a round, text.
    Other,
}

impl Surface {
    /// The same surface seen from the other side (a cutter's face becomes the wall of the hole it cuts).
    #[must_use]
    pub fn flipped(self) -> Self {
        match self {
            Self::Plane { normal, offset } => Self::Plane {
                normal: vec3::scale(normal, -1.0),
                offset: -offset,
            },
            s => s,
        }
    }
}

impl Surface {
    /// The surface after the affine map `m`. Planes follow any map; cylinders, cones and spheres follow a rigid
    /// move or a uniform scale and become `Other` under a stretch, which no longer leaves them round.
    #[must_use]
    pub fn transformed(self, m: &Mat4) -> Self {
        let mirror = xform::det(m) < 0.0;
        match self {
            Self::Plane { normal, offset } => {
                let t1 = vec3::any_perpendicular(normal);
                let t2 = vec3::cross(normal, t1);
                let n = vec3::cross(xform::apply_dir(m, t1), xform::apply_dir(m, t2));
                let Some(n) = vec3::normalize(if mirror { vec3::scale(n, -1.0) } else { n }) else {
                    return Self::Other;
                };
                let p = xform::apply(m, vec3::scale(normal, offset));
                Self::Plane {
                    normal: n,
                    offset: vec3::dot(n, p),
                }
            }
            Self::Other => Self::Other,
            round => {
                let Some(s) = similarity_scale(m) else {
                    return Self::Other;
                };
                let axis_of = |a: V3| vec3::normalize(xform::apply_dir(m, a));
                match round {
                    Self::Cylinder { origin, axis, radius } => {
                        axis_of(axis).map_or(Self::Other, |axis| Self::Cylinder {
                            origin: xform::apply(m, origin),
                            axis,
                            radius: radius * s,
                        })
                    }
                    Self::Cone {
                        apex,
                        axis,
                        half_angle,
                    } => axis_of(axis).map_or(Self::Other, |axis| Self::Cone {
                        apex: xform::apply(m, apex),
                        axis,
                        half_angle,
                    }),
                    Self::Sphere { center, radius } => Self::Sphere {
                        center: xform::apply(m, center),
                        radius: radius * s,
                    },
                    other => other,
                }
            }
        }
    }
}

/// The scale of a map that is a rigid move times a uniform scale (and maybe a mirror), or none.
fn similarity_scale(m: &Mat4) -> Option<f64> {
    let cols = [[m[0], m[1], m[2]], [m[4], m[5], m[6]], [m[8], m[9], m[10]]];
    let lens = cols.map(vec3::len);
    let s = lens[0];
    let close = |a: f64, b: f64| (a - b).abs() <= 1e-9 * s.max(1.0);
    let square = close(lens[1], s)
        && close(lens[2], s)
        && close(vec3::dot(cols[0], cols[1]), 0.0)
        && close(vec3::dot(cols[1], cols[2]), 0.0)
        && close(vec3::dot(cols[0], cols[2]), 0.0);
    (square && s > 0.0).then_some(s)
}

impl Faces {
    /// The faces after the affine map `m`, each surface moved with it.
    #[must_use]
    pub fn transformed(&self, m: &Mat4) -> Self {
        Self {
            ids: self.ids.clone(),
            table: self.table.iter().map(|s| s.transformed(m)).collect(),
            keys: self.keys.clone(),
            from: self.from.clone(),
        }
    }
}

/// A face id for each triangle and the surface of each face.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "cad", derive(Serialize, Deserialize))]
pub struct Faces {
    /// One per triangle, an index into `table`.
    pub ids: Vec<u32>,
    pub table: Vec<Surface>,
    /// A key for each face in `table` that says where the face came from, the same in every replay of a history
    /// (see `with_key_salt`); empty when the faces have none. 0 is no key.
    #[cfg_attr(feature = "cad", serde(default, skip_serializing_if = "Vec::is_empty"))]
    pub keys: Vec<u64>,
    /// For each face in `table`, the key of the face it came from when it has none of its own (a piece of a face a
    /// cut split): what made it is still known, while a reference to it still asks for repair. Empty when no face
    /// has one; 0 is none.
    #[cfg_attr(feature = "cad", serde(default, skip_serializing_if = "Vec::is_empty"))]
    pub from: Vec<u64>,
}

impl Faces {
    pub fn check(&self, what: &str, triangles: usize) -> Result<()> {
        if self.ids.len() != triangles {
            return Err(Error::mesh(what, "faces must have one id per triangle"));
        }
        if self.ids.iter().any(|&i| i as usize >= self.table.len()) {
            return Err(Error::mesh(what, "a face id is not in the face table"));
        }
        if !self.keys.is_empty() && self.keys.len() != self.table.len() {
            return Err(Error::mesh(what, "faces must have one key per face, or none"));
        }
        if !self.from.is_empty() && self.from.len() != self.table.len() {
            return Err(Error::mesh(
                what,
                "faces must say where each face came from, or none",
            ));
        }
        Ok(())
    }

    /// Keeps the ids of the triangles `keep` says to keep, in order.
    #[must_use]
    pub fn retained(&self, keep: impl Fn(usize) -> bool) -> Self {
        Self {
            ids: self
                .ids
                .iter()
                .enumerate()
                .filter(|&(i, _)| keep(i))
                .map(|(_, &id)| id)
                .collect(),
            table: self.table.clone(),
            keys: self.keys.clone(),
            from: self.from.clone(),
        }
        .compacted()
    }

    /// Drops faces no triangle uses and numbers the rest in order of first use.
    #[must_use]
    pub fn compacted(self) -> Self {
        let mut map: HashMap<u32, u32> = HashMap::new();
        let mut table = Vec::new();
        let mut keys = Vec::new();
        let mut from = Vec::new();
        let ids = self
            .ids
            .iter()
            .map(|&id| {
                *map.entry(id).or_insert_with(|| {
                    table.push(self.table[id as usize]);
                    if let Some(&k) = self.keys.get(id as usize) {
                        keys.push(k);
                    }
                    if let Some(&k) = self.from.get(id as usize) {
                        from.push(k);
                    }
                    (table.len() - 1) as u32
                })
            })
            .collect();
        if from.iter().all(|&k| k == 0) {
            from.clear();
        }
        Self {
            ids,
            table,
            keys,
            from,
        }
    }

    /// True when these faces can belong to `mesh`: one id per triangle, every id in the table, and the first
    /// triangle of each plane face on that plane. A caller that changed the triangles or moved the vertices
    /// without the faces fails this, and its faces are better found again.
    #[cfg(feature = "cad")]
    pub fn fit(&self, mesh: &TriMesh) -> bool {
        if self.check("mesh", mesh.triangles.len()).is_err() {
            return false;
        }
        let size = mesh.bounds().map_or(1.0, |b| b.diagonal());
        let tol = (size * 1e-6).max(1e-4);
        let mut seen = vec![false; self.table.len()];
        self.ids.iter().zip(&mesh.triangles).all(|(&id, &t)| {
            if std::mem::replace(&mut seen[id as usize], true) {
                return true;
            }
            match self.table[id as usize] {
                Surface::Plane { normal, offset } => mesh
                    .corners(t)
                    .iter()
                    .all(|&p| (vec3::dot(normal, p) - offset).abs() < tol),
                _ => true,
            }
        })
    }

    /// Adds a face to the table and returns its id.
    pub fn push(&mut self, s: Surface) -> u32 {
        self.table.push(s);
        (self.table.len() - 1) as u32
    }

    /// The triangles of face `id`.
    pub fn triangles_of(&self, id: u32) -> Vec<u32> {
        self.ids
            .iter()
            .enumerate()
            .filter(|&(_, &f)| f == id)
            .map(|(t, _)| t as u32)
            .collect()
    }
}

/// Neighbors closer to parallel than this belong to one flat face.
#[cfg(feature = "cad")]
const FLAT_COS: f64 = 0.999_999;
/// Neighbors closer to parallel than this belong to one smooth face (about 25 degrees, finer than any corner a
/// part is drawn with and coarser than the facets of a tessellated round).
#[cfg(feature = "cad")]
const SMOOTH_COS: f64 = 0.906;
/// A flat group in a smooth region is a plane of its own when its area is this many times the region's median
/// group (a facet strip of a round is about the median; the flat top beside the round is far larger).
#[cfg(feature = "cad")]
const PLANE_OVER_FACET: f64 = 4.0;
/// A smooth face is a cylinder when its corners fit one to within this share of the radius: a tessellated
/// cylinder's corners lie on it exactly; a round that turns a corner into a sphere does not fit.
#[cfg(feature = "cad")]
const CYLINDER_FIT: f64 = 1e-4;

/// Faces found from the mesh alone: coplanar neighbors across an edge form a plane, and the facets of a round
/// (neighbors that meet at a shallow angle, none much larger than the others) form one smooth face.
#[cfg(feature = "cad")]
pub fn recognize(mesh: &TriMesh) -> Faces {
    let n = mesh.triangles.len();
    let normals: Vec<Option<V3>> = mesh
        .triangles
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|i| mesh.positions[i as usize]);
            vec3::normalize(vec3::tri_normal(a, b, c))
        })
        .collect();
    let size = mesh.bounds().map_or(1.0, |b| b.diagonal());
    let tol = (size * 1e-6).max(1e-6);
    let mut edges: HashMap<(u32, u32), Vec<u32>> = HashMap::with_capacity(n * 2);
    for (t, tri) in mesh.triangles.iter().enumerate() {
        for j in 0..3 {
            let (a, b) = (tri[j], tri[(j + 1) % 3]);
            edges.entry((a.min(b), a.max(b))).or_default().push(t as u32);
        }
    }
    let mut parent: Vec<u32> = (0..n as u32).collect();
    let flat = |s: usize, t: usize| -> bool {
        let (Some(ns), Some(nt)) = (normals[s], normals[t]) else {
            return false;
        };
        if vec3::dot(ns, nt) < FLAT_COS {
            return false;
        }
        let p0 = mesh.positions[mesh.triangles[s][0] as usize];
        mesh.triangles[t]
            .iter()
            .all(|&i| vec3::dot(vec3::sub(mesh.positions[i as usize], p0), ns).abs() < tol)
    };
    let mut pairs: Vec<(u32, u32)> = edges
        .values()
        .filter(|f| f.len() == 2)
        .map(|f| (f[0].min(f[1]), f[0].max(f[1])))
        .collect();
    pairs.sort_unstable();
    // 1. Coplanar neighbors form flat groups: a box side, or one facet strip of a tessellated round.
    for &(s, t) in &pairs {
        if flat(s as usize, t as usize) {
            union(&mut parent, s, t);
        }
    }
    let group: Vec<u32> = (0..n as u32).map(|t| root(&mut parent, t)).collect();
    let mut area: HashMap<u32, f64> = HashMap::new();
    for (t, tri) in mesh.triangles.iter().enumerate() {
        let [a, b, c] = tri.map(|i| mesh.positions[i as usize]);
        *area.entry(group[t]).or_default() += vec3::len(vec3::tri_normal(a, b, c)) * 0.5;
    }
    // 2. Groups that meet at a shallow angle form smooth regions.
    let smooth = |s: u32, t: u32| match (normals[s as usize], normals[t as usize]) {
        (Some(a), Some(b)) => vec3::dot(a, b) > SMOOTH_COS,
        _ => false,
    };
    let mut region: Vec<u32> = (0..n as u32).collect();
    for &(s, t) in &pairs {
        if group[s as usize] != group[t as usize] && smooth(s, t) {
            union(&mut region, group[s as usize], group[t as usize]);
        }
    }
    // 3. In a region, a group much larger than its typical facet is a real plane (the top beside a round);
    // the other groups are facets of the round and join each other into one face.
    let mut by_region: HashMap<u32, Vec<f64>> = HashMap::new();
    let mut seen = std::collections::HashSet::new();
    for &g in &group {
        if seen.insert(g) {
            let r = root(&mut region, g);
            by_region
                .entry(r)
                .or_default()
                .push(area.get(&g).copied().unwrap_or(0.0));
        }
    }
    let mut typical: HashMap<u32, (usize, f64)> = HashMap::new();
    for (r, mut areas) in by_region {
        areas.sort_by(f64::total_cmp);
        typical.insert(r, (areas.len(), areas[areas.len() / 2]));
    }
    let mut plane = |g: u32| -> bool {
        let r = root(&mut region, g);
        let (count, median) = typical.get(&r).copied().unwrap_or((1, 0.0));
        count == 1 || area.get(&g).copied().unwrap_or(0.0) > PLANE_OVER_FACET * median
    };
    let is_plane: HashMap<u32, bool> = group.iter().map(|&g| (g, plane(g))).collect();
    let mut face = group.clone();
    for &(s, t) in &pairs {
        let (gs, gt) = (group[s as usize], group[t as usize]);
        if gs != gt && smooth(s, t) && !is_plane[&gs] && !is_plane[&gt] {
            union(&mut face, gs, gt);
        }
    }
    number(mesh, &normals, &group, &mut face, &is_plane)
}

/// Numbers the faces in order of first use, each with its surface: the plane of a flat group, or none known.
#[cfg(feature = "cad")]
fn number(
    mesh: &TriMesh,
    normals: &[Option<V3>],
    group: &[u32],
    face: &mut [u32],
    is_plane: &HashMap<u32, bool>,
) -> Faces {
    let n = group.len();
    let mut ids = Vec::with_capacity(n);
    let mut table = Vec::new();
    let mut map: HashMap<u32, u32> = HashMap::new();
    let mut round: Vec<Vec<u32>> = Vec::new();
    for t in 0..n {
        let f = root(face, group[t]);
        let id = *map.entry(f).or_insert_with(|| {
            let surface = match normals[t] {
                Some(normal) if is_plane[&group[t]] => {
                    let p = mesh.positions[mesh.triangles[t][0] as usize];
                    Surface::Plane {
                        normal,
                        offset: vec3::dot(normal, p),
                    }
                }
                _ => Surface::Other,
            };
            table.push(surface);
            round.push(Vec::new());
            (table.len() - 1) as u32
        });
        round[id as usize].push(t as u32);
        ids.push(id);
    }
    // A smooth face whose facets all lie on one cylinder is that cylinder (a hole, a boss, a rounded edge).
    for (id, tris) in round.iter().enumerate() {
        if matches!(table[id], Surface::Other)
            && let Some((origin, axis, radius)) = crate::measure::fit_cylinder(mesh, tris, CYLINDER_FIT)
        {
            table[id] = Surface::Cylinder { origin, axis, radius };
        }
    }
    Faces {
        ids,
        table,
        keys: Vec::new(),
        from: Vec::new(),
    }
}

fn root(p: &mut [u32], mut i: u32) -> u32 {
    while p[i as usize] != i {
        p[i as usize] = p[p[i as usize] as usize];
        i = p[i as usize];
    }
    i
}

fn union(p: &mut [u32], a: u32, b: u32) {
    let (a, b) = (root(p, a), root(p, b));
    if a != b {
        p[a.max(b) as usize] = a.min(b);
    }
}

/// Faces of a cut found from the mesh alone, its slivers joined to the planes they lie on. A cut leaves triangles of
/// next to no height along its seams (and rounding to f32 tilts them), whose normals say nothing, so recognition
/// makes them faces of their own and they part a face the cut left whole (the top of a block around a hole) into
/// pieces. Each sliver joins the plane of a neighbor it lies on, and the pieces of one plane that then meet are one
/// face again.
#[cfg(feature = "cad")]
pub(crate) fn recognize_cut(mesh: &TriMesh) -> Faces {
    let mut f = recognize(mesh);
    let size = mesh.bounds().map_or(1.0, |b| b.diagonal());
    let tol = (size * 1e-6).max(1e-6);
    let sliver: Vec<bool> = mesh
        .triangles
        .iter()
        .map(|&t| {
            // the height over its longest side
            let [a, b, c] = mesh.corners(t);
            let long = [vec3::sub(b, a), vec3::sub(c, b), vec3::sub(a, c)]
                .map(vec3::len)
                .into_iter()
                .fold(0.0, f64::max);
            vec3::len(vec3::tri_normal(a, b, c)) < tol * long
        })
        .collect();
    if !sliver.contains(&true) {
        return f;
    }
    let mut edges: HashMap<(u32, u32), Vec<u32>> = HashMap::with_capacity(mesh.triangles.len() * 2);
    for (t, tri) in mesh.triangles.iter().enumerate() {
        for j in 0..3 {
            let (a, b) = (tri[j], tri[(j + 1) % 3]);
            edges.entry((a.min(b), a.max(b))).or_default().push(t as u32);
        }
    }
    // in passes, so a run of slivers joins from its ends inward
    let mut settled: Vec<bool> = sliver.iter().map(|s| !s).collect();
    loop {
        let mut changed = false;
        let open: Vec<usize> = (0..settled.len()).filter(|&t| !settled[t]).collect();
        for t in open {
            let tri = mesh.triangles[t];
            let corners = mesh.corners(tri);
            let face = (0..3)
                .flat_map(|j| {
                    let (a, b) = (tri[j], tri[(j + 1) % 3]);
                    edges[&(a.min(b), a.max(b))].iter().copied()
                })
                .filter(|&o| o as usize != t && settled[o as usize])
                .map(|o| f.ids[o as usize])
                .find(|&id| match f.table[id as usize] {
                    Surface::Plane { normal, offset } => corners
                        .iter()
                        .all(|&p| (vec3::dot(normal, p) - offset).abs() < tol),
                    _ => false,
                });
            if let Some(id) = face {
                f.ids[t] = id;
                settled[t] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    merge_meeting_planes(mesh, f)
}

/// Joins faces that lie on the same plane and meet across an edge (two blocks united side by side have one top).
#[must_use]
pub fn merge_meeting_planes(mesh: &TriMesh, f: Faces) -> Faces {
    let size = mesh.bounds().map_or(1.0, |b| b.diagonal());
    let tol = (size * 1e-6).max(1e-6);
    let mut parent: Vec<u32> = (0..f.table.len() as u32).collect();
    let mut edges: HashMap<(u32, u32), u32> = HashMap::with_capacity(mesh.triangles.len() * 2);
    for (t, tri) in mesh.triangles.iter().enumerate() {
        for j in 0..3 {
            let (a, b) = (tri[j], tri[(j + 1) % 3]);
            let key = (a.min(b), a.max(b));
            match edges.get(&key) {
                Some(&other) => {
                    let (fa, fb) = (f.ids[t], f.ids[other as usize]);
                    if fa != fb && same_plane(f.table[fa as usize], f.table[fb as usize], tol) {
                        union(&mut parent, fa, fb);
                    }
                }
                None => {
                    edges.insert(key, t as u32);
                }
            }
        }
    }
    let ids: Vec<u32> = f.ids.iter().map(|&id| root(&mut parent, id)).collect();
    // A merged face keeps the smallest key of the faces it was made of.
    let mut keys = f.keys.clone();
    if !keys.is_empty() {
        for id in 0..f.table.len() as u32 {
            let r = root(&mut parent, id) as usize;
            let k = f.keys[id as usize];
            if k != 0 && (keys[r] == 0 || k < keys[r]) {
                keys[r] = k;
            }
        }
    }
    // one merged from faces without keys came from the smallest of theirs; one with a key needs none
    let mut from = f.from.clone();
    if !from.is_empty() {
        for id in 0..f.table.len() as u32 {
            let r = root(&mut parent, id) as usize;
            let k = f.from[id as usize];
            if k != 0 && (from[r] == 0 || k < from[r]) {
                from[r] = k;
            }
        }
        for (r, k) in from.iter_mut().enumerate() {
            if keys.get(r).is_some_and(|&key| key != 0) {
                *k = 0;
            }
        }
    }
    Faces {
        ids,
        table: f.table,
        keys,
        from,
    }
    .compacted()
}

#[cfg(feature = "cad")]
/// Keys are 52 bits, so a JSON number carries them exactly.
const KEY_BITS: u64 = (1 << 52) - 1;
#[cfg(feature = "cad")]
/// The salt of the keys a mesh gets when it comes in without any (a history's base).
const BASE_SALT: u64 = 0x5eed_ba5e;

#[cfg(feature = "cad")]
struct KeyScope {
    salt: u64,
    /// Meshes the step made so far, and meshes that came in without keys.
    next: u64,
    base_next: u64,
}

#[cfg(feature = "cad")]
thread_local! {
    static KEYS: std::cell::RefCell<Option<KeyScope>> = const { std::cell::RefCell::new(None) };
}

/// Runs `f` with face keys on: a step's own faces (its tools') get keys from `salt`, numbered in the order the
/// step makes them, so a replay of the step makes the same keys. `None` runs without new keys; keys already on a
/// mesh are carried either way.
#[cfg(feature = "cad")]
pub fn with_key_salt<R>(salt: Option<u64>, f: impl FnOnce() -> R) -> R {
    let before = KEYS.with(|k| {
        k.replace(salt.map(|salt| KeyScope {
            salt,
            next: 0,
            base_next: 0,
        }))
    });
    let out = f();
    KEYS.with(|k| k.replace(before));
    out
}

#[cfg(feature = "cad")]
fn key(salt: u64, ordinal: u64, face: u64) -> u64 {
    // splitmix64 of the three, cut to KEY_BITS and never 0
    let mut z = salt ^ ordinal.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ face.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^= z >> 31;
    (z & KEY_BITS).max(1)
}

/// True inside `with_key_salt`, where each mesh made without keys takes the step's next ones.
#[cfg(feature = "cad")]
pub(crate) fn keying() -> bool {
    KEYS.with(|k| k.borrow().is_some())
}

/// Keys for the `n` faces of a mesh the current step made, or none outside `with_key_salt`.
#[cfg(feature = "cad")]
pub(crate) fn fresh_keys(n: usize) -> Vec<u64> {
    KEYS.with(|k| {
        let mut k = k.borrow_mut();
        let Some(scope) = k.as_mut() else {
            return Vec::new();
        };
        scope.next += 1;
        (0..n as u64).map(|i| key(scope.salt, scope.next, i)).collect()
    })
}

/// The faces of `out`, a cut of `from` (a subtract). Where `from` has faces, a triangle on one of them stays on it,
/// and what `from` knew about it holds. Its surface: one found before an earlier answer rounded the corners to f32
/// holds, where the rounded corners may no longer fit it (a hole's wall). Its key: a face that is all that is left of
/// a face of `from` keeps that face's key, so a later step's reference to it holds when an earlier step changes; a
/// face the cut split into pieces gets 0 (no key), so a reference to one of them goes by its place, and the face's key
/// as `from`, so what made each piece is still known. The faces the cut
/// made are found from the mesh and get keys of the current step. No keys when neither `from` has them nor a step
/// is keying (`with_key_salt`).
#[cfg(feature = "cad")]
pub(crate) fn faces_after_cut(from: &TriMesh, out: &TriMesh) -> Faces {
    let mut found = recognize_cut(out);
    let Some(old) = from.faces.as_ref().filter(|f| f.fit(from)) else {
        found.keys = fresh_keys(found.table.len());
        return found;
    };
    let on = faces_under(from, old, out);
    // a face: triangles on one face of `from`, or on one found face the cut made, joined across their edges
    let n = out.triangles.len();
    let label = |t: usize| on[t].map_or((false, found.ids[t]), |o| (true, o));
    let mut parent: Vec<u32> = (0..n as u32).collect();
    let mut edges: HashMap<(u32, u32), u32> = HashMap::with_capacity(n * 2);
    for (t, tri) in out.triangles.iter().enumerate() {
        for j in 0..3 {
            let (a, b) = (tri[j], tri[(j + 1) % 3]);
            match edges.get(&(a.min(b), a.max(b))) {
                Some(&o) if label(o as usize) == label(t) => union(&mut parent, o, t as u32),
                Some(_) => {}
                None => {
                    edges.insert((a.min(b), a.max(b)), t as u32);
                }
            }
        }
    }
    let mut faces = Faces::default();
    let mut ids: HashMap<u32, u32> = HashMap::new();
    let mut from_face: Vec<Option<u32>> = Vec::new();
    for (t, &under) in on.iter().enumerate() {
        let r = root(&mut parent, t as u32);
        let id = *ids.entry(r).or_insert_with(|| {
            let mine = found.table[found.ids[t] as usize];
            faces.table.push(match under.map(|o| old.table[o as usize]) {
                Some(Surface::Other) | None => mine,
                Some(theirs) => theirs,
            });
            from_face.push(under);
            (faces.table.len() - 1) as u32
        });
        faces.ids.push(id);
    }
    let fresh = fresh_keys(faces.table.len());
    if old.keys.is_empty() || old.keys.len() != old.table.len() {
        faces.keys = fresh;
        return faces;
    }
    let mut pieces: HashMap<u32, usize> = HashMap::new();
    for &o in from_face.iter().flatten() {
        *pieces.entry(o).or_default() += 1;
    }
    faces.keys = from_face
        .iter()
        .enumerate()
        .map(|(id, was)| match *was {
            Some(o) if pieces[&o] == 1 => old.keys[o as usize],
            Some(_) => 0,
            None => fresh.get(id).copied().unwrap_or(0),
        })
        .collect();
    // a piece came from the face it is a piece of, or from where that face came from when it was a piece itself
    let came = |o: u32| old.from.get(o as usize).copied().unwrap_or(0);
    faces.from = from_face
        .iter()
        .map(|was| match *was {
            Some(o) if pieces[&o] == 1 => came(o),
            Some(o) if old.keys[o as usize] != 0 => old.keys[o as usize],
            Some(o) => came(o),
            None => 0,
        })
        .collect();
    if faces.from.iter().all(|&k| k == 0) {
        faces.from.clear();
    }
    faces
}

/// The face of `from` (with faces `old`) under the middle of each triangle of `out`, if any: one pass over `from`,
/// each of its triangles trying only the middles in its span along x.
#[cfg(feature = "cad")]
fn faces_under(from: &TriMesh, old: &Faces, out: &TriMesh) -> Vec<Option<u32>> {
    let mut mids: Vec<(usize, V3)> = out
        .triangles
        .iter()
        .enumerate()
        .map(|(t, &tri)| {
            let [a, b, c] = out.corners(tri);
            (t, vec3::scale(vec3::add(vec3::add(a, b), c), 1.0 / 3.0))
        })
        .collect();
    crate::order::sort_by_key(&mut mids, |p| crate::order::f64_key(p.1[0]));
    let tol = (from.bounds().map_or(1.0, |b| b.diagonal()) * 1e-6).max(1e-5);
    let mut under = vec![None::<u32>; out.triangles.len()];
    for (t, &tri) in from.triangles.iter().enumerate() {
        let [a, b, c] = from.corners(tri);
        let Some(nm) = vec3::normalize(vec3::tri_normal(a, b, c)) else {
            continue;
        };
        let lo = a[0].min(b[0]).min(c[0]) - tol;
        let hi = a[0].max(b[0]).max(c[0]) + tol;
        let start = mids.partition_point(|m| m.1[0] < lo);
        for &(k, p) in mids[start..].iter().take_while(|m| m.1[0] <= hi) {
            let inside = |u: V3, v: V3| {
                vec3::dot(vec3::cross(vec3::sub(v, u), vec3::sub(p, u)), nm)
                    >= -tol * vec3::len(vec3::sub(v, u))
            };
            if under[k].is_none()
                && vec3::dot(vec3::sub(p, a), nm).abs() < tol
                && inside(a, b)
                && inside(b, c)
                && inside(c, a)
            {
                under[k] = Some(old.ids[t]);
            }
        }
    }
    under
}

/// Gives a mesh that came in without face keys the keys of a history's base, in face order (inside
/// `with_key_salt` only): the same mesh, in the same place among a request's meshes, always gets the same keys,
/// whatever step it comes to.
#[cfg(feature = "cad")]
pub fn base_keys(mesh: &mut TriMesh) {
    if mesh.triangles.is_empty()
        || mesh
            .faces
            .as_ref()
            .is_some_and(|f| f.fit(mesh) && !f.keys.is_empty() && f.keys.len() == f.table.len())
    {
        return;
    }
    let Some(ordinal) = KEYS.with(|k| {
        k.borrow_mut().as_mut().map(|scope| {
            scope.base_next += 1;
            scope.base_next - 1
        })
    }) else {
        return;
    };
    // Faces from recognition, not any the mesh came with: a base saved without its faces and opened again gets the
    // same faces in the same order, so the same keys.
    let mut f = recognize(mesh);
    f.keys = (0..f.table.len() as u64)
        .map(|i| key(BASE_SALT, ordinal, i))
        .collect();
    mesh.faces = Some(f);
}

/// The plane of a box face along `axis` (0, 1 or 2), on its `max` side or not.
pub(crate) fn box_plane(axis: usize, max: bool, at: f64) -> Surface {
    let mut normal = [0.0; 3];
    let sign = if max { 1.0 } else { -1.0 };
    normal[axis] = sign;
    Surface::Plane {
        normal,
        offset: sign * at,
    }
}

/// True when two planes are the same plane facing the same way, within `tol` mm and about 0.1 degree.
pub fn same_plane(a: Surface, b: Surface, tol: f64) -> bool {
    match (a, b) {
        (
            Surface::Plane {
                normal: na,
                offset: oa,
            },
            Surface::Plane {
                normal: nb,
                offset: ob,
            },
        ) => vec3::dot(na, nb) > 0.999_998 && (oa - ob).abs() < tol,
        _ => false,
    }
}

/// Checks for tests: the faces a mesh carries agree with its geometry.
#[cfg(test)]
pub(crate) mod check {
    use super::*;

    /// Every triangle of a plane face lies on that plane and faces the way it does; every triangle of a cylinder
    /// face has its corners at the radius. Returns the number of faces.
    pub(crate) fn faces_agree(m: &TriMesh) -> usize {
        let f = m.faces.as_ref().expect("the mesh has faces");
        f.check("mesh", m.triangles.len()).unwrap();
        for (t, &id) in f.ids.iter().enumerate() {
            let [a, b, c] = m.corners(m.triangles[t]);
            match f.table[id as usize] {
                Surface::Plane { normal, offset } => {
                    for p in [a, b, c] {
                        assert!(
                            (vec3::dot(normal, p) - offset).abs() < 1e-6,
                            "triangle {t} is off its plane"
                        );
                    }
                    let n = vec3::normalize(vec3::tri_normal(a, b, c)).unwrap();
                    assert!(
                        vec3::dot(n, normal) > 0.9999,
                        "triangle {t} faces away from its plane"
                    );
                }
                Surface::Cylinder { origin, axis, radius } => {
                    for p in [a, b, c] {
                        let d = vec3::sub(p, origin);
                        let r = vec3::len(vec3::sub(d, vec3::scale(axis, vec3::dot(d, axis))));
                        assert!(
                            (r - radius).abs() < 1e-6,
                            "triangle {t} is off its cylinder: {r} against {radius}"
                        );
                    }
                }
                _ => {}
            }
        }
        f.table.len()
    }
}

#[cfg(all(test, feature = "cad"))]
mod tests {
    use super::*;
    use crate::build;

    #[test]
    fn a_box_is_recognized_as_six_planes() {
        let m = build::box_mesh([0.0; 3], [10.0, 20.0, 30.0]);
        let f = recognize(&m);
        assert_eq!(f.ids.len(), 12);
        assert_eq!(f.table.len(), 6);
        assert!(f.table.iter().all(|s| matches!(s, Surface::Plane { .. })));
        // The two triangles of each side share a face.
        for pair in f.ids.chunks(2) {
            assert_eq!(pair[0], pair[1]);
        }
        let top = f
            .table
            .iter()
            .find(|s| matches!(s, Surface::Plane { normal, .. } if normal[2] > 0.5))
            .copied()
            .unwrap();
        assert!(same_plane(top, box_plane(2, true, 30.0), 1e-9), "{top:?}");
    }

    #[test]
    fn a_cylinder_is_two_caps_and_one_round_side() {
        let m = build::cylinder(&crate::vec3::Frame::WORLD, 5.0, 0.0, 10.0, 48);
        let f = recognize(&m);
        let planes = f
            .table
            .iter()
            .filter(|s| matches!(s, Surface::Plane { .. }))
            .count();
        let round: Vec<Surface> = f
            .table
            .iter()
            .filter(|s| !matches!(s, Surface::Plane { .. }))
            .copied()
            .collect();
        assert_eq!(planes, 2, "{:?}", f.table);
        let [Surface::Cylinder { origin, axis, radius }] = round[..] else {
            panic!("not one cylinder: {round:?}")
        };
        assert!(
            (radius - 5.0).abs() < 1e-6 && axis[2].abs() > 0.999_999,
            "{round:?}"
        );
        assert!(origin[0].abs() < 1e-6 && origin[1].abs() < 1e-6, "{origin:?}");
        let mut m = m;
        m.faces = Some(f);
        check::faces_agree(&m);
    }

    #[test]
    fn a_rounded_edge_is_one_cylinder_and_the_flat_sides_beside_it_stay_planes() {
        let m = build::box_mesh([0.0; 3], [20.0, 10.0, 5.0]);
        let edge = crate::edge::EdgeRef {
            a: [0.0, 0.0, 5.0],
            b: [20.0, 0.0, 5.0],
            face: [0.0, 0.0, 1.0],
            moved: false,
            center: None,
            keys: None,
        };
        let profile = crate::edge::Profile::Fillet {
            radius: 2.0,
            tolerance: 0.01,
        };
        let r = crate::edge::apply(&m, &[edge], profile, &crate::boolean::BooleanOptions::default()).unwrap();
        let f = recognize(&r.mesh);
        let planes = f
            .table
            .iter()
            .filter(|s| matches!(s, Surface::Plane { .. }))
            .count();
        let round: Vec<Surface> = f
            .table
            .iter()
            .filter(|s| !matches!(s, Surface::Plane { .. }))
            .copied()
            .collect();
        assert_eq!(planes, 6, "{:?}", f.table);
        let [Surface::Cylinder { radius, axis, .. }] = round[..] else {
            panic!("not one cylinder: {round:?}")
        };
        assert!(
            (radius - 2.0).abs() < 1e-6 && axis[0].abs() > 0.999_999,
            "{round:?}"
        );
    }

    #[test]
    fn a_box_is_made_with_its_six_planes() {
        let m = build::box_mesh([1.0, 2.0, 3.0], [11.0, 22.0, 33.0]);
        let made = m.faces.clone().unwrap();
        made.check("box", m.triangles.len()).unwrap();
        // The planes it was made with are the planes its triangles lie on.
        for (t, &id) in made.ids.iter().enumerate() {
            let Surface::Plane { normal, offset } = made.table[id as usize] else {
                panic!("not a plane")
            };
            for &v in &m.triangles[t] {
                assert!((vec3::dot(normal, m.positions[v as usize]) - offset).abs() < 1e-9);
            }
            let [a, b, c] = m.triangles[t].map(|i| m.positions[i as usize]);
            assert!(vec3::dot(vec3::normalize(vec3::tri_normal(a, b, c)).unwrap(), normal) > 0.999_999);
        }
        assert_eq!(recognize(&m).table.len(), 6);
    }

    use crate::fm::Fm as _;

    fn kinds(m: &TriMesh) -> (usize, usize) {
        let f = m.faces.as_ref().unwrap();
        let planes = f
            .table
            .iter()
            .filter(|s| matches!(s, Surface::Plane { .. }))
            .count();
        let cylinders = f
            .table
            .iter()
            .filter(|s| matches!(s, Surface::Cylinder { .. }))
            .count();
        (planes, cylinders)
    }

    #[test]
    fn an_extruded_circle_is_two_caps_and_a_cylinder() {
        let frame = crate::vec3::Frame::from_normal([1.0, 2.0, 3.0], [0.2, -0.3, 1.0], None).unwrap();
        let m = build::cylinder(&frame, 4.0, 0.0, 6.0, 64);
        assert_eq!(check::faces_agree(&m), 3);
        assert_eq!(kinds(&m), (2, 1));
    }

    #[test]
    fn an_extruded_rounded_rectangle_has_four_flat_sides_and_four_round_corners() {
        use crate::poly2d::{self, Polygon};
        let mut ring = Vec::new();
        for (cx, cy, a0) in [
            (8.0, 3.0, 0.0),
            (2.0, 3.0, 90.0),
            (2.0, -3.0, 180.0),
            (8.0, -3.0, 270.0),
        ] {
            for k in 0..=8 {
                let a = (a0 + f64::from(k) * 90.0 / 8.0_f64).to_radians();
                ring.push([cx + 2.0 * a.m_cos(), cy + 2.0 * a.m_sin()]);
            }
        }
        ring.dedup_by(|a, b| (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9);
        let m = build::extrude(&[Polygon::simple(ring)], &crate::vec3::Frame::WORLD, 0.0, 5.0).unwrap();
        assert_eq!(check::faces_agree(&m), 10);
        assert_eq!(kinds(&m), (6, 4));
        let hexagon = Polygon::simple(poly2d::circle([0.0, 0.0], 5.0, 6));
        let h = build::extrude(&[hexagon], &crate::vec3::Frame::WORLD, 0.0, 5.0).unwrap();
        assert_eq!(kinds(&h), (8, 0));
    }

    #[test]
    fn a_round_hole_in_an_extrusion_is_a_cylinder_facing_in() {
        use crate::poly2d::{self, Polygon};
        let mut hole = poly2d::circle([0.0, 0.0], 2.0, 48);
        hole.reverse();
        let ring = Polygon {
            outer: vec![[-6.0, -6.0], [6.0, -6.0], [6.0, 6.0], [-6.0, 6.0]],
            holes: vec![hole],
        };
        let m = build::extrude(&[ring], &crate::vec3::Frame::WORLD, 0.0, 3.0).unwrap();
        assert_eq!(check::faces_agree(&m), 7);
        assert_eq!(kinds(&m), (6, 1));
    }

    #[test]
    fn retained_ids_follow_the_kept_triangles_and_drop_unused_faces() {
        let m = build::box_mesh([0.0; 3], [1.0; 3]);
        let f = recognize(&m);
        let kept = f.retained(|i| i < 4);
        assert_eq!(kept.ids.len(), 4);
        assert_eq!(kept.table.len(), 2);
        assert!(kept.check("faces", 4).is_ok());
    }
}

// a stored key must name one connected face before an edit.
#[cfg(feature = "cad")]
pub(crate) fn resolve_key(mesh: &TriMesh, faces: &Faces, key: u64) -> Result<u32> {
    let matches: Vec<u32> = faces
        .keys
        .iter()
        .enumerate()
        .filter_map(|(i, &k)| {
            let id = u32::try_from(i).ok()?;
            (k == key && faces.ids.contains(&id)).then_some(id)
        })
        .collect();
    if matches.is_empty() {
        return Err(Error::invalid(
            "faceReference",
            "the face reference is missing; repair the reference before editing",
        ));
    }
    if matches.len() != 1 || !connected_face(mesh, faces, matches[0]) {
        return Err(Error::invalid(
            "faceReference",
            "the face reference was split; repair the reference before editing",
        ));
    }
    Ok(matches[0])
}

// whether a stored key names a face at all: one that names none is missing, not split.
#[cfg(feature = "cad")]
pub(crate) fn key_named(faces: &Faces, key: u64) -> bool {
    faces
        .keys
        .iter()
        .enumerate()
        .any(|(i, &k)| k == key && u32::try_from(i).is_ok_and(|id| faces.ids.contains(&id)))
}

// a keyed face must be one region joined across edges, not disconnected fragments.
#[cfg(feature = "cad")]
fn connected_face(mesh: &TriMesh, faces: &Faces, face: u32) -> bool {
    fn root(parent: &[usize], mut i: usize) -> usize {
        while parent[i] != i {
            i = parent[i];
        }
        i
    }
    let mut parent: Vec<usize> = (0..mesh.triangles.len()).collect();
    let mut edges = HashMap::new();
    let mut first = None;
    for (i, t) in mesh
        .triangles
        .iter()
        .enumerate()
        .filter(|(i, _)| faces.ids[*i] == face)
    {
        first.get_or_insert(i);
        for j in 0..3 {
            let (a, b) = (t[j], t[(j + 1) % 3]);
            if let Some(other) = edges.insert((a.min(b), a.max(b)), i) {
                let (left, right) = (root(&parent, i), root(&parent, other));
                parent[left] = right;
            }
        }
    }
    first.is_some_and(|first| {
        faces
            .ids
            .iter()
            .enumerate()
            .filter(|(_, id)| **id == face)
            .all(|(i, _)| root(&parent, i) == root(&parent, first))
    })
}
