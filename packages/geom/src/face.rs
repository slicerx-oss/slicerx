// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! the face shape tool
// ring indices are taken modulo their length; triangle indices come from
// the validated mesh
#![allow(clippy::indexing_slicing)]

use crate::array::{self, ArraySpec};
use crate::boolean::{self, BoolOp, BooleanOptions, BooleanReport};
use crate::build;
use crate::error::{Error, Result};
use crate::faces::{self, Surface};
use crate::fm::Fm;
use crate::measure::Topology;
use crate::mesh::TriMesh;
use crate::outline::{self, TextOptions};
use crate::poly2d::{self, Polygon};
use crate::sketch;
use crate::svg;
use crate::vec3::{self, Frame, V2, V3};
use crate::xform::{self, Mat4};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;

/// joins and cuts reach this far past the face so the boolean never meets two coincident faces
const OVERLAP_MM: f64 = 0.01;
const ARC_TOL_MM: f64 = 0.005;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FaceFrame {
    pub origin: V3,
    pub normal: V3,
    pub u: V3,
    pub v: V3,
}

impl FaceFrame {
    pub fn for_normal(origin: V3, normal: V3) -> Result<Self> {
        let w =
            vec3::normalize(normal).ok_or_else(|| Error::invalid("normal", "must be a non-zero vector"))?;
        let u = if w[2].abs() > 0.9 {
            vec3::normalize([1.0 - w[0] * w[0], -w[0] * w[1], -w[0] * w[2]]).unwrap_or([1.0, 0.0, 0.0])
        } else {
            vec3::normalize(vec3::cross([0.0, 0.0, 1.0], w)).unwrap_or([1.0, 0.0, 0.0])
        };
        let v = vec3::cross(w, u);
        Ok(Self {
            origin,
            normal: w,
            u,
            v,
        })
    }

    pub fn bed(origin: V2) -> Self {
        Self {
            origin: [origin[0], origin[1], 0.0],
            normal: [0.0, 0.0, 1.0],
            u: [1.0, 0.0, 0.0],
            v: [0.0, 1.0, 0.0],
        }
    }

    pub fn checked(&self) -> Result<Frame> {
        let w =
            vec3::normalize(self.normal).ok_or_else(|| Error::invalid("frame", "normal must be non-zero"))?;
        Frame::from_normal(self.origin, w, Some(self.u)).ok_or_else(|| Error::invalid("frame", "bad axes"))
    }

    fn frame(&self) -> Frame {
        Frame {
            origin: self.origin,
            u: self.u,
            v: self.v,
            w: self.normal,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FacePick {
    pub frame: FaceFrame,
    pub outline: Vec<Polygon>,
    pub area_mm2: f64,
    pub at: V2,
    pub min: V2,
    pub max: V2,
    pub triangles: Vec<u32>,
}

pub fn pick_face(mesh: &TriMesh, triangle: u32, at: V3) -> Result<FacePick> {
    mesh.validate("face")?;
    if triangle as usize >= mesh.triangles.len() {
        return Err(Error::invalid("triangle", "out of range"));
    }
    // a facet of a known round (a cylinder side, a hole wall) is part of a curved face, however flat it is
    let found;
    let faces = if let Some(f) = &mesh.faces {
        f
    } else {
        found = crate::faces::recognize(mesh);
        &found
    };
    if let Some(&id) = faces.ids.get(triangle as usize)
        && matches!(
            faces.table.get(id as usize),
            Some(Surface::Cylinder { .. } | Surface::Cone { .. } | Surface::Sphere { .. })
        )
    {
        return Err(Error::invalid("face", "pick a flat face"));
    }
    let topo = Topology::new(mesh);
    let region = topo.flat_region(triangle);
    let boundary = topo.region_boundary(&region);
    if boundary.iter().all(|(a, b)| !topo.is_sharp(*a, *b)) && !rounded_all_round(&topo, &region, &boundary) {
        return Err(Error::invalid("face", "pick a flat face"));
    }
    let normal = topo.normals[triangle as usize];
    let (mut acc, mut area) = ([0.0; 3], 0.0);
    for &t in &region {
        let [a, b, c] = topo.corners(t);
        let w = vec3::len(vec3::tri_normal(a, b, c)) * 0.5;
        acc = vec3::add(acc, vec3::scale(vec3::add(vec3::add(a, b), c), w / 3.0));
        area += w;
    }
    if area <= 0.0 {
        return Err(Error::invalid("face", "the face has no area"));
    }
    let origin = vec3::scale(acc, 1.0 / area);
    let frame = FaceFrame::for_normal(origin, normal)?;
    let f = frame.frame();
    let rings = chain_loops(&boundary)
        .into_iter()
        .map(|l| l.into_iter().map(|p| f.project(p)).collect::<Vec<V2>>())
        .filter(|r| r.len() >= 3)
        .collect::<Vec<_>>();
    let outline = poly2d::nest(rings);
    let (min, max) = outline.iter().flat_map(|p| p.outer.iter()).fold(
        ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]),
        |(lo, hi), v| {
            (
                [lo[0].min(v[0]), lo[1].min(v[1])],
                [hi[0].max(v[0]), hi[1].max(v[1])],
            )
        },
    );
    Ok(FacePick {
        frame,
        outline,
        area_mm2: area,
        at: f.project(at),
        min,
        max,
        triangles: region,
    })
}

/// a flat face rounded all round meets only strips much smaller than itself; a facet of a curved
/// surface meets facets of its own size
fn rounded_all_round(topo: &Topology<'_>, region: &[u32], boundary: &[(V3, V3)]) -> bool {
    let area = topo.area(region);
    let mut seen: HashSet<u32> = region.iter().copied().collect();
    for &(a, b) in boundary {
        for &n in topo.edge_faces(a, b) {
            if seen.contains(&n) {
                continue;
            }
            let strip = topo.flat_region(n);
            if topo.area(&strip) * 4.0 > area {
                return false;
            }
            seen.extend(strip);
        }
    }
    true
}

fn chain_loops(edges: &[(V3, V3)]) -> Vec<Vec<V3>> {
    let k = |p: V3| p.map(|c| (c + 0.0).to_bits());
    let mut next: HashMap<[u64; 3], Vec<usize>> = HashMap::new();
    for (i, (a, _)) in edges.iter().enumerate() {
        next.entry(k(*a)).or_default().push(i);
    }
    let mut used = vec![false; edges.len()];
    let mut loops = Vec::new();
    for s in 0..edges.len() {
        if used[s] {
            continue;
        }
        let mut ring = Vec::new();
        let mut i = s;
        loop {
            used[i] = true;
            ring.push(edges[i].0);
            let Some(j) = next
                .get(&k(edges[i].1))
                .and_then(|c| c.iter().copied().find(|&j| !used[j]))
            else {
                break;
            };
            i = j;
        }
        loops.push(ring);
    }
    loops
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PolygonFit {
    #[default]
    Inscribed,
    Circumscribed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Shape {
    Rectangle {
        width_mm: f64,
        height_mm: f64,
        #[serde(default)]
        corner_radius_mm: f64,
        /// the radius of the two corners at the +x end, in place of `corner_radius_mm` there
        #[serde(default, skip_serializing_if = "Option::is_none")]
        front_radius_mm: Option<f64>,
        /// the radius of the two corners at the -x end, in place of `corner_radius_mm` there
        #[serde(default, skip_serializing_if = "Option::is_none")]
        back_radius_mm: Option<f64>,
    },
    Circle {
        diameter_mm: f64,
    },
    Slot {
        length_mm: f64,
        width_mm: f64,
    },
    Ellipse {
        width_mm: f64,
        height_mm: f64,
    },
    Polygon {
        sides: usize,
        diameter_mm: f64,
        #[serde(default)]
        fit: PolygonFit,
    },
    Text {
        text: String,
        size_mm: f64,
        #[serde(default)]
        letter_spacing_mm: f64,
        #[serde(default)]
        line_spacing: Option<f64>,
        #[serde(default)]
        align: outline::Align,
    },
    Sketch {
        loops: Vec<sketch::Loop>,
    },
    Svg {
        svg: String,
        width_mm: f64,
        #[serde(default)]
        tolerance_mm: Option<f64>,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Placement {
    pub center: V2,
    pub rotation_deg: f64,
}

/// The radii of a rectangle's corners at its +x (front) and -x (back) ends: `front_radius_mm` and `back_radius_mm` where
/// given, else `corner_radius_mm`. `corner_radius_mm` is at most half the shorter side, an end's radius at most half the
/// height (at half, that end is a half circle), and the two ends together at most the width.
fn end_radii(w: f64, h: f64, corner: f64, front: Option<f64>, back: Option<f64>) -> Result<[f64; 2]> {
    if !(corner.is_finite() && corner >= 0.0 && corner <= w.min(h) / 2.0) {
        return Err(Error::invalid(
            "cornerRadiusMm",
            "between 0 and half the shorter side",
        ));
    }
    let end = |r: Option<f64>, what: &'static str| -> Result<f64> {
        match r {
            None => Ok(corner),
            Some(r) if r.is_finite() && r >= 0.0 && r <= h / 2.0 => Ok(r),
            Some(_) => Err(Error::invalid(what, "between 0 and half the height")),
        }
    };
    let (f, b) = (end(front, "frontRadiusMm")?, end(back, "backRadiusMm")?);
    if f + b > w {
        return Err(Error::invalid(
            if front.is_some() {
                "frontRadiusMm"
            } else {
                "backRadiusMm"
            },
            "together with the other end's radius, at most the width",
        ));
    }
    Ok([f, b])
}

/// A `w` by `h` rectangle centered on the origin, counterclockwise, its two +x corners rounded by `rf` and its two -x
/// corners by `rb` (0 leaves a corner sharp), each round `quarter` segments.
fn rounded_ring(w: f64, h: f64, rf: f64, rb: f64, quarter: usize) -> Vec<V2> {
    let (x, y) = (w / 2.0, h / 2.0);
    let mut ring = Vec::new();
    for (c, r, a0) in [
        ([x - rf, y - rf], rf, 0.0),
        ([-x + rb, y - rb], rb, PI / 2.0),
        ([-x + rb, -y + rb], rb, PI),
        ([x - rf, -y + rf], rf, 1.5 * PI),
    ] {
        if r > 0.0 {
            arc(c, r, a0, a0 + PI / 2.0, quarter, &mut ring);
        } else {
            ring.push(c);
        }
    }
    // a round of half the height meets the one beside it, and two rounds of half the width meet across the top
    ring.dedup_by(|a, b| (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9);
    if ring.len() > 1 {
        let (first, last) = (ring[0], ring[ring.len() - 1]);
        if (first[0] - last[0]).abs() < 1e-9 && (first[1] - last[1]).abs() < 1e-9 {
            ring.pop();
        }
    }
    ring
}

fn positive(v: f64, what: &'static str) -> Result<f64> {
    if v.is_finite() && v > 0.0 && v <= 10_000.0 {
        Ok(v)
    } else {
        Err(Error::invalid(what, "between 0 and 10000 mm"))
    }
}

fn arc(c: V2, r: f64, a0: f64, a1: f64, segs: usize, out: &mut Vec<V2>) {
    for i in 0..=segs {
        let a = a0 + (a1 - a0) * i as f64 / segs as f64;
        out.push([c[0] + r * a.m_cos(), c[1] + r * a.m_sin()]);
    }
}

/// segments for a full circle of radius `r` (at least 24, at most 256)
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped")]
fn circle_segs(r: f64) -> usize {
    let half = (1.0 - (ARC_TOL_MM / r).min(1.0)).m_acos();
    if half <= 0.0 {
        return 256;
    }
    ((PI / half).ceil() as usize).clamp(24, 256).next_multiple_of(4)
}

#[allow(clippy::too_many_lines, reason = "one arm per shape kind")]
fn shape_polygons(
    shape: &Shape,
    at: &Placement,
    font: Option<&[u8]>,
    inset: f64,
    segs_r: Option<f64>,
) -> Result<Vec<Polygon>> {
    let mut polys = match *shape {
        Shape::Rectangle {
            width_mm,
            height_mm,
            corner_radius_mm,
            front_radius_mm,
            back_radius_mm,
        } => {
            let (w, h) = (positive(width_mm, "widthMm")?, positive(height_mm, "heightMm")?);
            let [front, back] = end_radii(w, h, corner_radius_mm, front_radius_mm, back_radius_mm)?;
            let (w, h) = (w - 2.0 * inset, h - 2.0 * inset);
            if w <= 0.0 || h <= 0.0 {
                return Err(taper_error());
            }
            if front == 0.0 && back == 0.0 {
                vec![Polygon::simple(poly2d::rect(
                    [-w / 2.0, -h / 2.0],
                    [w / 2.0, h / 2.0],
                ))]
            } else {
                // a taper moves each round in with the sides, kept inside the smaller outline
                let shrink = |r0: f64| {
                    if r0 > 0.0 {
                        (r0 - inset).max(0.01).min(h / 2.0)
                    } else {
                        0.0
                    }
                };
                let (mut rf, mut rb) = (shrink(front), shrink(back));
                if rf + rb > w {
                    let k = w / (rf + rb);
                    rf *= k;
                    rb *= k;
                }
                let quarter = (circle_segs(segs_r.unwrap_or(front.max(back))) / 4).max(2);
                vec![Polygon::simple(rounded_ring(w, h, rf, rb, quarter))]
            }
        }
        Shape::Circle { diameter_mm } => {
            let r0 = positive(diameter_mm, "diameterMm")? / 2.0;
            let r = r0 - inset;
            if r <= 0.0 {
                return Err(taper_error());
            }
            vec![Polygon::simple(poly2d::circle(
                [0.0, 0.0],
                r,
                circle_segs(segs_r.unwrap_or(r0)),
            ))]
        }
        Shape::Slot { length_mm, width_mm } => {
            let (l, w) = (positive(length_mm, "lengthMm")?, positive(width_mm, "widthMm")?);
            if w > l {
                return Err(Error::invalid("widthMm", "at most the length"));
            }
            let r0 = w / 2.0;
            let r = r0 - inset;
            if r <= 0.0 {
                return Err(taper_error());
            }
            let x = l / 2.0 - r0;
            let half = (circle_segs(segs_r.unwrap_or(r0)) / 2).max(4);
            let mut ring = Vec::new();
            arc([x, 0.0], r, -PI / 2.0, PI / 2.0, half, &mut ring);
            arc([-x, 0.0], r, PI / 2.0, 1.5 * PI, half, &mut ring);
            ring.dedup();
            vec![Polygon::simple(ring)]
        }
        Shape::Ellipse { width_mm, height_mm } => {
            let (w, h) = (positive(width_mm, "widthMm")?, positive(height_mm, "heightMm")?);
            inset_free(
                vec![Polygon::simple(sketch::ellipse_points([0.0, 0.0], w, h, 0.0))],
                inset,
            )?
        }
        Shape::Polygon {
            sides,
            diameter_mm,
            fit,
        } => {
            if !(3..=64).contains(&sides) {
                return Err(Error::invalid("sides", "3 to 64"));
            }
            let d = positive(diameter_mm, "diameterMm")?;
            let n = sides as f64;
            let apothem0 = match fit {
                PolygonFit::Inscribed => d / 2.0 * (PI / n).m_cos(),
                PolygonFit::Circumscribed => d / 2.0,
            };
            let apothem = apothem0 - inset;
            if apothem <= 0.0 {
                return Err(taper_error());
            }
            let r = apothem / (PI / n).m_cos();
            let start = -PI / 2.0 - PI / n;
            let ring = (0..sides)
                .map(|i| {
                    let a = start + 2.0 * PI * i as f64 / n;
                    [r * a.m_cos(), r * a.m_sin()]
                })
                .collect();
            vec![Polygon::simple(ring)]
        }
        Shape::Text {
            ref text,
            size_mm,
            letter_spacing_mm,
            line_spacing,
            align,
        } => {
            if inset != 0.0 {
                return Err(Error::invalid("taperDeg", "text cannot be tapered"));
            }
            let opts = TextOptions {
                size_mm,
                letter_spacing_mm,
                line_spacing: line_spacing.unwrap_or(1.0),
                align,
                ..TextOptions::default()
            };
            outline::text_shape(text, font, &opts)?.polygons
        }
        Shape::Sketch { ref loops } => inset_free(sketch::polygons(loops)?, inset)?,
        Shape::Svg {
            ref svg,
            width_mm,
            tolerance_mm,
        } => inset_free(
            svg::outline(svg, width_mm, tolerance_mm.unwrap_or(0.02))?.0,
            inset,
        )?,
    };
    if !(at.center.iter().all(|c| c.is_finite()) && at.rotation_deg.is_finite()) {
        return Err(Error::invalid("placement", "must be finite"));
    }
    let (s, c) = at.rotation_deg.to_radians().m_sin_cos();
    for p in polys
        .iter_mut()
        .flat_map(|p| p.outer.iter_mut().chain(p.holes.iter_mut().flatten()))
    {
        *p = [
            at.center[0] + c * p[0] - s * p[1],
            at.center[1] + s * p[0] + c * p[1],
        ];
    }
    Ok(polys)
}

fn inset_free(polys: Vec<Polygon>, inset: f64) -> Result<Vec<Polygon>> {
    if inset == 0.0 {
        return Ok(polys);
    }
    sketch::inset_keeping_vertices(&polys, inset).ok_or_else(taper_error)
}

fn taper_error() -> Error {
    Error::invalid(
        "taperDeg",
        "the taper closes the shape before the full distance; use a smaller angle or distance",
    )
}

pub fn profile(shape: &Shape, at: &Placement, font: Option<&[u8]>) -> Result<Vec<Polygon>> {
    shape_polygons(shape, at, font, 0.0, None)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Extent {
    #[default]
    OneSide,
    Symmetric,
    TwoSides,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Operation {
    #[default]
    New,
    Join,
    Cut,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExtrudeSpec {
    pub distance_mm: f64,
    pub extent: Extent,
    pub distance2_mm: f64,
    pub flip: bool,
    /// draft in degrees, -45 to 45; positive narrows away from the face
    pub taper_deg: f64,
    pub operation: Operation,
}

impl Default for ExtrudeSpec {
    fn default() -> Self {
        Self {
            distance_mm: 5.0,
            extent: Extent::OneSide,
            distance2_mm: 0.0,
            flip: false,
            taper_deg: 0.0,
            operation: Operation::New,
        }
    }
}

fn piece(
    shape: &Shape,
    at: &Placement,
    font: Option<&[u8]>,
    frame: &Frame,
    lo: f64,
    hi: f64,
    tan: f64,
) -> Result<TriMesh> {
    if tan == 0.0 {
        let polys = shape_polygons(shape, at, font, 0.0, None)?;
        return build::extrude(&polys, frame, lo, hi);
    }
    let seg_r = match *shape {
        Shape::Rectangle {
            corner_radius_mm,
            front_radius_mm,
            back_radius_mm,
            ..
        } => front_radius_mm
            .unwrap_or(corner_radius_mm)
            .max(back_radius_mm.unwrap_or(corner_radius_mm)),
        Shape::Circle { diameter_mm } => diameter_mm / 2.0,
        Shape::Slot { width_mm, .. } => width_mm / 2.0,
        _ => 1.0,
    };
    let ring_at =
        |h: f64| -> Result<Vec<Polygon>> { shape_polygons(shape, at, font, h.abs() * tan, Some(seg_r)) };
    let (low, high) = (ring_at(lo)?, ring_at(hi)?);
    let mut out = TriMesh::default();
    for (a, b) in low.iter().zip(&high) {
        let top: Vec<V2> = b.vertices().collect();
        if top.len() != a.vertices().count() {
            return Err(taper_error());
        }
        out.append(&build::loft(std::slice::from_ref(a), frame, lo, hi, |_, i| {
            top[i]
        })?);
    }
    Ok(out)
}

pub fn tool_body(
    frame: &FaceFrame,
    shape: &Shape,
    at: &Placement,
    font: Option<&[u8]>,
    spec: &ExtrudeSpec,
) -> Result<TriMesh> {
    let (a, b) = ends(spec)?;
    body(frame, shape, at, font, spec, a, b)
}

/// Where the tool body starts and ends along the face normal, mm from the face.
fn ends(spec: &ExtrudeSpec) -> Result<(f64, f64)> {
    let d = spec.distance_mm;
    if !(d.is_finite() && d.abs() > 1e-6 && d.abs() <= 10_000.0) {
        return Err(Error::invalid(
            "distanceMm",
            "must not be zero (at most 10000 mm)",
        ));
    }
    if !(spec.taper_deg.is_finite() && spec.taper_deg.abs() <= 45.0) {
        return Err(Error::invalid("taperDeg", "between -45 and 45"));
    }
    let sign = if (spec.operation == Operation::Cut) ^ spec.flip ^ (d < 0.0) {
        -1.0
    } else {
        1.0
    };
    let d = d.abs();
    let (mut a, mut b) = match spec.extent {
        Extent::OneSide => (0.0, sign * d),
        Extent::Symmetric => (-d, d),
        Extent::TwoSides => {
            let d2 = spec.distance2_mm;
            if !(d2.is_finite() && d2 > 0.0) {
                return Err(Error::invalid("distance2Mm", "must be above 0"));
            }
            (0.0 - sign * d2, sign * d)
        }
    };
    if a > b {
        std::mem::swap(&mut a, &mut b);
    }
    // joins start a hair inside the body and cuts a hair outside, so the boolean never meets the face; a join
    // keeps that hair only where it lies in the body (see `seated`)
    if spec.extent == Extent::OneSide {
        if a == 0.0 && spec.operation == Operation::Join {
            a = -OVERLAP_MM;
        } else if b == 0.0 && spec.operation == Operation::Cut {
            b = OVERLAP_MM;
        }
    }
    Ok((a, b))
}

fn body(
    frame: &FaceFrame,
    shape: &Shape,
    at: &Placement,
    font: Option<&[u8]>,
    spec: &ExtrudeSpec,
    a: f64,
    b: f64,
) -> Result<TriMesh> {
    let f = frame.checked()?;
    let tan = spec.taper_deg.to_radians().m_tan();
    if tan == 0.0 || a >= 0.0 || b <= 0.0 {
        return piece(shape, at, font, &f, a, b, tan);
    }
    let low = piece(shape, at, font, &f, a, 0.0, tan)?;
    let high = piece(shape, at, font, &f, 0.0, b, tan)?;
    Ok(boolean::boolean(&[low], &[high], BoolOp::Union, &BooleanOptions::default())?.0)
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExtrudeResult {
    pub mesh: TriMesh,
    pub tool: TriMesh,
    pub report: ExtrudeReport,
    /// `mesh` before its flat faces were filled again, when that changed it (`boolean::tidy_kept`)
    pub unfilled: Option<TriMesh>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtrudeReport {
    pub volume_change_mm3: f64,
    pub touches: bool,
    /// why a join or cut does not touch the body, when it does not
    #[serde(skip_serializing_if = "Option::is_none")]
    pub miss: Option<Miss>,
    pub shells: usize,
    pub watertight: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub boolean: Option<BooleanReport>,
}

/// Why a join or cut leaves the body as it was, or adds a body of its own.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(tag = "reason", rename_all = "camelCase")]
pub enum Miss {
    /// the shape is clear of the body, by the smallest distance between them (0 when only part of it floats off)
    #[serde(rename_all = "camelCase")]
    Apart { gap_mm: f64 },
    /// a join that lies inside the body
    Inside,
    /// a cut that meets the body and removes nothing
    Unchanged,
}

/// Copies of the shape on its face, made in one step: a line or a grid along the face's `u` and `v`, a circle
/// about a point of the face, or points of the face, each an offset from the shape. The copies' tools are joined
/// first and changed the body in one boolean.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Pattern {
    #[serde(rename_all = "camelCase")]
    Linear {
        count: usize,
        /// Between neighbors along the face, mm (`u`, `v`).
        step_mm: V2,
        #[serde(default)]
        count2: Option<usize>,
        #[serde(default)]
        step2_mm: Option<V2>,
    },
    #[serde(rename_all = "camelCase")]
    Circular {
        count: usize,
        /// The center on the face, mm (`u`, `v`).
        center: V2,
        /// The sweep, 360 by default (copies spread evenly all round).
        #[serde(default)]
        angle_deg: Option<f64>,
    },
    #[serde(rename_all = "camelCase")]
    Points {
        /// Each copy's offset from the shape on the face, mm (`u`, `v`); the shape itself stays.
        offsets: Vec<V2>,
    },
}

/// Where each copy goes, the shape itself first.
fn pattern_transforms(frame: &FaceFrame, p: &Pattern) -> Result<Vec<Mat4>> {
    let f = frame.checked()?;
    let on = |d: V2| vec3::add(vec3::scale(f.u, d[0]), vec3::scale(f.v, d[1]));
    match p {
        Pattern::Linear {
            count,
            step_mm,
            count2,
            step2_mm,
        } => array::transforms(&ArraySpec::Linear {
            count: *count,
            step: on(*step_mm),
            count2: *count2,
            step2: step2_mm.map(on),
        }),
        Pattern::Circular {
            count,
            center,
            angle_deg,
        } => array::transforms(&ArraySpec::Circular {
            count: *count,
            center: vec3::add(f.origin, on(*center)),
            axis: Some(f.w),
            angle_deg: *angle_deg,
            rotate_copies: Some(true),
        }),
        Pattern::Points { offsets } => {
            if offsets.len() >= array::MAX_COPIES {
                return Err(Error::invalid(
                    "offsets",
                    format!("at most {} copies", array::MAX_COPIES),
                ));
            }
            if !offsets.iter().flatten().all(|c| c.is_finite()) {
                return Err(Error::invalid("offsets", "must be finite"));
            }
            Ok(std::iter::once(xform::IDENTITY)
                .chain(offsets.iter().map(|&d| xform::translation(on(d))))
                .collect())
        }
    }
}

pub fn extrude(
    frame: &FaceFrame,
    shape: &Shape,
    at: &Placement,
    font: Option<&[u8]>,
    spec: &ExtrudeSpec,
    target: Option<&TriMesh>,
) -> Result<ExtrudeResult> {
    extrude_pattern(frame, shape, at, font, spec, target, None)
}

/// [`extrude`], repeated by `pattern` when there is one.
pub fn extrude_pattern(
    frame: &FaceFrame,
    shape: &Shape,
    at: &Placement,
    font: Option<&[u8]>,
    spec: &ExtrudeSpec,
    target: Option<&TriMesh>,
    pattern: Option<&Pattern>,
) -> Result<ExtrudeResult> {
    let stored = target.map(|world| Stored {
        world,
        placed: &xform::IDENTITY,
        own: None,
    });
    extrude_stored(frame, shape, at, font, spec, stored, pattern)
}

/// A target as the part it is stored as keeps it.
#[derive(Clone, Copy)]
pub struct Stored<'a> {
    /// the target placed in the world, where the boolean runs
    pub world: &'a TriMesh,
    /// the transform that places the part: its own frame, where its f32 positions are kept, to the world
    pub placed: &'a Mat4,
    /// the part's mesh in its own frame, as stored (see `onto_stored`); none when the target is not a stored part
    pub own: Option<&'a TriMesh>,
}

/// [`extrude_pattern`] on a target stored as a part.
pub fn extrude_stored(
    frame: &FaceFrame,
    shape: &Shape,
    at: &Placement,
    font: Option<&[u8]>,
    spec: &ExtrudeSpec,
    stored: Option<Stored<'_>>,
    pattern: Option<&Pattern>,
) -> Result<ExtrudeResult> {
    let target = stored.map(|s| s.world);
    let (a, b) = ends(spec)?;
    let mut tool = body(frame, shape, at, font, spec, a, b)?;
    // A cut whose far end lands flush on a face of the body would leave a skin of no thickness there: the
    // kernel keeps the two coincident faces. Such an end goes a hair past the face, as the near end does; an
    // end inside the body (a blind pocket) stays exactly where it was asked.
    if let (Operation::Cut, Some(t)) = (spec.operation, target) {
        let f = frame.checked()?;
        let far = |h: f64| h != 0.0 && h.abs() != OVERLAP_MM && flush(t, &tool, &f, h);
        let (ea, eb) = (far(a), far(b));
        if ea || eb {
            let (a2, b2) = (
                if ea { a - OVERLAP_MM } else { a },
                if eb { b + OVERLAP_MM } else { b },
            );
            tool = body(frame, shape, at, font, spec, a2, b2)?;
        }
    }
    tool = patterned(tool, frame, pattern)?;
    let mut ready = None;
    if let (Operation::Join, Some(s)) = (spec.operation, stored)
        && a == -OVERLAP_MM
    {
        let span = |lo: f64, hi: f64| patterned(body(frame, shape, at, font, spec, lo, hi)?, frame, pattern);
        tool = seated(tool, s.world, s.placed, &frame.checked()?, span, b, &mut ready)?;
    }
    if let (
        Operation::Join,
        Some(Stored {
            placed,
            own: Some(own),
            ..
        }),
    ) = (spec.operation, stored)
    {
        tool = onto_stored(tool, own, placed);
    }
    apply_ready(tool, spec.operation, target, ready)
}

/// `tool` repeated by `pattern` when there is one. Overlapping copies join into one tool, so the body changes once.
fn patterned(tool: TriMesh, frame: &FaceFrame, pattern: Option<&Pattern>) -> Result<TriMesh> {
    let Some(p) = pattern else {
        return Ok(tool);
    };
    let copies: Vec<TriMesh> = pattern_transforms(frame, p)?
        .iter()
        .map(|m| xform::transformed(&tool, m))
        .collect();
    Ok(boolean::boolean(&copies, &[], BoolOp::Union, &BooleanOptions::default())?.0)
}

/// A join's `tool`, which reaches `OVERLAP_MM` behind its face, with that overlap kept only where it is needed. The
/// overlap keeps the boolean off a face of `target` that the start face sits on, so it stays only inside the body
/// there. A start face on no face of the body (in air, or crossing the body) needs none, and where it hangs in air
/// (a cap over a gap to another part) the join starts on its plane, so the gap below it stays exactly as asked.
/// `span` makes the tool between two heights above the face frame `f`, and `b` is the far end. `placed` is the
/// transform of the part the target is stored as (see `stored_rounding`). `ready` gets the target as a solid when it
/// was made here, for the join that follows.
fn seated(
    tool: TriMesh,
    target: &TriMesh,
    placed: &Mat4,
    f: &Frame,
    span: impl Fn(f64, f64) -> Result<TriMesh>,
    b: f64,
    ready: &mut Option<boolean::Solid>,
) -> Result<TriMesh> {
    let opts = BooleanOptions::default();
    let slab = span(-OVERLAP_MM, 0.0)?;
    if !flush(target, &slab, f, 0.0) {
        return span(0.0, b);
    }
    let slab_solid = boolean::Solid::new(&slab)?;
    let target_solid = boolean::Solid::new(target)?;
    let (meet, _) = boolean::boolean_solids(
        &[slab_solid],
        std::slice::from_ref(&target_solid),
        BoolOp::Intersection,
        &opts,
    )?;
    // A target without keys takes the step's next ones each time it is made a solid, so there it is made again.
    let keyed = |f: &faces::Faces| !f.keys.is_empty() && f.keys.len() == f.table.len();
    if !faces::keying() || target.faces.as_ref().is_some_and(keyed) {
        *ready = Some(target_solid);
    }
    // A slab that only touches the body (a join from its bottom face up into it) meets it in sheets of no volume.
    // Joined to the tool they send the boolean to its slow robust engine, so only pieces with volume are kept.
    let whole = slab.volume();
    let mut inside = TriMesh::default();
    for piece in meet.components() {
        if piece.volume() > 1e-6 * whole {
            inside.append(&piece);
        }
    }
    if (whole - inside.volume()).abs() <= 1e-6 * whole {
        return Ok(tool);
    }
    // A start drawn on the true face can miss the stored face by its rounding. A slab short of the body by no more
    // than that lies in it; otherwise the join leaves a gap that storage closes into crossing faces.
    let short = OVERLAP_MM * (whole - inside.volume()) / whole;
    let top = inside
        .positions
        .iter()
        .map(|&p| vec3::dot(f.w, vec3::sub(p, f.origin)))
        .fold(f64::NEG_INFINITY, f64::max);
    let rounding = stored_rounding(placed, f);
    if short <= rounding && top >= -rounding {
        return Ok(tool);
    }
    let above = span(0.0, b)?;
    if inside.triangles.is_empty() {
        return Ok(above);
    }
    Ok(boolean::boolean(&[above], &[inside], BoolOp::Union, &opts)?.0)
}

/// How far f32 storage can move the body's face under the frame `f` along its normal: half an f32 spacing at each of
/// the face's stored coordinates, in the frame of the part it is stored as (`placed` takes that frame to the world).
/// Parts are kept as f32, and rounding moves a coordinate by at most half the spacing there.
fn stored_rounding(placed: &Mat4, f: &Frame) -> f64 {
    let Some(back) = xform::invert(placed) else {
        return 0.0;
    };
    let q = xform::apply(&back, f.origin);
    let n = vec3::normalize(xform::apply_dir(&back, f.w)).unwrap_or(f.w);
    (0..3).map(|i| n[i].abs() * half_f32_spacing(q[i])).sum()
}

/// A join's `tool` with each coordinate that lies within the stored rounding of a flat face of the part `own`, square
/// to an axis of its own frame, moved onto that face. A tool face drawn where a face of the part really is (a side
/// flush with its top, an end on its cap, a start on a face it hangs past) can miss the face's f32 copy by up to half a
/// spacing; left there, the boolean keeps a sliver between the two that storage closes into collapsed or crossing
/// triangles. Only coordinates within half an f32 spacing at the face's stored value move, so a tool off the face by
/// more than storage can explain stays where it was asked. `placed` takes the part's frame to the world.
#[allow(
    clippy::float_cmp,
    reason = "stored coordinates are compared exactly: a face is square to an axis when its corners share one"
)]
fn onto_stored(mut tool: TriMesh, own: &TriMesh, placed: &Mat4) -> TriMesh {
    let Some(back) = xform::invert(placed) else {
        return tool;
    };
    let mut faces: [Vec<f64>; 3] = Default::default();
    for &t in &own.triangles {
        let [a, b, c] = own.corners(t);
        for (i, at) in faces.iter_mut().enumerate() {
            if a[i] == b[i] && b[i] == c[i] {
                at.push(a[i]);
            }
        }
    }
    for at in &mut faces {
        at.sort_by(f64::total_cmp);
        at.dedup();
    }
    for p in &mut tool.positions {
        let mut q = xform::apply(&back, *p);
        let mut moved = false;
        for (i, at) in faces.iter().enumerate() {
            let k = at.partition_point(|&s| s < q[i]);
            let near = [k.checked_sub(1), Some(k)]
                .into_iter()
                .flatten()
                .filter_map(|j| at.get(j).copied())
                .filter(|&s| s != q[i] && (q[i] - s).abs() <= half_f32_spacing(s))
                .min_by(|&s, &r| (q[i] - s).abs().total_cmp(&(q[i] - r).abs()));
            if let Some(s) = near {
                q[i] = s;
                moved = true;
            }
        }
        if moved {
            *p = xform::apply(placed, q);
        }
    }
    tool
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "the f32 a stored coordinate is kept as"
)]
fn half_f32_spacing(v: f64) -> f64 {
    let f = (v.abs() as f32).max(f32::MIN_POSITIVE);
    (f64::from(f32::from_bits(f.to_bits() + 1)) - f64::from(f)) / 2.0
}

/// True when the end cap of `tool` at height `h` above the face frame `f` lies on a face of `target`: some
/// triangle of the target in that plane holds a point of the cap.
pub(crate) fn flush(target: &TriMesh, tool: &TriMesh, f: &Frame, h: f64) -> bool {
    const TOL: f64 = 1e-5;
    let height = |p: V3| vec3::dot(f.w, vec3::sub(p, f.origin)) - h;
    let flat = |tri: [u32; 3], m: &TriMesh| m.corners(tri).iter().all(|&p| height(p).abs() < TOL);
    let local = |p: V3| {
        let q = vec3::sub(p, f.origin);
        [vec3::dot(q, f.u), vec3::dot(q, f.v)]
    };
    let caps: Vec<V2> = tool
        .triangles
        .iter()
        .filter(|&&t| flat(t, tool))
        .map(|&t| {
            let c = tool.corners(t);
            local(vec3::scale(vec3::add(vec3::add(c[0], c[1]), c[2]), 1.0 / 3.0))
        })
        .collect();
    if caps.is_empty() {
        return false;
    }
    target.triangles.iter().filter(|&&t| flat(t, target)).any(|&t| {
        let [a, b, c] = target.corners(t).map(local);
        caps.iter().any(|&p| in_triangle(p, a, b, c))
    })
}

/// True when `p` is inside the triangle `a b c` or on its edges, in either winding.
fn in_triangle(p: V2, a: V2, b: V2, c: V2) -> bool {
    let side = |o: V2, q: V2| (q[0] - o[0]) * (p[1] - o[1]) - (q[1] - o[1]) * (p[0] - o[0]);
    let (d1, d2, d3) = (side(a, b), side(b, c), side(c, a));
    let eps = 1e-12;
    !((d1 < -eps || d2 < -eps || d3 < -eps) && (d1 > eps || d2 > eps || d3 > eps))
}

pub fn apply(tool: TriMesh, operation: Operation, target: Option<&TriMesh>) -> Result<ExtrudeResult> {
    apply_ready(tool, operation, target, None)
}

/// [`apply`] with the target as a solid when there is one already (see `seated`).
fn apply_ready(
    tool: TriMesh,
    operation: Operation,
    target: Option<&TriMesh>,
    ready: Option<boolean::Solid>,
) -> Result<ExtrudeResult> {
    let opts = BooleanOptions::default();
    match (operation, target) {
        (Operation::New, _) => {
            let (mesh, mut r) = boolean::boolean(std::slice::from_ref(&tool), &[], BoolOp::Union, &opts)?;
            let (mesh, unfilled) = boolean::tidy_kept(mesh, &mut r);
            Ok(ExtrudeResult {
                report: ExtrudeReport {
                    volume_change_mm3: r.volume_mm3,
                    touches: true,
                    miss: None,
                    shells: r.shells,
                    watertight: r.watertight,
                    boolean: None,
                },
                mesh,
                tool,
                unfilled,
            })
        }
        (_, None) => Err(Error::invalid("target", "join and cut need the body to change")),
        (op, Some(t)) => {
            let before = match ready {
                Some(s) => s,
                None => boolean::Solid::new(t)?,
            };
            let tool_solid = boolean::Solid::new(&tool)?;
            let v0 = before.volume();
            let shells0 = outer_shells(&before.to_mesh());
            let bop = if op == Operation::Join {
                BoolOp::Union
            } else {
                BoolOp::Difference
            };
            let (mesh, mut r) = boolean::boolean_solids(&[before], &[tool_solid], bop, &opts)?;
            let (mesh, unfilled) = boolean::tidy_kept(mesh, &mut r);
            if op == Operation::Cut && r.empty {
                return Err(Error::geometry("extrude", "the cut removes the whole body"));
            }
            let dv = r.volume_mm3 - v0;
            let changed = dv.abs() > 1e-9 * v0.abs().max(1.0);
            // a join that adds a body of its own touches nothing; one that closes a hollow (a hook over
            // an open stem, a lid on a cup) adds only an inner shell, so the outer shells are counted
            let touches = changed && (op != Operation::Join || outer_shells(&mesh) <= shells0);
            let miss = (!touches).then(|| miss(&tool, t, op, changed));
            Ok(ExtrudeResult {
                report: ExtrudeReport {
                    volume_change_mm3: dv,
                    touches,
                    miss,
                    shells: r.shells,
                    watertight: r.watertight,
                    boolean: Some(r),
                },
                mesh,
                tool,
                unfilled,
            })
        }
    }
}

/// Why a join or cut of `tool` does not touch `target`: a join that changed nothing lies inside it, one that added a
/// body of its own is apart, and a cut that changed nothing is apart unless it meets the body.
fn miss(tool: &TriMesh, target: &TriMesh, op: Operation, changed: bool) -> Miss {
    if op == Operation::Join && !changed {
        return Miss::Inside;
    }
    let gap_mm = crate::fit::gap_mm(tool, target);
    if changed || gap_mm > 1e-6 {
        Miss::Apart { gap_mm }
    } else {
        Miss::Unchanged
    }
}

/// The closed shells of `m` that face outward: its separate bodies, without the inner walls of hollows
/// sealed inside them.
fn outer_shells(m: &TriMesh) -> usize {
    m.components().iter().filter(|c| c.volume() > 0.0).count()
}

#[cfg(test)]
#[allow(clippy::float_cmp, reason = "frames of axis-aligned faces are exact")]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::cast_possible_truncation, reason = "parts are stored as f32")]
    fn a_tool_coordinate_moves_onto_a_stored_face_only_within_its_rounding() {
        let f = |v: f64| f64::from(v as f32);
        let own = build::box_mesh([0.0; 3], [f(18.4), 10.0, 10.0]);
        let s = own.positions.iter().map(|p| p[0]).fold(0.0, f64::max);
        let spacing = 2.0 * half_f32_spacing(s);
        let placed = xform::translation([100.3, -40.7, 3.3]);
        let near = [s + 0.4 * spacing, 5.0, 5.0];
        let far = [s + 0.6 * spacing, 6.0, 5.0];
        let inside = [s - 0.4 * spacing, 7.0, 5.0];
        let tool = TriMesh::new(
            [near, far, inside].map(|p| xform::apply(&placed, p)).to_vec(),
            vec![[0, 1, 2]],
        );
        let moved = onto_stored(tool.clone(), &own, &placed);
        assert_eq!(moved.positions[0], xform::apply(&placed, [s, 5.0, 5.0]));
        assert_eq!(moved.positions[1], tool.positions[1]);
        assert_eq!(moved.positions[2], xform::apply(&placed, [s, 7.0, 5.0]));
    }

    fn top_pick(m: &TriMesh) -> FacePick {
        let t = m
            .triangles
            .iter()
            .position(|&t| vec3::normalize(m.normal(t)).unwrap()[2] > 0.99)
            .unwrap();
        let t = u32::try_from(t).unwrap();
        let c = m.corners(m.triangles[t as usize]);
        let at = vec3::scale(vec3::add(vec3::add(c[0], c[1]), c[2]), 1.0 / 3.0);
        pick_face(m, t, at).unwrap()
    }

    #[test]
    fn a_cylinder_side_is_curved_not_a_flat_facet() {
        // as the app adds one: 48 sides, no face ids
        let mut m = build::cylinder(&Frame::WORLD, 10.0, 0.0, 20.0, 48);
        m.faces = None;
        let side = m
            .triangles
            .iter()
            .position(|&t| vec3::normalize(m.normal(t)).unwrap()[2].abs() < 0.01)
            .unwrap();
        let c = m.corners(m.triangles[side]);
        let at = vec3::scale(vec3::add(vec3::add(c[0], c[1]), c[2]), 1.0 / 3.0);
        let err = pick_face(&m, u32::try_from(side).unwrap(), at).unwrap_err();
        assert!(err.to_string().contains("pick a flat face"), "{err}");
        // its top is still a face
        assert!((top_pick(&m).area_mm2 - PI * 100.0).abs() < 0.03 * PI * 100.0);
    }

    fn plate_cut(pattern: Option<&Pattern>, seed: V2) -> Result<ExtrudeResult> {
        let m = build::box_mesh([0.0; 3], [60.0, 40.0, 5.0]);
        let p = top_pick(&m);
        let spec = ExtrudeSpec {
            distance_mm: 5.0,
            operation: Operation::Cut,
            ..ExtrudeSpec::default()
        };
        let at = Placement {
            center: seed,
            rotation_deg: 0.0,
        };
        extrude_pattern(
            &p.frame,
            &Shape::Circle { diameter_mm: 4.0 },
            &at,
            None,
            &spec,
            Some(&m),
            pattern,
        )
    }

    #[test]
    fn a_pattern_cuts_every_copy_in_one_step() {
        let one = 12_000.0 - plate_cut(None, [-20.0, -10.0]).unwrap().mesh.volume();
        assert!(one > 60.0 && one < 63.0, "{one}");
        let removed = |r: ExtrudeResult| {
            assert!(r.report.watertight && r.report.shells == 1);
            12_000.0 - r.mesh.volume()
        };
        // A 3 by 2 grid along the face.
        let grid = Pattern::Linear {
            count: 3,
            step_mm: [20.0, 0.0],
            count2: Some(2),
            step2_mm: Some([0.0, 20.0]),
        };
        assert!((removed(plate_cut(Some(&grid), [-20.0, -10.0]).unwrap()) - 6.0 * one).abs() < 1e-6);
        // Six round a point of the face.
        let ring = Pattern::Circular {
            count: 6,
            center: [0.0, 0.0],
            angle_deg: None,
        };
        assert!((removed(plate_cut(Some(&ring), [12.0, 0.0]).unwrap()) - 6.0 * one).abs() < 1e-3);
        // The seed and each point.
        let points = Pattern::Points {
            offsets: vec![[10.0, 0.0], [0.0, 10.0]],
        };
        assert!((removed(plate_cut(Some(&points), [-20.0, -10.0]).unwrap()) - 3.0 * one).abs() < 1e-6);
    }

    #[test]
    fn a_join_keeps_the_keys_it_gives_when_its_target_is_made_a_solid_once() {
        let bare = build::box_mesh([0.0; 3], [60.0, 40.0, 5.0]);
        let mut keyed = bare.clone();
        faces::with_key_salt(Some(1), || faces::base_keys(&mut keyed));
        let p = top_pick(&bare);
        let spec = ExtrudeSpec {
            distance_mm: 4.0,
            operation: Operation::Join,
            ..ExtrudeSpec::default()
        };
        let boss = Shape::Circle { diameter_mm: 10.0 };
        for (m, salt, kept) in [
            (&bare, None, true),
            (&bare, Some(2), false),
            (&keyed, None, true),
            (&keyed, Some(2), true),
        ] {
            let once = faces::with_key_salt(salt, || {
                extrude(&p.frame, &boss, &Placement::default(), None, &spec, Some(m)).unwrap()
            });
            // the same steps with the target made a solid for each of the two booleans
            let twice = faces::with_key_salt(salt, || {
                let (a, b) = ends(&spec).unwrap();
                let span = |lo, hi| body(&p.frame, &boss, &Placement::default(), None, &spec, lo, hi);
                let f = p.frame.checked().unwrap();
                let mut ready = None;
                let tool = seated(span(a, b).unwrap(), m, &xform::IDENTITY, &f, span, b, &mut ready).unwrap();
                assert_eq!(ready.is_some(), kept);
                apply(tool, spec.operation, Some(m)).unwrap()
            });
            assert_eq!(once.mesh, twice.mesh);
            assert!(once.mesh.faces.is_some());
        }
    }

    #[test]
    fn overlapping_copies_join_as_one_body_and_too_many_are_refused() {
        let m = build::box_mesh([0.0; 3], [60.0, 40.0, 5.0]);
        let p = top_pick(&m);
        let spec = ExtrudeSpec {
            distance_mm: 4.0,
            operation: Operation::Join,
            ..ExtrudeSpec::default()
        };
        let boss = Shape::Circle { diameter_mm: 10.0 };
        let row = Pattern::Linear {
            count: 3,
            step_mm: [5.0, 0.0],
            count2: None,
            step2_mm: None,
        };
        let r = extrude_pattern(
            &p.frame,
            &boss,
            &Placement::default(),
            None,
            &spec,
            Some(&m),
            Some(&row),
        )
        .unwrap();
        assert!(r.report.watertight && r.report.shells == 1 && r.report.touches);
        let added = r.mesh.volume() - 12_000.0;
        let single = std::f64::consts::PI * 25.0 * 4.0;
        assert!(added > 1.5 * single && added < 3.0 * single, "{added}");
        let many = Pattern::Linear {
            count: 100,
            step_mm: [0.5, 0.0],
            count2: Some(30),
            step2_mm: Some([0.0, 0.5]),
        };
        let e = extrude_pattern(
            &p.frame,
            &boss,
            &Placement::default(),
            None,
            &spec,
            Some(&m),
            Some(&many),
        )
        .unwrap_err();
        assert!(e.to_string().contains("copies"), "{e}");
    }

    #[test]
    fn pick_top_face_frame_and_outline() {
        let m = build::box_mesh([0.0; 3], [40.0, 20.0, 5.0]);
        let p = top_pick(&m);
        assert!(vec3::len(vec3::sub(p.frame.origin, [20.0, 10.0, 5.0])) < 1e-9);
        assert_eq!(p.frame.u, [1.0, 0.0, 0.0]);
        assert!((p.area_mm2 - 800.0).abs() < 1e-9);
        assert_eq!(p.outline.len(), 1);
        assert!((p.outline[0].area() - 800.0).abs() < 1e-9);
        assert!((p.min[0] + 20.0).abs() < 1e-9 && (p.max[1] - 10.0).abs() < 1e-9);
        let side = m
            .triangles
            .iter()
            .position(|&t| vec3::normalize(m.normal(t)).unwrap()[0] > 0.99)
            .map(|i| u32::try_from(i).unwrap())
            .unwrap();
        let s = pick_face(&m, side, [40.0, 10.0, 2.0]).unwrap();
        assert!(s.frame.v[2] > 0.999 && s.frame.u[2].abs() < 1e-12);
    }

    /// Area of the triangles of `m` that lie in the plane z = `z` and face `up` or down.
    fn area_at(m: &TriMesh, z: f64, up: bool) -> f64 {
        m.triangles
            .iter()
            .map(|&t| m.corners(t))
            .filter(|c| c.iter().all(|p| (p[2] - z).abs() < 1e-9))
            .map(|c| vec3::tri_normal(c[0], c[1], c[2]))
            .filter(|n| (n[2] > 0.0) == up)
            .map(|n| vec3::len(n) * 0.5)
            .sum()
    }

    fn cut_circle(depth: f64) -> ExtrudeResult {
        let m = build::box_mesh([0.0; 3], [40.0, 20.0, 5.0]);
        let p = top_pick(&m);
        let spec = ExtrudeSpec {
            distance_mm: depth,
            operation: Operation::Cut,
            ..ExtrudeSpec::default()
        };
        let at = Placement {
            center: [-10.0, 0.0],
            rotation_deg: 0.0,
        };
        extrude(
            &p.frame,
            &Shape::Circle { diameter_mm: 6.0 },
            &at,
            None,
            &spec,
            Some(&m),
        )
        .unwrap()
    }

    #[test]
    fn a_cut_as_deep_as_the_body_opens_the_far_side() {
        let r = cut_circle(5.0);
        let hole = -r.report.volume_change_mm3 / 5.0;
        assert!((hole - PI * 9.0).abs() < 0.02 * PI * 9.0, "{hole}");
        assert!(r.report.watertight);
        // No zero-thickness skin over the far end: the bottom loses the hole's area and nothing faces up there.
        assert!(
            (area_at(&r.mesh, 0.0, false) - (800.0 - hole)).abs() < 1e-6,
            "{}",
            area_at(&r.mesh, 0.0, false)
        );
        assert!(
            area_at(&r.mesh, 0.0, true) < 1e-9,
            "{}",
            area_at(&r.mesh, 0.0, true)
        );
    }

    #[test]
    fn a_blind_pocket_keeps_its_exact_depth() {
        let r = cut_circle(3.0);
        let floor = area_at(&r.mesh, 2.0, true);
        assert!(floor > 0.9 * PI * 9.0, "{floor}");
        assert!(
            (-r.report.volume_change_mm3 - floor * 3.0).abs() < 1e-6,
            "{:?}",
            r.report
        );
        assert!((area_at(&r.mesh, 0.0, false) - 800.0).abs() < 1e-9);
    }

    #[test]
    fn a_circle_cut_through_a_block_leaves_a_round_hole_face() {
        use crate::faces::Surface;
        let m = build::box_mesh([0.0; 3], [40.0, 20.0, 5.0]);
        let p = top_pick(&m);
        // Deeper than the block: a cut that ends flush with the far side leaves a zero-thickness skin there.
        let spec = ExtrudeSpec {
            distance_mm: 6.0,
            operation: Operation::Cut,
            ..ExtrudeSpec::default()
        };
        let at = Placement {
            center: [-10.0, 0.0],
            rotation_deg: 0.0,
        };
        let r = extrude(
            &p.frame,
            &Shape::Circle { diameter_mm: 6.0 },
            &at,
            None,
            &spec,
            Some(&m),
        )
        .unwrap();
        // Six sides of the block and the wall of the hole.
        assert_eq!(crate::faces::check::faces_agree(&r.mesh), 7);
        let f = r.mesh.faces.unwrap();
        let walls: Vec<_> = f
            .table
            .iter()
            .filter(|s| matches!(s, Surface::Cylinder { .. }))
            .collect();
        assert_eq!(walls.len(), 1);
        let Surface::Cylinder { origin, axis, radius } = *walls[0] else {
            unreachable!()
        };
        assert!(
            (radius - 3.0).abs() < 1e-6 && axis[2].abs() > 0.999_999,
            "{:?}",
            walls[0]
        );
        assert!(
            (origin[0] - 10.0).abs() < 1e-6 && (origin[1] - 10.0).abs() < 1e-6,
            "{origin:?}"
        );
    }

    #[test]
    fn join_cut_and_new() {
        let m = build::box_mesh([0.0; 3], [40.0, 20.0, 5.0]);
        let p = top_pick(&m);
        let circle = Shape::Circle { diameter_mm: 6.0 };
        let at = Placement {
            center: [-10.0, 0.0],
            rotation_deg: 0.0,
        };
        let spec = ExtrudeSpec {
            distance_mm: 3.0,
            operation: Operation::Join,
            ..ExtrudeSpec::default()
        };
        let r = extrude(&p.frame, &circle, &at, None, &spec, Some(&m)).unwrap();
        let boss = PI * 9.0 * 3.0;
        assert!(r.report.touches && r.report.shells == 1 && r.report.watertight);
        assert!(
            (r.report.volume_change_mm3 - boss).abs() < 0.01 * boss,
            "{:?}",
            r.report
        );
        let hole = ExtrudeSpec {
            distance_mm: 2.0,
            operation: Operation::Cut,
            ..ExtrudeSpec::default()
        };
        let slot = Shape::Slot {
            length_mm: 12.0,
            width_mm: 4.0,
        };
        let r = extrude(
            &p.frame,
            &slot,
            &Placement {
                center: [8.0, 0.0],
                rotation_deg: 90.0,
            },
            None,
            &hole,
            Some(&m),
        )
        .unwrap();
        let area = 8.0 * 4.0 + PI * 4.0;
        assert!(
            (r.report.volume_change_mm3 + area * 2.0).abs() < 0.01 * area * 2.0,
            "{:?}",
            r.report
        );
        let b = r.mesh.bounds().unwrap();
        assert!((b.max[2] - 5.0).abs() < 1e-9);
        let all = ExtrudeSpec {
            distance_mm: 10.0,
            operation: Operation::Cut,
            ..ExtrudeSpec::default()
        };
        let big = Shape::Rectangle {
            width_mm: 50.0,
            height_mm: 30.0,
            corner_radius_mm: 0.0,
            front_radius_mm: None,
            back_radius_mm: None,
        };
        assert!(extrude(&p.frame, &big, &Placement::default(), None, &all, Some(&m)).is_err());
        let far = extrude(
            &p.frame,
            &circle,
            &Placement {
                center: [100.0, 0.0],
                rotation_deg: 0.0,
            },
            None,
            &spec,
            Some(&m),
        )
        .unwrap();
        assert!(!far.report.touches);
        assert!(
            matches!(far.report.miss, Some(Miss::Apart { gap_mm }) if gap_mm > 50.0),
            "{:?}",
            far.report.miss
        );
        let hex = Shape::Polygon {
            sides: 6,
            diameter_mm: 10.0,
            fit: PolygonFit::Circumscribed,
        };
        let r = extrude(
            &FaceFrame::bed([0.0, 0.0]),
            &hex,
            &Placement::default(),
            None,
            &ExtrudeSpec::default(),
            None,
        )
        .unwrap();
        let area = 6.0 * 25.0 * (PI / 6.0).m_tan();
        assert!((r.mesh.volume() - area * 5.0).abs() < 1e-6, "{}", r.mesh.volume());
        let b = r.mesh.bounds().unwrap();
        assert!((b.max[1] - b.min[1] - 10.0).abs() < 1e-9);
    }

    #[test]
    fn a_join_that_seals_a_hollow_touches_the_body() {
        // an open-top cup with 2 mm walls, then a lid that sits 1 mm into its rim and closes the hollow
        let outer = build::box_mesh([0.0; 3], [30.0, 30.0, 20.0]);
        let cup = apply(
            build::box_mesh([2.0, 2.0, 2.0], [28.0, 28.0, 25.0]),
            Operation::Cut,
            Some(&outer),
        )
        .unwrap();
        assert!(cup.report.touches && cup.report.shells == 1, "{:?}", cup.report);
        let lid = apply(
            build::box_mesh([0.0, 0.0, 19.0], [30.0, 30.0, 22.0]),
            Operation::Join,
            Some(&cup.mesh),
        )
        .unwrap();
        // the sealed hollow is a second, inward-facing shell; the lid still joined the one body
        assert_eq!(lid.report.shells, 2, "{:?}", lid.report);
        assert!(
            lid.report.touches && lid.report.miss.is_none(),
            "{:?}",
            lid.report
        );
        // a lid off to the side is still a body of its own
        let apart = apply(
            build::box_mesh([40.0, 0.0, 0.0], [50.0, 10.0, 3.0]),
            Operation::Join,
            Some(&cup.mesh),
        )
        .unwrap();
        assert!(!apart.report.touches, "{:?}", apart.report);
        assert!(
            matches!(apart.report.miss, Some(Miss::Apart { gap_mm }) if (gap_mm - 10.0).abs() < 1e-9),
            "{:?}",
            apart.report
        );
    }

    #[test]
    fn a_join_that_stops_short_of_the_body_says_how_far() {
        // a pin placed on a plate's old top, 4 mm up, after the plate was made 2.8 mm thick
        let plate = build::box_mesh([0.0; 3], [120.0, 75.0, 2.8]);
        let at = Frame::from_normal([30.0, 37.5, 4.0], [0.0, 0.0, 1.0], None).unwrap();
        let pin = apply(
            build::cylinder(&at, 2.5, 0.0, 10.0, 48),
            Operation::Join,
            Some(&plate),
        )
        .unwrap();
        assert!(!pin.report.touches, "{:?}", pin.report);
        assert!(
            matches!(pin.report.miss, Some(Miss::Apart { gap_mm }) if (gap_mm - 1.2).abs() < 1e-9),
            "{:?}",
            pin.report.miss
        );
        let sent = serde_json::to_value(&pin.report).unwrap();
        assert_eq!(sent["miss"]["reason"], "apart", "{sent}");
        assert!(
            (sent["miss"]["gapMm"].as_f64().unwrap() - 1.2).abs() < 1e-9,
            "{sent}"
        );
        // an arm started at the face of a back plate 5 mm thick, after the plate was made 3.5 mm thick
        let back = build::box_mesh([-12.5, 0.0, 0.0], [12.5, 3.5, 70.0]);
        let at = Frame::from_normal([0.0, 5.0, 40.0], [0.0, 1.0, 0.0], None).unwrap();
        let arm = apply(
            build::cylinder(&at, 6.0, 0.0, 45.0, 48),
            Operation::Join,
            Some(&back),
        )
        .unwrap();
        assert!(
            matches!(arm.report.miss, Some(Miss::Apart { gap_mm }) if (gap_mm - 1.5).abs() < 1e-9),
            "{:?}",
            arm.report.miss
        );
        // the same arm on the plate as it was touches it
        let back = build::box_mesh([-12.5, 0.0, 0.0], [12.5, 5.0, 70.0]);
        let arm = apply(
            build::cylinder(&at, 6.0, 0.0, 45.0, 48),
            Operation::Join,
            Some(&back),
        )
        .unwrap();
        assert!(
            arm.report.touches && arm.report.miss.is_none(),
            "{:?}",
            arm.report
        );
        // a cut that stops short is apart by its gap as well
        let above = Frame::from_normal([30.0, 37.5, 4.0], [0.0, 0.0, 1.0], None).unwrap();
        let short = apply(
            build::cylinder(&above, 2.0, 0.0, 10.0, 48),
            Operation::Cut,
            Some(&plate),
        )
        .unwrap();
        assert!(
            matches!(short.report.miss, Some(Miss::Apart { gap_mm }) if (gap_mm - 1.2).abs() < 1e-9),
            "{:?}",
            short.report
        );
    }

    #[test]
    fn reversed_cut_and_join_change_nothing() {
        let m = build::box_mesh([0.0; 3], [40.0, 20.0, 5.0]);
        let p = top_pick(&m);
        let circle = Shape::Circle { diameter_mm: 6.0 };
        let at = Placement {
            center: [-10.0, 0.0],
            rotation_deg: 0.0,
        };
        let spec = ExtrudeSpec {
            distance_mm: 3.0,
            operation: Operation::Join,
            ..ExtrudeSpec::default()
        };
        let hole = ExtrudeSpec {
            distance_mm: 2.0,
            operation: Operation::Cut,
            ..ExtrudeSpec::default()
        };
        let out = extrude(
            &p.frame,
            &circle,
            &at,
            None,
            &ExtrudeSpec { flip: true, ..hole },
            Some(&m),
        )
        .unwrap();
        assert!(!out.report.touches, "{:?}", out.report);
        // the flipped cut stands on the top face: it meets the body and removes nothing
        assert_eq!(out.report.miss, Some(Miss::Unchanged), "{:?}", out.report);
        assert!(out.report.volume_change_mm3.abs() < 1e-6, "{:?}", out.report);
        let inside = extrude(
            &p.frame,
            &circle,
            &at,
            None,
            &ExtrudeSpec { flip: true, ..spec },
            Some(&m),
        )
        .unwrap();
        assert!(!inside.report.touches, "{:?}", inside.report);
        assert_eq!(inside.report.miss, Some(Miss::Inside), "{:?}", inside.report);
        assert!(
            inside.report.volume_change_mm3.abs() < 1e-6,
            "{:?}",
            inside.report
        );
    }

    #[test]
    fn a_rectangle_rounds_one_end_or_both() {
        let frame = FaceFrame::bed([0.0, 0.0]);
        let spec = ExtrudeSpec {
            distance_mm: 2.0,
            ..ExtrudeSpec::default()
        };
        let rect = |corner: f64, front: Option<f64>, back: Option<f64>| Shape::Rectangle {
            width_mm: 20.0,
            height_mm: 10.0,
            corner_radius_mm: corner,
            front_radius_mm: front,
            back_radius_mm: back,
        };
        let made = |s: &Shape| extrude(&frame, s, &Placement::default(), None, &spec, None);
        // a round of r takes (1 - pi / 4) r^2 from each corner it rounds
        let cut = |r: f64| (1.0 - PI / 4.0) * r * r;
        for (shape, area) in [
            (rect(0.0, Some(5.0), None), 200.0 - 2.0 * cut(5.0)),
            (rect(0.0, None, Some(3.0)), 200.0 - 2.0 * cut(3.0)),
            (
                rect(1.0, Some(5.0), None),
                200.0 - 2.0 * cut(5.0) - 2.0 * cut(1.0),
            ),
            (rect(0.0, Some(5.0), Some(5.0)), 200.0 - 4.0 * cut(5.0)),
        ] {
            let r = made(&shape).unwrap();
            assert!(
                r.report.watertight && r.report.shells == 1,
                "{shape:?}: {:?}",
                r.report
            );
            let v = r.mesh.volume();
            assert!(
                (v - 2.0 * area).abs() < 0.01 * 2.0 * area,
                "{shape:?}: {v} against {}",
                2.0 * area
            );
            let b = r.mesh.bounds().unwrap();
            assert!(
                (b.max[0] - 10.0).abs() < 1e-9
                    && (b.min[0] + 10.0).abs() < 1e-9
                    && (b.max[1] - 5.0).abs() < 1e-9
            );
        }
        // at half the height the front end is a half circle: its tip is the one point at y 0 on x 10
        let half = made(&rect(0.0, Some(5.0), None)).unwrap();
        let tip: Vec<_> = half
            .mesh
            .positions
            .iter()
            .filter(|p| p[2].abs() < 1e-9 && (p[0] - 10.0).abs() < 1e-9)
            .collect();
        assert!(tip.len() == 1 && tip[0][1].abs() < 1e-9, "{tip:?}");
        // past half the height, or two ends past the width, is refused by name
        let refused = |s: Shape, what: &str| {
            let e = made(&s).unwrap_err().to_string();
            assert!(e.contains(what), "{e}");
        };
        refused(rect(0.0, Some(5.01), None), "frontRadiusMm");
        refused(rect(0.0, None, Some(-1.0)), "backRadiusMm");
        refused(
            Shape::Rectangle {
                width_mm: 8.0,
                height_mm: 10.0,
                corner_radius_mm: 0.0,
                front_radius_mm: Some(5.0),
                back_radius_mm: Some(5.0),
            },
            "at most the width",
        );
        // a taper keeps both rounds inside the smaller top
        let taper = ExtrudeSpec {
            distance_mm: 2.0,
            taper_deg: 10.0,
            ..ExtrudeSpec::default()
        };
        let t = extrude(
            &frame,
            &rect(0.0, Some(5.0), Some(2.0)),
            &Placement::default(),
            None,
            &taper,
            None,
        )
        .unwrap();
        assert!(t.report.watertight, "{:?}", t.report);
    }

    #[test]
    fn taper_text_and_rounded_rect() {
        let frame = FaceFrame::bed([0.0, 0.0]);
        let rr = Shape::Rectangle {
            width_mm: 20.0,
            height_mm: 10.0,
            corner_radius_mm: 2.0,
            front_radius_mm: None,
            back_radius_mm: None,
        };
        let taper = ExtrudeSpec {
            distance_mm: 4.0,
            taper_deg: 10.0,
            ..ExtrudeSpec::default()
        };
        let r = extrude(&frame, &rr, &Placement::default(), None, &taper, None).unwrap();
        assert!(r.report.watertight);
        let t = 4.0 * 10f64.to_radians().m_tan();
        let b = r.mesh.bounds().unwrap();
        assert!((b.max[0] - 10.0).abs() < 1e-9);
        let top_x = r
            .mesh
            .positions
            .iter()
            .filter(|p| (p[2] - 4.0).abs() < 1e-9)
            .map(|p| p[0])
            .fold(f64::MIN, f64::max);
        assert!((top_x - (10.0 - t)).abs() < 1e-9);
        let sym = ExtrudeSpec {
            extent: Extent::Symmetric,
            ..taper
        };
        let r = extrude(
            &frame,
            &Shape::Circle { diameter_mm: 8.0 },
            &Placement::default(),
            None,
            &sym,
            None,
        )
        .unwrap();
        assert!(r.report.watertight && r.report.shells == 1);
        let text = Shape::Text {
            text: "SX 42".into(),
            size_mm: 8.0,
            letter_spacing_mm: 0.0,
            line_spacing: None,
            align: outline::Align::Center,
        };
        let r = extrude(
            &frame,
            &text,
            &Placement::default(),
            None,
            &ExtrudeSpec {
                distance_mm: 1.5,
                ..ExtrudeSpec::default()
            },
            None,
        )
        .unwrap();
        assert!(r.report.watertight && r.report.shells >= 4);
        assert!(extrude(&frame, &text, &Placement::default(), None, &taper, None).is_err());
        assert!(
            extrude(
                &frame,
                &rr,
                &Placement::default(),
                None,
                &ExtrudeSpec {
                    distance_mm: 0.0,
                    ..ExtrudeSpec::default()
                },
                None
            )
            .is_err()
        );
        let steep = ExtrudeSpec {
            distance_mm: 40.0,
            taper_deg: 30.0,
            ..ExtrudeSpec::default()
        };
        assert!(extrude(&frame, &rr, &Placement::default(), None, &steep, None).is_err());
    }

    #[test]
    fn svg_outline_on_a_face() {
        let art = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
            <path fill-rule="evenodd" d="M0 0H100V100H0Z M20 20V80H80V20Z"/>
            <circle cx="50" cy="50" r="10" fill="#ff0000"/></svg>"##;
        let shape = Shape::Svg {
            svg: art.to_owned(),
            width_mm: 20.0,
            tolerance_mm: None,
        };
        let at = Placement {
            center: [0.0, 0.0],
            rotation_deg: 0.0,
        };
        let polys = profile(&shape, &at, None).unwrap();
        assert_eq!(polys.len(), 2, "{polys:?}");
        let (lo, hi) =
            polys
                .iter()
                .flat_map(|p| p.outer.iter())
                .fold(([f64::MAX; 2], [f64::MIN; 2]), |(lo, hi), p| {
                    (
                        [lo[0].min(p[0]), lo[1].min(p[1])],
                        [hi[0].max(p[0]), hi[1].max(p[1])],
                    )
                });
        assert!((hi[0] - lo[0] - 20.0).abs() < 1e-6 && (lo[0] + 10.0).abs() < 1e-6);
        let area: f64 = polys.iter().map(Polygon::area).sum();
        let expect = 400.0 - 144.0 + PI * 4.0;
        assert!((area - expect).abs() < 0.25, "{area}");
        let m = build::box_mesh([0.0; 3], [40.0, 40.0, 5.0]);
        let p = top_pick(&m);
        let cut = ExtrudeSpec {
            distance_mm: 1.0,
            operation: Operation::Cut,
            ..ExtrudeSpec::default()
        };
        let r = extrude(&p.frame, &shape, &at, None, &cut, Some(&m)).unwrap();
        assert!(r.report.watertight && r.report.shells == 1);
        assert!((r.report.volume_change_mm3 + area).abs() < 1e-3, "{:?}", r.report);
        let raised = ExtrudeSpec {
            distance_mm: 1.0,
            operation: Operation::Join,
            taper_deg: 20.0,
            ..ExtrudeSpec::default()
        };
        let r = extrude(&p.frame, &shape, &at, None, &raised, Some(&m)).unwrap();
        assert!(r.report.watertight && r.report.volume_change_mm3 < expect);
        let empty = Shape::Svg {
            svg: "<svg/>".to_owned(),
            width_mm: 10.0,
            tolerance_mm: None,
        };
        assert!(profile(&empty, &at, None).is_err());
        let zero = Shape::Svg {
            svg: art.to_owned(),
            width_mm: 0.0,
            tolerance_mm: None,
        };
        assert!(
            profile(&zero, &at, None)
                .unwrap_err()
                .to_string()
                .contains("widthMm")
        );
    }

    #[test]
    fn a_join_starts_on_its_plane_where_it_hangs_in_air() {
        // a 4 mm pin to z 10 and a 12 mm cap joined to its top, 2 mm tall, over a rotor whose top is 0.4 mm below
        let pin = build::box_mesh([-2.0, -2.0, 0.0], [2.0, 2.0, 10.0]);
        let cap = Shape::Rectangle {
            width_mm: 12.0,
            height_mm: 12.0,
            corner_radius_mm: 0.0,
            front_radius_mm: None,
            back_radius_mm: None,
        };
        let join = ExtrudeSpec {
            distance_mm: 2.0,
            operation: Operation::Join,
            ..ExtrudeSpec::default()
        };
        let top = FaceFrame::for_normal([0.0, 0.0, 10.0], [0.0, 0.0, 1.0]).unwrap();
        let r = extrude(&top, &cap, &Placement::default(), None, &join, Some(&pin)).unwrap();
        assert!(
            r.report.touches && r.report.watertight && r.report.shells == 1,
            "{:?}",
            r.report
        );
        assert!(
            (r.report.volume_change_mm3 - 288.0).abs() < 1e-6,
            "{:?}",
            r.report
        );
        // the cap's underside past the pin is at z 10, so the 0.4 mm gap to the rotor stays 0.4 mm
        let rotor = build::box_mesh([3.0, -6.0, 6.0], [6.0, 6.0, 9.6]);
        assert!((crate::fit::gap_mm(&r.mesh, &rotor) - 0.4).abs() < 1e-9);
        let low = r
            .mesh
            .positions
            .iter()
            .filter(|p| p[0].abs() > 2.0 + 1e-9 || p[1].abs() > 2.0 + 1e-9)
            .map(|p| p[2])
            .fold(f64::INFINITY, f64::min);
        assert!((low - 10.0).abs() < 1e-9, "{low}");
        // a collar whose start face crosses the pin, on no face of it, starts on its plane too
        let across = FaceFrame::for_normal([0.0, 0.0, 8.0], [0.0, 0.0, 1.0]).unwrap();
        let r = extrude(&across, &cap, &Placement::default(), None, &join, Some(&pin)).unwrap();
        assert!(r.report.touches && r.report.shells == 1, "{:?}", r.report);
        assert!((r.tool.bounds().unwrap().min[2] - 8.0).abs() < 1e-9);
        assert!(
            (r.report.volume_change_mm3 - 256.0).abs() < 1e-6,
            "{:?}",
            r.report
        );
        // a cap whose start face is 0.4 mm over the pin adds a body of its own, 0.4 mm clear of it
        let over = FaceFrame::for_normal([0.0, 0.0, 10.4], [0.0, 0.0, 1.0]).unwrap();
        let r = extrude(&over, &cap, &Placement::default(), None, &join, Some(&pin)).unwrap();
        assert!(
            matches!(r.report.miss, Some(Miss::Apart { gap_mm }) if (gap_mm - 0.4).abs() < 1e-9),
            "{:?}",
            r.report
        );
        assert!((r.tool.bounds().unwrap().min[2] - 10.4).abs() < 1e-9);
        // a boss whose start face sits wholly on the body keeps its overlap and fuses as one body
        let plate = build::box_mesh([-10.0, -10.0, 0.0], [10.0, 10.0, 5.0]);
        let face = FaceFrame::for_normal([0.0, 0.0, 5.0], [0.0, 0.0, 1.0]).unwrap();
        let boss = Shape::Circle { diameter_mm: 8.0 };
        let r = extrude(&face, &boss, &Placement::default(), None, &join, Some(&plate)).unwrap();
        assert!(
            r.report.touches && r.report.watertight && r.report.shells == 1,
            "{:?}",
            r.report
        );
        assert!((r.tool.bounds().unwrap().min[2] - (5.0 - OVERLAP_MM)).abs() < 1e-9);
        let area: f64 = profile(&boss, &Placement::default(), None)
            .unwrap()
            .iter()
            .map(Polygon::area)
            .sum();
        assert!(
            (r.report.volume_change_mm3 - 2.0 * area).abs() < 1e-6,
            "{:?}",
            r.report
        );
    }

    #[test]
    fn a_join_up_from_the_bottom_face_of_the_body_starts_on_it_quickly() {
        // a pin drawn on the bed under a plate: its start face lies on the plate's bottom face, and the slab behind
        // it only touches the plate, so the join starts on its plane without a slow boolean (this took about a
        // minute in a debug build)
        let plate = build::box_mesh([-15.0, -10.0, 0.0], [15.0, 10.0, 4.0]);
        let spec = ExtrudeSpec {
            distance_mm: 10.0,
            operation: Operation::Join,
            ..ExtrudeSpec::default()
        };
        let pin = Shape::Circle { diameter_mm: 8.0 };
        let start = std::time::Instant::now();
        let r = extrude(
            &FaceFrame::bed([0.0, 0.0]),
            &pin,
            &Placement::default(),
            None,
            &spec,
            Some(&plate),
        )
        .unwrap();
        assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
        assert!(
            r.report.touches && r.report.watertight && r.report.shells == 1,
            "{:?}",
            r.report
        );
        let area: f64 = profile(&pin, &Placement::default(), None)
            .unwrap()
            .iter()
            .map(Polygon::area)
            .sum();
        assert!(
            (r.tool.volume() - 10.0 * area).abs() < 1e-9,
            "{}",
            r.tool.volume()
        );
        assert!(r.tool.bounds().unwrap().min[2].abs() < 1e-12);
        assert!(
            (r.report.volume_change_mm3 - 6.0 * area).abs() < 1e-6,
            "{:?}",
            r.report
        );
    }

    #[test]
    fn an_ellipse_extrudes_with_one_smooth_side_and_tapers() {
        let shape = Shape::Ellipse {
            width_mm: 30.0,
            height_mm: 16.0,
        };
        let at = Placement {
            center: [5.0, 5.0],
            rotation_deg: 90.0,
        };
        let spec = ExtrudeSpec {
            distance_mm: 10.0,
            ..ExtrudeSpec::default()
        };
        let r = extrude(&FaceFrame::bed([0.0, 0.0]), &shape, &at, None, &spec, None).unwrap();
        let exact = PI * 15.0 * 8.0 * 10.0;
        let v = r.mesh.volume();
        assert!(v < exact && exact - v < 0.002 * exact, "{v}");
        // turned a quarter: the width runs along y
        let b = r.mesh.bounds().unwrap();
        assert!(
            (b.max[1] - 20.0).abs() < 1e-5 && (b.max[0] - 13.0).abs() < 1e-5,
            "{b:?}"
        );
        // caps and one side face, not a face per facet
        let faces = r.mesh.faces.as_ref().unwrap();
        let mut ids = faces.ids.clone();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 3, "{:?}", faces.table);
        assert_eq!(
            ids.iter()
                .filter(|&&i| faces.table[i as usize] == Surface::Other)
                .count(),
            1
        );
        let taper = ExtrudeSpec {
            taper_deg: 10.0,
            ..spec
        };
        let t = extrude(&FaceFrame::bed([0.0, 0.0]), &shape, &at, None, &taper, None).unwrap();
        assert!(t.report.watertight && t.mesh.volume() < v * 0.9, "{:?}", t.report);
        let bad = Shape::Ellipse {
            width_mm: 0.0,
            height_mm: 4.0,
        };
        let err = extrude(&FaceFrame::bed([0.0, 0.0]), &bad, &at, None, &spec, None).unwrap_err();
        assert!(err.to_string().contains("widthMm"), "{err}");
    }
}
