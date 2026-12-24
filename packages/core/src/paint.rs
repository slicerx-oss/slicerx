// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! Painted colors on a model: reading the per-triangle `paint_color` text of Bambu and Orca 3MF
//! files, and turning painted surfaces into color regions of a layer.
//!
//! The text is a stream of 4-bit codes, written last code first. A code is a leaf (bits 0 and 1
//! are 0, the painted filament sits in bits 2 and 3, or, when both are set, in the codes after it)
//! or a split (bits 0 and 1 count the split sides, 1 to 3, and bits 2 and 3 name the special
//! corner), followed by its children in order. After a leaf code C the filament is 3 plus a run of
//! codes, each F adding 15 until one below F: 18 is `C F 0` (text `0FC`). A whole text of `FC`,
//! as files saved before that wrote 18, still reads as 18. A filament above 32 reads as unpainted.
//! Each text reads on its own: one that runs out, or holds anything but `0` to `9` and `A` to `F`,
//! gives nothing. Codes past a whole tree are ignored. The `slic3rpe:*` attributes write filaments 17 and up
//! another way (E, then an 8-bit value, low code first); [`escape_to_run`] rewrites them. The layout of the children below was
//! worked out against what `OrcaSlicer` prints for hand-written codes (`fit_paint.py` in the
//! benchmark folder checks it, including random nested codes).

/// A painted piece of a triangle, in mm; `state` is the 1-based filament.
use crate::fm::Fm as _;
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaintFacet {
    pub v: [[f32; 3]; 3],
    pub state: u8,
}

type P = [f64; 3];

fn mid(a: P, b: P) -> P {
    [
        f64::midpoint(a[0], b[0]),
        f64::midpoint(a[1], b[1]),
        f64::midpoint(a[2], b[2]),
    ]
}

/// The nibbles of a paint text in stream order (the text is written backwards). A whole text of
/// `FC` is 18 in two codes, as files saved before 18 took two codes wrote it.
fn nibbles(text: &str) -> Option<Vec<u8>> {
    if text == "FC" {
        return Some(vec![12, 15, 0]);
    }
    codes(text)
}

/// The codes of a text in stream order; `None` for anything but upper-case hex.
fn codes(text: &str) -> Option<Vec<u8>> {
    text.bytes()
        .rev()
        .map(|c| match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        })
        .collect()
}

/// Deepest nesting read, so a broken text cannot run away.
const MAX_DEPTH: u32 = 12;

/// The highest filament a paint text names; a higher one reads as unpainted.
pub const MAX_STATE: u8 = 32;

/// A state as read, or 0 past [`MAX_STATE`].
fn named(state: u32) -> u8 {
    u8::try_from(state).ok().filter(|s| *s <= MAX_STATE).unwrap_or(0)
}

struct Reader {
    stream: Vec<u8>,
    at: usize,
}

impl Reader {
    fn next(&mut self) -> Option<u8> {
        let v = *self.stream.get(self.at)?;
        self.at += 1;
        Some(v)
    }

    /// The state of a leaf whose code is C: 3 plus the run of codes after it, each F adding 15 until one below F.
    fn extended(&mut self) -> Option<u8> {
        let mut state: u32 = 3;
        loop {
            let c = self.next()?;
            state += u32::from(c);
            if c < 15 {
                return Some(named(state));
            }
        }
    }

    fn node(&mut self, v: [P; 3], depth: u32, out: &mut Vec<([P; 3], u8)>) -> Option<()> {
        let code = self.next()?;
        let splits = code & 3;
        let special = usize::from(code >> 2);
        if splits == 0 {
            let state = if special == 3 { self.extended()? } else { code >> 2 };
            out.push((v, state));
            return Some(());
        }
        if depth >= MAX_DEPTH || special > 2 {
            return None;
        }
        let p = [
            *v.get(special)?,
            *v.get((special + 1) % 3)?,
            *v.get((special + 2) % 3)?,
        ];
        let (m_a, m_b, m_c) = (mid(p[0], p[1]), mid(p[2], p[0]), mid(p[1], p[2]));
        // Each child: its corners, then how far its own corner list is rotated.
        let kids: Vec<([P; 3], usize)> = match splits {
            1 => vec![([p[0], m_c, p[2]], 1), ([p[0], p[1], m_c], 0)],
            2 => vec![
                ([m_b, p[1], p[2]], 1),
                ([m_a, p[1], m_b], 0),
                ([p[0], m_a, m_b], 0),
            ],
            _ => vec![
                ([m_a, m_c, m_b], 0),
                ([m_b, m_c, p[2]], 1),
                ([m_a, p[1], m_c], 0),
                ([p[0], m_a, m_b], 0),
            ],
        };
        for (mut corners, rot) in kids {
            corners.rotate_left(rot);
            self.node(corners, depth + 1, out)?;
        }
        Some(())
    }
}

/// Whether `text` is a paint text that reads through (unpainted counts).
#[must_use]
pub fn is_valid(text: &str) -> bool {
    let Some(stream) = nibbles(text.trim()) else {
        return false;
    };
    if stream.is_empty() {
        return false;
    }
    let mut r = Reader { stream, at: 0 };
    let mut out = Vec::new();
    r.node([[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], 0, &mut out)
        .is_some()
}

/// The painted pieces of triangle `tri` (mm) that `text` describes, unpainted pieces (state 0) left out.
/// A text that does not parse gives nothing.
#[must_use]
pub fn decode(text: &str, tri: [[f32; 3]; 3]) -> Vec<PaintFacet> {
    let Some(stream) = nibbles(text.trim()) else {
        return Vec::new();
    };
    let mut r = Reader { stream, at: 0 };
    let mut out = Vec::new();
    let corners = tri.map(|p| p.map(f64::from));
    if r.node(corners, 0, &mut out).is_none() {
        return Vec::new();
    }
    out.into_iter()
        .filter(|(_, s)| *s > 0)
        .map(|(v, state)| PaintFacet {
            v: v.map(|p| {
                #[allow(clippy::cast_possible_truncation, reason = "mesh coordinates are f32")]
                p.map(|c| c as f32)
            }),
            state,
        })
        .collect()
}

/// A `slic3rpe:*` paint text, which writes filaments 17 and up as E and an 8-bit value (low code
/// first) after the leaf code C, rewritten as the text [`decode`] reads; `None` when it does not
/// read through or is all unpainted.
#[must_use]
pub fn escape_to_run(text: &str) -> Option<String> {
    fn node(s: &[u8], at: &mut usize, depth: u32, out: &mut Vec<u8>) -> Option<()> {
        let mut next = || {
            let v = *s.get(*at)?;
            *at += 1;
            Some(v)
        };
        let code = next()?;
        let splits = code & 3;
        if splits == 0 {
            if code >> 2 != 3 {
                out.push(code);
                return Some(());
            }
            let c = next()?;
            let state = if c == 14 {
                let lo = next()?;
                let hi = next()?;
                named(17 + u32::from(lo) + 16 * u32::from(hi))
            } else {
                named(3 + u32::from(c))
            };
            if state < 3 {
                out.push(state << 2);
            } else {
                out.push(12);
                let mut m = state - 3;
                while m >= 15 {
                    out.push(15);
                    m -= 15;
                }
                out.push(m);
            }
            return Some(());
        }
        if depth >= MAX_DEPTH || code >> 2 > 2 {
            return None;
        }
        out.push(code);
        for _ in 0..=splits {
            node(s, at, depth + 1, out)?;
        }
        Some(())
    }
    let stream = codes(text.trim())?;
    let mut at = 0;
    let mut out = Vec::new();
    node(&stream, &mut at, 0, &mut out)?;
    // Codes past the tree are left out.
    if out == [0] {
        return None;
    }
    Some(
        out.iter()
            .rev()
            .map(|d| char::from_digit(u32::from(*d), 16).map_or('0', |c| c.to_ascii_uppercase()))
            .collect(),
    )
}

// ---------------------------------------------------------------------------------------------
// Color regions of a layer
// ---------------------------------------------------------------------------------------------

use crate::geom::SCALE;
use crate::layers::LayerPlan;
use crate::perimeters::{self, Shapes};
use i_overlay::i_float::int::point::IntPoint;
use std::collections::BTreeMap;

/// How far wall paint reaches in per layer of distance to an unpainted top or bottom surface, mm.
/// An unpainted surface owns the area it exposes in the part's own filament, carried `j - 1` layers
/// into the shell and drawn in a step per layer, so a region painted on the walls only goes
/// `TAPER * (j - 1)` deep on the `j`th layer from it (none on the surface layer itself) and color
/// does not show through the shell (0.8 mm per layer at 0.2 mm layers). A painted surface, flat or
/// sloped, sets no such limit: it owns its strip in its own color.
const TAPER: f64 = 0.8;
const LEAD: f64 = 0.8;
/// Color regions lose tips and slivers thinner than twice this, mm; each sliver goes to the region it borders most.
const TIP_CUT: f64 = 0.1;
/// Along the outline, a color run this short or shorter is absorbed by its neighbor, mm, and the most an outer
/// wall width scales it by (a run under about half a wall width cannot print as a stripe of its own).
const RUN_ABSORB: f64 = 0.2;
const RUN_ABSORB_PER_WALL: f64 = 0.476;
/// Along the outline, a gap this short or shorter inside one painted color is closed, mm, and per outer wall width.
const RUN_CLOSE: f64 = 0.5;
const RUN_CLOSE_PER_WALL: f64 = 1.19;
/// A run at least this long absorbs a short run after it, mm.
const RUN_HOLDS: f64 = 0.1;
/// A facet whose normal is this close to vertical is a top or bottom face rather than a wall.
const FLAT: f64 = 0.99;
/// A facet whose normal has a vertical part above this is not a vertical wall: besides its cut on each
/// layer, it is a top or bottom surface for the strips the layers expose over or under it.
pub(crate) const SLOPED: f64 = 1e-3;

/// The vertical part of a triangle's unit normal, `None` for a degenerate triangle.
pub(crate) fn unit_nz(tri: &[[f64; 3]; 3]) -> Option<f64> {
    let [a, b, c] = *tri;
    let n = [
        (b[1] - a[1]) * (c[2] - a[2]) - (b[2] - a[2]) * (c[1] - a[1]),
        (b[2] - a[2]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[2] - a[2]),
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]),
    ];
    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    (len >= 1e-12).then(|| n[2] / len)
}
/// Cell size of the distance grid, mm, and the most cells one layer may use.
const CELL: f64 = 0.1;
const MAX_CELLS: f64 = 4.0e6;

/// One edge of the distance grid: its cell and whether it runs along x.
type EdgeId = (usize, usize, bool);
/// A wall segment in mm.
type Seg = ((f64, f64), (f64, f64));
/// A flat painted face's filament, whether it faces up, and how many layers it is from the layer at hand.
type FlatKey = (u8, bool, usize);
/// Painted pieces of a part, with the filament each carries, read in mm on the bed ([`Facets::iter`]).
///
/// A painted file holds hundreds of thousands of pieces per part (a densely painted keychain: 566,000 over two objects).
/// Kept as the file gives them, f32 corners in the object's own frame with the object's transform, a piece takes
/// 40 bytes instead of the 80 of its corners in mm, and every read works out the same mm values the corners had
/// when they were kept in mm ([`crate::plate::PlateObject::apply_with`]).
#[derive(Debug, Clone)]
pub(crate) enum Facets {
    /// Corners in mm on the bed.
    Mm(Vec<([[f64; 3]; 3], u8)>),
    /// Corners in the object's own frame, and the object's column-major transform.
    Placed(Pieces, [f64; 16]),
}

/// Which painted pieces of a part a [`Pieces::Part`] reads: its color paint or its fuzzy skin paint.
pub(crate) type PaintOf = fn(&crate::mesh::MeshPart) -> &[PaintFacet];

/// The pieces of a [`Facets::Placed`]: a list of their own, or one part's paint read in place from its loaded mesh
/// (the mesh, the part's index in it and which paint). A painted part's paint can take tens of megabytes, and the
/// plate keeps the mesh alive anyway, so a session reads it there instead of keeping a copy.
#[derive(Debug, Clone)]
pub(crate) enum Pieces {
    Own(Vec<PaintFacet>),
    Part(std::sync::Arc<crate::mesh::Mesh>, usize, PaintOf),
}

impl std::ops::Deref for Pieces {
    type Target = [PaintFacet];

    fn deref(&self) -> &[PaintFacet] {
        match self {
            Self::Own(v) => v,
            Self::Part(mesh, part, paint) => mesh.parts.get(*part).map_or(&[], paint),
        }
    }
}

impl Default for Facets {
    fn default() -> Self {
        Self::Mm(Vec::new())
    }
}

impl From<Vec<([[f64; 3]; 3], u8)>> for Facets {
    fn from(v: Vec<([[f64; 3]; 3], u8)>) -> Self {
        Self::Mm(v)
    }
}

impl Facets {
    /// `facets` of an object placed by `transform`, kept as they are (the pieces' room beyond their count is given
    /// back).
    #[cfg(test)]
    pub(crate) fn placed(facets: &[PaintFacet], transform: &[f64; 16]) -> Self {
        Self::Placed(Pieces::Own(facets.to_vec()), *transform)
    }

    /// The pieces `paint` gives of part `part` of `mesh`, placed by `transform`, read from the mesh in place.
    pub(crate) fn of_part(
        mesh: &std::sync::Arc<crate::mesh::Mesh>,
        part: usize,
        paint: PaintOf,
        transform: &[f64; 16],
    ) -> Self {
        Self::Placed(Pieces::Part(std::sync::Arc::clone(mesh), part, paint), *transform)
    }

    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Mm(v) => v.len(),
            Self::Placed(v, _) => v.len(),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Each piece's corners in mm on the bed, counterclockwise seen from outside, with its filament.
    pub(crate) fn iter(&self) -> impl Iterator<Item = ([[f64; 3]; 3], u8)> + '_ {
        let (mm, placed) = match self {
            Self::Mm(v) => (&v[..], None),
            Self::Placed(v, t) => (&[][..], Some((&v[..], t))),
        };
        mm.iter().copied().chain(placed.into_iter().flat_map(|(v, t)| {
            v.iter()
                .map(move |f| (crate::plate::PlateObject::place_face(t, f.v), f.state))
        }))
    }

    /// Each piece's filament, in the order [`Self::iter`] gives the pieces.
    pub(crate) fn states(&self) -> impl Iterator<Item = u8> + '_ {
        let (mm, placed) = match self {
            Self::Mm(v) => (&v[..], &[][..]),
            Self::Placed(v, _) => (&[][..], &v[..]),
        };
        mm.iter().map(|f| f.1).chain(placed.iter().map(|f| f.state))
    }

    /// These pieces without the ones whose filament `drop` names: they print as if unpainted, in the part's own
    /// filament.
    pub(crate) fn without_states(&self, drop: impl Fn(u8) -> bool) -> Self {
        match self {
            Self::Mm(v) => Self::Mm(v.iter().filter(|f| !drop(f.1)).copied().collect()),
            Self::Placed(v, t) => Self::Placed(
                Pieces::Own(v.iter().filter(|f| !drop(f.state)).copied().collect()),
                *t,
            ),
        }
    }

    /// The pieces that carry filament `state`, kept the way these are.
    pub(crate) fn with_state(&self, state: u8) -> Self {
        match self {
            Self::Mm(v) => Self::Mm(v.iter().filter(|f| f.1 == state).copied().collect()),
            Self::Placed(v, t) => Self::Placed(
                Pieces::Own(v.iter().filter(|f| f.state == state).copied().collect()),
                *t,
            ),
        }
    }
}

/// Read while a layer's paint is cut: true once the run is canceled ([`crate::Progress::cancelled`]). A split told to
/// stop ends early with an answer nobody may keep, so whoever passes one throws the layer away once it has said stop.
/// What the split keeps in [`Cache`] is only ever worked out whole.
pub(crate) type Stop<'a> = &'a (dyn Fn() -> bool + Sync);

/// A [`Stop`] that never stops.
pub(crate) const GO_ON: Stop<'static> = &|| false;

/// A [`Stop`] whose first stop holds: once `asked` has said stop, it says stop for good, so no layer cut after that is
/// kept, whatever `asked` says later.
pub(crate) struct Latch<'a> {
    asked: Stop<'a>,
    said: std::sync::atomic::AtomicBool,
}

impl<'a> Latch<'a> {
    pub(crate) fn new(asked: Stop<'a>) -> Self {
        Self {
            asked,
            said: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// True once `asked` has said stop.
    pub(crate) fn said(&self) -> bool {
        use std::sync::atomic::Ordering;
        if !self.said.load(Ordering::Relaxed) && (self.asked)() {
            self.said.store(true, Ordering::Relaxed);
        }
        self.said.load(Ordering::Relaxed)
    }
}

/// How many painted pieces a split reads between two looks at its [`Stop`].
const STOP_PIECES: usize = 4096;

/// How many grid rows [`banded`] makes between two looks at its [`Stop`].
const STOP_ROWS: usize = 64;

/// What a part needs to split its outline on one layer.
pub(crate) struct LayerPaint<'a> {
    pub(crate) default_slot: u8,
    /// The part's outline on this layer.
    pub(crate) shapes: &'a Shapes,
    pub(crate) layer: u32,
    /// The cutting plane of the layer, mm.
    pub(crate) z: f64,
    pub(crate) plan: &'a LayerPlan,
    /// Outlines of the layers above and below (one entry per shell layer, empty where there is no layer).
    pub(crate) above: &'a [Shapes],
    pub(crate) below: &'a [Shapes],
    /// The painted pieces, by part: an object's parts each keep their own list.
    pub(crate) facets: &'a [&'a Facets],
    /// How much farther in a painted top or bottom reaches on each layer of the shell beyond it (the outer
    /// wall's line spacing plus its width), and the narrowest painted piece kept (half the small-region
    /// width), internal units.
    pub(crate) step: i32,
    pub(crate) small: i32,
    /// The session's cache, the part's index in it and how the part is cut: each painted face is worked out once
    /// for all the shell layers that read it (`Cache::face`).
    pub(crate) memo: Option<(&'a Cache, usize, CutKey)>,
    /// Read between the split's steps; once it says stop, the split ends early (see [`Stop`]).
    pub(crate) stop: Stop<'a>,
}

/// Islands and holes of a painted layer's regions smaller than this, square units (0.1 mm2), are specks the
/// booleans leave where colors meet; no nozzle prints them. Bambu Studio drops painted pieces and outline islands
/// and holes under 0.1 mm2 as well; at 0.01 mm2, slivers along the parts' meeting faces printed as walls a tenth
/// of a millimetre long, each a filament change.
pub(crate) const SPECK: u64 = 10_000_000;

/// How a part's loops become areas: contour resolution, slicing mode and closing radius.
pub(crate) type CutKey = (i64, crate::perimeters::Slicing, i32);
/// The outlines of painted parts by part and layer, each cut once: the color regions of a layer read the
/// outlines of the shell layers around it.
#[derive(Default)]
pub(crate) struct Cache {
    /// Keyed by the layer, the part beside the contour resolution, and the closing radius beside the slicing mode:
    /// the key and value types of the shell rule's memos, so the browser module carries one copy of the map.
    outlines: crate::par::Memo<(i64, i64, i32), std::sync::Arc<Shapes>>,
}

impl Clone for Cache {
    /// A copy starts empty: the entries belong to the session they were worked out for.
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("paint::Cache")
    }
}

impl Cache {
    /// The outline of part `part` on `layer`, cut as `cut` says.
    pub(crate) fn outline(
        &self,
        part: usize,
        layer: u32,
        cut: CutKey,
        mut work: impl FnMut() -> Shapes,
    ) -> std::sync::Arc<Shapes> {
        let (resolution, slicing, closing) = cut;
        let part = i64::try_from(part).unwrap_or(i64::MAX);
        let key = (
            i64::from(layer),
            (resolution << 24) | part,
            closing.saturating_mul(4).saturating_add(slicing as i32),
        );
        self.entry(key, &mut work)
    }

    /// Part `part`'s painted face of filament `state` on `layer` (`top` when it faces up), opened by `small`, from
    /// `work` the first time. Kept in the outlines' map under keys of their own (a negative last part).
    pub(crate) fn face(
        &self,
        part: usize,
        layer: u32,
        cut: CutKey,
        (state, top, small): (u8, bool, i32),
        work: &mut dyn FnMut() -> Shapes,
    ) -> std::sync::Arc<Shapes> {
        let (resolution, slicing, closing) = cut;
        let part = i64::try_from(part).unwrap_or(i64::MAX);
        let kind = i32::from(state) * 2 + i32::from(top);
        let key = (
            i64::from(layer),
            (i64::from(small) << 48) | (resolution << 24) | part,
            -1 - kind
                - closing
                    .saturating_mul(4)
                    .saturating_add(slicing as i32)
                    .saturating_mul(1024),
        );
        self.entry(key, work)
    }

    /// One copy of the map's lookup for every caller.
    #[inline(never)]
    fn entry(&self, key: (i64, i64, i32), work: &mut dyn FnMut() -> Shapes) -> std::sync::Arc<Shapes> {
        self.outlines.get_or(key, || std::sync::Arc::new(work()))
    }
}

struct Grid {
    x0: f64,
    y0: f64,
    nx: usize,
    ny: usize,
    r: f64,
}

impl Grid {
    fn new(b: [f64; 4]) -> Self {
        let (w, h) = (b[2] - b[0] + 0.4, b[3] - b[1] + 0.4);
        let r = CELL.max(((w * h) / MAX_CELLS).sqrt());
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "grid sizes are positive and small"
        )]
        let (nx, ny) = ((w / r).ceil() as usize + 1, (h / r).ceil() as usize + 1);
        Self {
            x0: b[0] - 0.2,
            y0: b[1] - 0.2,
            nx,
            ny,
            r,
        }
    }

    fn len(&self) -> usize {
        self.nx * self.ny
    }

    #[allow(clippy::cast_precision_loss, reason = "cell indexes are small")]
    fn center(&self, ix: usize, iy: usize) -> (f64, f64) {
        (self.x0 + ix as f64 * self.r, self.y0 + iy as f64 * self.r)
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "guarded by the range checks"
    )]
    fn cell(&self, x: f64, y: f64) -> Option<usize> {
        let (fx, fy) = (((x - self.x0) / self.r).round(), ((y - self.y0) / self.r).round());
        #[allow(clippy::cast_precision_loss, reason = "grid sizes are small")]
        let (w, h) = (self.nx as f64, self.ny as f64);
        if fx < 0.0 || fy < 0.0 || fx >= w || fy >= h {
            return None;
        }
        Some(fy as usize * self.nx + fx as usize)
    }
}

fn to_mm(p: IntPoint<i32>) -> (f64, f64) {
    (f64::from(p.x) / SCALE, f64::from(p.y) / SCALE)
}

/// Marks the cells a segment passes through.
fn stamp(g: &Grid, mask: &mut CellBits, a: (f64, f64), b: (f64, f64)) {
    let len = (b.0 - a.0).m_hypot(b.1 - a.1);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a step count"
    )]
    let steps = (len / (g.r * 0.5)).ceil().max(1.0) as usize;
    for k in 0..=steps {
        #[allow(clippy::cast_precision_loss, reason = "a step count")]
        let t = k as f64 / steps as f64;
        if let Some(c) = g.cell(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t) {
            mask.set(c);
        }
    }
}

/// Cells whose center is inside `shapes` (even-odd within each shape).
#[allow(clippy::indexing_slicing, reason = "rows and columns stay inside the grid")]
fn fill(g: &Grid, shapes: &Shapes) -> Vec<bool> {
    let mut out = vec![false; g.len()];
    // Where each row's center line crosses the shape's edges: an edge only visits the rows it spans.
    let mut rows: Vec<Vec<f64>> = vec![Vec::new(); g.ny];
    for shape in shapes {
        for ring in shape {
            let n = ring.len();
            for k in 0..n {
                let (Some(&a), Some(&b)) = (ring.get(k), ring.get((k + 1) % n)) else {
                    continue;
                };
                let ((ax, ay), (bx, by)) = (to_mm(a), to_mm(b));
                // A row's center y is crossed when it is in [low end, high end) of the edge.
                let (from, to) = (first_row(g, ay.min(by)), first_row(g, ay.max(by)));
                for (iy, xs) in rows.iter_mut().enumerate().take(to).skip(from) {
                    let y = g.center(0, iy).1;
                    xs.push(ax + (y - ay) / (by - ay) * (bx - ax));
                }
            }
        }
        for (iy, xs) in rows.iter_mut().enumerate() {
            if xs.is_empty() {
                continue;
            }
            xs.sort_by(f64::total_cmp);
            for k in (0..xs.len().saturating_sub(1)).step_by(2) {
                let (Some(&lo), Some(&hi)) = (xs.get(k), xs.get(k + 1)) else {
                    continue;
                };
                // The cells whose center x is in [lo, hi).
                let (from, to) = (first_column(g, lo), first_column(g, hi));
                if from < to {
                    out[iy * g.nx + from..iy * g.nx + to].fill(true);
                }
            }
            xs.clear();
        }
    }
    out
}

/// Carries the depth limit's steps (`limit`, [`LayerPaint::depth_steps`]) to the cells next to the outline that `own`
/// ([`fill`] of it) leaves out, from the outline's cells around each: none when one of them has none, else the farthest
/// of theirs. [`fill`] counts a center on a shape's right or back edge as outside, so without this the column and row
/// of cells on those edges of a square, and the cells beside an edge between two centers, count as exposed to every
/// shell layer, and the paint of a wall stops half a cell short of the outline there.
#[allow(clippy::indexing_slicing, reason = "rows and columns stay inside the grid")]
fn edge_limits(g: &Grid, own: &[bool], limit: &mut [u16]) {
    for iy in 0..g.ny {
        for ix in 0..g.nx {
            let c = iy * g.nx + ix;
            if own[c] {
                continue;
            }
            let mut step: Option<u16> = None;
            for yy in iy.saturating_sub(1)..=(iy + 1).min(g.ny - 1) {
                for xx in ix.saturating_sub(1)..=(ix + 1).min(g.nx - 1) {
                    let k = yy * g.nx + xx;
                    if own[k] {
                        let j = limit[k];
                        step = Some(match step {
                            Some(0) => 0,
                            Some(s) if j != 0 => s.max(j),
                            _ => j,
                        });
                    }
                }
            }
            if let Some(j) = step {
                limit[c] = j;
            }
        }
    }
}

/// The first row whose center y is at or above `v` (`ny` when none is). Centers rise with the row.
fn first_row(g: &Grid, v: f64) -> usize {
    let (mut lo, mut hi) = (0, g.ny);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if g.center(0, mid).1 >= v {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

/// The first column whose center x is at or above `v` (`nx` when none is).
fn first_column(g: &Grid, v: f64) -> usize {
    let (mut lo, mut hi) = (0, g.nx);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if g.center(mid, 0).0 >= v {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

/// Distance in mm from every cell to the nearest marked cell (a large number when none is marked).
#[allow(clippy::indexing_slicing, reason = "rows and columns stay inside the grid")]
fn distance(g: &Grid, mask: &CellBits) -> Vec<f32> {
    let mut d: Vec<f32> = (0..g.len())
        .map(|c| if mask.get(c) { 0.0 } else { INF })
        .collect();
    let (nx, ny) = (g.nx, g.ny);
    let mut line = vec![0.0f32; nx.max(ny)];
    let mut out = vec![0.0f32; nx.max(ny)];
    let mut scratch = Envelope::new(nx.max(ny));
    for ix in 0..nx {
        for iy in 0..ny {
            line[iy] = d[iy * nx + ix];
        }
        squared_1d(&line[..ny], &mut out[..ny], &mut scratch);
        for iy in 0..ny {
            d[iy * nx + ix] = out[iy];
        }
    }
    for iy in 0..ny {
        line[..nx].copy_from_slice(&d[iy * nx..iy * nx + nx]);
        squared_1d(&line[..nx], &mut out[..nx], &mut scratch);
        d[iy * nx..iy * nx + nx].copy_from_slice(&out[..nx]);
    }
    #[allow(clippy::cast_possible_truncation, reason = "distances are small")]
    let r = g.r as f32;
    for v in &mut d {
        *v = if *v >= INF { INF } else { v.sqrt() * r };
    }
    d
}

/// What a [`CellBits`] mask of `cells` cells takes, bytes.
fn mask_bytes(cells: usize) -> usize {
    cells.div_ceil(64).saturating_mul(8)
}

/// The most bytes one layer's color split ([`LayerPaint::voronoi`]) holds in grids at once before its band is known, for
/// a grid of `nx` by `ny` cells and `colors` filaments with sources (each one painted on the layer's walls, and the
/// part's own), all but one of them painted. `shells`: the layer has shell layers above or below it, so its depth limit
/// is worked out from them; `painted`: some of the surfaces they expose are painted. `banded`: the split keeps its fields
/// in a band ([`banded`]) rather than in full grids. The split works in steps, and each frees what the next does not
/// read:
/// - sources: a mask a bit a cell per color, the outline's, and the one a painted wall is stamped into;
/// - depth limit: 2 bytes a cell beside the masks, made with the cells still open and, per shell layer, the cells inside
///   it and inside its painted surface (a byte a cell each), and each grid row's crossings with that layer's outline (a
///   list per row, 24 bytes, and room for up to 8 crossings of 8 bytes), then the cells inside the outline (a byte a
///   cell, once those are freed) to carry it to the cells beside the outline ([`edge_limits`]);
/// - banded: the rows ([`rows_bytes`]); what the band and the traced boundaries add is known once the rows are made
///   ([`band_bytes`]);
/// - full grids: a 4 byte distance grid per color and a 4 byte field per painted color, beside the masks and the limit;
///   the boundaries are traced from the fields alone, a few hundred bytes per boundary point, which fits in the 4 bytes
///   a cell or more the distances took.
fn grid_bytes(nx: usize, ny: usize, colors: usize, shells: bool, painted: bool, banded: bool) -> usize {
    let cells = nx.saturating_mul(ny);
    let sources = mask_bytes(cells).saturating_mul(colors.saturating_add(2));
    let kept = mask_bytes(cells)
        .saturating_mul(colors)
        .saturating_add(cells.saturating_mul(2));
    let making_limit = if shells {
        cells
            .saturating_mul(2 + usize::from(painted))
            .saturating_add(ny.saturating_mul(24 + 8 * 8))
    } else {
        0
    };
    let after = if banded {
        rows_bytes(nx, ny, colors)
    } else {
        kept.saturating_add(
            cells
                .saturating_mul(4)
                .saturating_mul(colors.saturating_add(colors.saturating_sub(1))),
        )
    };
    sources.max(kept.saturating_add(making_limit)).max(after)
}

/// What [`banded`] holds while it makes the rows, without the band: the masks and the limit, a sign byte a cell, per
/// color a row of distances and the two nearest sources of each column (8 bytes each), per painted color two rows of
/// fields, and the row being made with its lower envelope and two rows of band flags (18 bytes a column); and per grid
/// row, the column pass of a column with no source with what made it (20 bytes).
fn rows_bytes(nx: usize, ny: usize, colors: usize) -> usize {
    let cells = nx.saturating_mul(ny);
    let per_column = colors
        .saturating_mul(20)
        .saturating_add(colors.saturating_sub(1).saturating_mul(8))
        .saturating_add(18);
    mask_bytes(cells)
        .saturating_mul(colors)
        .saturating_add(cells.saturating_mul(3))
        .saturating_add(nx.saturating_mul(per_column))
        .saturating_add(ny.saturating_mul(20))
}

/// What tracing a boundary takes per 2 by 2 square of cells it passes through, bytes: its points and their links in
/// [`contour`]'s maps, the chains and the loop it makes, and the shapes made of them. Measured on painted layers of up
/// to 2.3 million cells: at most 424 a square, counting the squares of the outer rings too.
const TRACE_STEP: usize = 512;

/// The most bytes a layer's banded split holds once its band is known: the rows step with the band (`band` bytes,
/// [`Band::bytes`]), or the band and the sign grid while the boundary through the most squares (`mixed`) is traced,
/// with the squares of the grid's outer rings it may close through.
fn band_bytes(nx: usize, ny: usize, colors: usize, band: usize, mixed: usize) -> usize {
    let cells = nx.saturating_mul(ny);
    let rings = nx.saturating_add(ny).saturating_mul(2);
    let tracing = cells
        .saturating_add(band)
        .saturating_add(mixed.saturating_add(rings).saturating_mul(TRACE_STEP));
    rows_bytes(nx, ny, colors).saturating_add(band).max(tracing)
}

/// What the painted segments by grid cell take in [`LayerPaint::voronoi`] for each step of half a cell along a segment:
/// a new cell every other step, with its list of segments (room for 4 to start with) and two map slots (the map at its
/// lowest load, about half full), so half of that a step. Many short segments in one cell share its list and slot, and
/// for them this is more than they take.
const NEAR_STEP: usize =
    2 * std::mem::size_of::<(u8, Seg)>() + std::mem::size_of::<(usize, Vec<(u8, Seg)>)>() + 1;

/// The grid bytes the painted layers being cut side by side may hold before the guard steps in
/// ([`LayerPaint::voronoi`]): each layer holds a distance grid per color and a depth limit, 4 bytes a cell each, and a
/// little more while the limit is made ([`grid_bytes`]). Below this nothing is ever checked or waited for.
const GRID_FLOOR: usize = 384 << 20;

/// The share of the machine's available memory the grids may take once they pass [`GRID_FLOOR`]. A big painted plate
/// cut on many threads holds every thread's grids at once (a 4-color painted figure of 300 layers on 24 threads: about
/// 22 layers, 1.1 GB); on a machine with that much to spare it runs at full speed, and on a short one the layers wait
/// for each other instead.
const GRID_SHARE: f64 = 0.25;

/// The grid bytes the layers may hold at once: the larger of [`GRID_FLOOR`] and [`GRID_SHARE`] of the available memory,
/// worked out the first time the grids pass the floor. No cap when the available memory cannot be read.
/// `SX_GRID_BUDGET_MB` sets it outright, for tests and low-memory checks.
fn grid_cap() -> usize {
    static CAP: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *crate::par::Init::once(&CAP, || {
        if let Some(mb) = std::env::var("SX_GRID_BUDGET_MB")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
        {
            return mb.saturating_mul(1 << 20);
        }
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss,
            reason = "a share of a byte count"
        )]
        crate::memory::available().map_or(usize::MAX, |a| GRID_FLOOR.max((a as f64 * GRID_SHARE) as usize))
    })
}

/// What the layers being cut hold of [`grid_cap`], and the most they held at once (for the tests).
pub(crate) struct GridBudget {
    held: std::sync::Mutex<usize>,
    freed: std::sync::Condvar,
    most: std::sync::atomic::AtomicUsize,
}

static GRIDS: GridBudget = GridBudget {
    held: std::sync::Mutex::new(0),
    freed: std::sync::Condvar::new(),
    most: std::sync::atomic::AtomicUsize::new(0),
};

/// A layer's share of a grid budget, given back when it is dropped.
pub(crate) struct Held(&'static GridBudget, usize);

impl GridBudget {
    /// Holds `bytes` for a layer's grids. Under [`GRID_FLOOR`] in all it holds them at once; past it, it waits until
    /// they fit in [`grid_cap`] beside what the other layers hold. A layer that holds nothing else and does not fit alone
    /// still runs once no other layer holds any: the cap only spaces layers out. Nothing that holds a share waits on
    /// other jobs, so a wait always ends.
    fn hold(&'static self, bytes: usize, cap: impl Fn() -> usize) -> Held {
        let mut held = self
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if held.saturating_add(bytes) > GRID_FLOOR {
            let cap = cap();
            while *held > 0 && held.saturating_add(bytes) > cap {
                held = self
                    .freed
                    .wait(held)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        }
        *held += bytes;
        self.most.fetch_max(*held, std::sync::atomic::Ordering::Relaxed);
        Held(self, bytes)
    }
}

impl Held {
    /// Holds `bytes` more for the same layer, without waiting: what a layer's band takes is only known once it is made,
    /// and a layer that waited while it held a share could wait on layers that wait on it. The cap only spaces layers out,
    /// so a layer may go past it by its own growth, as a layer over it alone still runs.
    fn grow(&mut self, bytes: usize) {
        if bytes == 0 {
            return;
        }
        let mut held = self
            .0
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *held = held.saturating_add(bytes);
        self.0.most.fetch_max(*held, std::sync::atomic::Ordering::Relaxed);
        self.1 = self.1.saturating_add(bytes);
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut held = self
            .0
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *held = held.saturating_sub(self.1);
        drop(held);
        self.0.freed.notify_all();
    }
}

/// The lower envelope's work space for rows of up to `n` cells, made once per distance transform: each parabola's
/// cell, and where each one starts to be the lowest.
struct Envelope {
    v: Vec<usize>,
    z: Vec<f32>,
}

impl Envelope {
    fn new(n: usize) -> Self {
        Self {
            v: vec![0; n.max(1)],
            z: vec![0.0; n + 1],
        }
    }
}

/// Squared distance, in cells, of a cell with no source: what the distance transforms start from.
const INF: f32 = 1.0e12;

/// One pass of the squared distance transform (lower envelope of parabolas).
#[allow(
    clippy::indexing_slicing,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::float_cmp,
    reason = "indexes stay inside the row"
)]
fn squared_1d(f: &[f32], out: &mut [f32], scratch: &mut Envelope) {
    let n = f.len();
    let Envelope { v, z } = scratch;
    let mut k = 0usize;
    v[0] = 0;
    z[0] = -INF;
    z[1] = INF;
    for q in 1..n {
        loop {
            let p = v[k];
            let s = ((f[q] + (q * q) as f32) - (f[p] + (p * p) as f32)) / (2.0 * q as f32 - 2.0 * p as f32);
            if s <= z[k] && k > 0 {
                k -= 1;
                continue;
            }
            if s <= z[k] {
                v[0] = q;
                z[0] = -INF;
                z[1] = INF;
            } else {
                k += 1;
                v[k] = q;
                z[k] = s;
                z[k + 1] = INF;
            }
            break;
        }
    }
    k = 0;
    for (q, o) in out.iter_mut().enumerate() {
        while z[k + 1] < q as f32 {
            k += 1;
        }
        let d = q as f32 - v[k] as f32;
        *o = d * d + f[v[k]];
    }
}

/// The outline of `field >= 0` as closed loops in mm, counterclockwise around regions. The field is read cell by cell
/// (`None` outside the grid): its exact value only where a boundary passes (the four cells of a 2 by 2 square whose signs
/// differ), and only its sign anywhere else.
fn contour(g: &Grid, field: &dyn Fn(usize) -> Option<f32>) -> Vec<Vec<IntPoint<i32>>> {
    // The outermost ring of cells counts as outside, so every region closes inside the grid.
    let at = |ix: usize, iy: usize| {
        if ix == 0 || iy == 0 || ix + 1 >= g.nx || iy + 1 >= g.ny {
            return -1.0;
        }
        field(iy * g.nx + ix).unwrap_or(-1.0)
    };
    // Points on grid edges, keyed by (ix, iy, horizontal); segments join two of them.
    let mut pts: BTreeMap<EdgeId, (f64, f64)> = BTreeMap::new();
    let mut link: BTreeMap<EdgeId, Vec<EdgeId>> = BTreeMap::new();
    let cross = |a: f32, b: f32| -> f64 { f64::from(a / (a - b)) };
    for iy in 0..g.ny.saturating_sub(1) {
        for ix in 0..g.nx.saturating_sub(1) {
            let c = [at(ix, iy), at(ix + 1, iy), at(ix + 1, iy + 1), at(ix, iy + 1)];
            let mask = usize::from(c[0] >= 0.0)
                | usize::from(c[1] >= 0.0) << 1
                | usize::from(c[2] >= 0.0) << 2
                | usize::from(c[3] >= 0.0) << 3;
            if mask == 0 || mask == 15 {
                continue;
            }
            // Edge ids: bottom (ix,iy,h), right (ix+1,iy,v), top (ix,iy+1,h), left (ix,iy,v).
            let bottom = (ix, iy, true);
            let right = (ix + 1, iy, false);
            let top = (ix, iy + 1, true);
            let left = (ix, iy, false);
            let mut edge = |id: EdgeId, a: (usize, usize, f32), b: (usize, usize, f32)| {
                let t = cross(a.2, b.2);
                let (pa, pb) = (g.center(a.0, a.1), g.center(b.0, b.1));
                pts.entry(id)
                    .or_insert((pa.0 + (pb.0 - pa.0) * t, pa.1 + (pb.1 - pa.1) * t));
            };
            edge(bottom, (ix, iy, c[0]), (ix + 1, iy, c[1]));
            edge(right, (ix + 1, iy, c[1]), (ix + 1, iy + 1, c[2]));
            edge(top, (ix, iy + 1, c[3]), (ix + 1, iy + 1, c[2]));
            edge(left, (ix, iy, c[0]), (ix, iy + 1, c[3]));
            let pairs: &[(EdgeId, EdgeId)] = match mask {
                1 | 14 => &[(left, bottom)],
                2 | 13 => &[(bottom, right)],
                3 | 12 => &[(left, right)],
                4 | 11 => &[(right, top)],
                6 | 9 => &[(bottom, top)],
                7 | 8 => &[(left, top)],
                5 => {
                    if (c[0] + c[1] + c[2] + c[3]) / 4.0 >= 0.0 {
                        &[(left, top), (bottom, right)]
                    } else {
                        &[(left, bottom), (right, top)]
                    }
                }
                _ => {
                    if (c[0] + c[1] + c[2] + c[3]) / 4.0 >= 0.0 {
                        &[(left, bottom), (right, top)]
                    } else {
                        &[(left, top), (bottom, right)]
                    }
                }
            };
            for &(a, b) in pairs {
                link.entry(a).or_default().push(b);
                link.entry(b).or_default().push(a);
            }
        }
    }
    // Follow the links into closed chains.
    let mut used: BTreeMap<EdgeId, bool> = BTreeMap::new();
    let mut loops: Vec<Vec<IntPoint<i32>>> = Vec::new();
    let keys: Vec<_> = link.keys().copied().collect();
    for start in keys {
        if used.contains_key(&start) {
            continue;
        }
        let mut chain = vec![start];
        used.insert(start, true);
        let mut cur = start;
        loop {
            let next = link
                .get(&cur)
                .and_then(|n| n.iter().copied().find(|k| !used.contains_key(k)));
            let Some(k) = next else { break };
            used.insert(k, true);
            chain.push(k);
            cur = k;
        }
        if chain.len() < 3 {
            continue;
        }
        let mm: Vec<(f64, f64)> = chain.iter().filter_map(|k| pts.get(k).copied()).collect();
        // Orient so the region is on the left: sample beside the first segment.
        let (a, b) = (
            mm.first().copied().unwrap_or_default(),
            mm.get(1).copied().unwrap_or_default(),
        );
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = dx.m_hypot(dy).max(1e-9);
        let probe = (
            f64::midpoint(a.0, b.0) - dy / len * g.r * 0.3,
            f64::midpoint(a.1, b.1) + dx / len * g.r * 0.3,
        );
        let inside = g.cell(probe.0, probe.1).and_then(field).unwrap_or(-1.0) >= 0.0;
        let mut ring: Vec<IntPoint<i32>> = mm
            .iter()
            .map(|&(x, y)| {
                #[allow(clippy::cast_possible_truncation, reason = "a point inside the bed")]
                IntPoint::new((x * SCALE).round() as i32, (y * SCALE).round() as i32)
            })
            .collect();
        if !inside {
            ring.reverse();
        }
        loops.push(ring);
    }
    loops
}

/// A traced loop straightened within `tol`. A loop not much wider than `tol` (around a slit where two parts meet,
/// or a thin strip) folds onto itself when straightened, and the region around it breaks into small pockets: it
/// stays as traced.
fn straightened(ring: Vec<IntPoint<i32>>, tol: i64) -> Vec<IntPoint<i32>> {
    let straight = perimeters::simplify_ring(&ring, tol);
    let (was, now) = (crate::geom::area2_int(&ring), crate::geom::area2_int(&straight));
    if straight.len() < 3 || now.signum() != was.signum() || (now - was).abs() * 4 > was.abs() {
        ring
    } else {
        straight
    }
}

fn loops_to_shapes(loops: &[Vec<IntPoint<i32>>]) -> Shapes {
    let polys: Vec<crate::geom::Polygon> = loops
        .iter()
        .map(|l| l.iter().map(|p| crate::geom::Point::new(p.x, p.y)).collect())
        .collect();
    perimeters::shapes_from_loops(&polys)
}

/// Every painted region less its tips and slivers thinner than twice [`TIP_CUT`] (the perimeter offsets spike out
/// of sharp tips where a boundary meets the outline), each sliver given to the region it borders most, the
/// part's own (`plain`) included, rather than always to the part's own: a painted tip goes to its neighbor, and
/// a thin strip cut off a painted area stays with it. A sliver that borders nothing keeps its color.
#[allow(
    clippy::indexing_slicing,
    reason = "island and region indexes come from the lists they index"
)]
fn settle_slivers(raw: Vec<(u8, Shapes)>, plain: u8) -> Vec<(u8, Shapes)> {
    let tip = crate::geom::mm(TIP_CUT);
    let mut out: Vec<(u8, Shapes)> = Vec::with_capacity(raw.len());
    let mut slivers: Vec<(u8, Shapes)> = Vec::new();
    for (state, piece) in raw {
        // The part's own region keeps its shape: it is most of the layer, and what it borders is paint.
        if state == plain {
            out.push((state, piece));
            continue;
        }
        let opened = perimeters::intersection(
            &perimeters::offset(&perimeters::offset(&piece, -tip), tip),
            &piece,
        );
        let rest = perimeters::difference(&piece, &opened);
        if !rest.is_empty() {
            slivers.push((state, rest));
        }
        out.push((state, opened));
    }
    if slivers.is_empty() {
        out.retain(|(_, s)| !s.is_empty());
        return out;
    }
    // Each sliver island, its own color, and how much of each region lies within a small reach of it.
    let reach = (tip / 2).max(1);
    let islands: Vec<(u8, Vec<Vec<IntPoint<i32>>>)> = slivers
        .iter()
        .flat_map(|(st, sh)| sh.iter().map(|shape| (*st, shape.clone())))
        .collect();
    let grown: Vec<Shapes> = islands
        .iter()
        .map(|(_, sh)| perimeters::offset(&vec![sh.clone()], reach))
        .collect();
    let boxes: Vec<Option<[i32; 4]>> = grown.iter().map(|g| perimeters::bounds(g)).collect();
    let all_grown = perimeters::union_all(&grown.iter().collect::<Vec<_>>());
    let mut touch = vec![vec![0i64; out.len()]; islands.len()];
    for (j, (_, region)) in out.iter().enumerate() {
        if region.is_empty() {
            continue;
        }
        for piece in perimeters::intersection(&all_grown, region) {
            let area: i64 = piece.iter().map(|r| crate::geom::area2_int(r)).sum::<i64>().abs();
            let Some(pb) = perimeters::bounds(std::slice::from_ref(&piece)) else {
                continue;
            };
            // The island whose grown outline holds this piece: the smallest grown box around the piece's box (a
            // point of the piece can lie on the island's own outline, where a point-in-ring test is undecided).
            let owner = (0..islands.len())
                .filter(|&i| {
                    boxes[i].is_some_and(|b| pb[0] >= b[0] && pb[1] >= b[1] && pb[2] <= b[2] && pb[3] <= b[3])
                })
                .min_by_key(|&i| {
                    boxes[i].map_or(i64::MAX, |b| {
                        (i64::from(b[2]) - i64::from(b[0])) * (i64::from(b[3]) - i64::from(b[1]))
                    })
                });
            if let Some(i) = owner {
                touch[i][j] += area;
            }
        }
    }
    // A region takes all its islands in one union: a heavily painted layer has thousands of them, and joining them
    // one at a time redoes the whole region each time.
    let mut joins: Vec<Shapes> = vec![Vec::new(); out.len()];
    for (i, (state, island)) in islands.into_iter().enumerate() {
        let best = touch[i]
            .iter()
            .enumerate()
            .filter(|(_, a)| **a > 0)
            .max_by_key(|(_, a)| **a)
            .map(|(j, _)| j);
        let to = if let Some(j) = best.or_else(|| out.iter().position(|(s, _)| *s == state)) {
            j
        } else {
            out.push((state, Vec::new()));
            joins.push(Vec::new());
            out.len() - 1
        };
        joins[to].push(island);
    }
    for ((_, have), join) in out.iter_mut().zip(&joins) {
        if !join.is_empty() {
            *have = perimeters::union_all(&[have, join]);
        }
    }
    out.retain(|(_, s)| !s.is_empty());
    out
}

/// Cleans the colors of the runs around one closed outline loop, in place. `colors` and `lens` (mm) are the runs
/// as found, in loop order; a group is a stretch of neighboring runs of one color. A gap of `close` mm or less
/// inside one painted color closes (one group or two together), then a group of `absorb` mm or less after a group
/// of another color takes that color (after any group at least [`RUN_HOLDS`] long, then after any painted group).
/// `plain` is the part's own color, which never closes a gap around itself.
#[allow(
    clippy::indexing_slicing,
    reason = "run indexes are taken modulo the run count, and colors and lens have the same length"
)]
fn clean_runs(colors: &mut [u8], lens: &[f64], plain: u8, absorb: f64, close: f64) {
    let n = colors.len();
    // Groups as (first run, run count, length), in loop order from a color change.
    let groups = |colors: &[u8]| -> Vec<(usize, usize, f64)> {
        let Some(start) = (0..n).find(|&i| colors[i] != colors[(i + n - 1) % n]) else {
            return vec![(0, n, lens.iter().sum())];
        };
        let mut out: Vec<(usize, usize, f64)> = Vec::new();
        for k in 0..n {
            let i = (start + k) % n;
            match out.last_mut() {
                Some(g) if colors[g.0] == colors[i] => {
                    g.1 += 1;
                    g.2 += lens[i];
                }
                _ => out.push((i, 1, lens[i])),
            }
        }
        out
    };
    let paint = |colors: &mut [u8], g: (usize, usize, f64), c: u8| {
        for k in 0..g.1 {
            colors[(g.0 + k) % n] = c;
        }
    };
    // A painted gap of one group, then of two groups together.
    for width in [1usize, 2] {
        let gs = groups(colors);
        let m = gs.len();
        if m < width + 1 {
            continue;
        }
        for i in 0..m {
            let prev = colors[gs[(i + m - 1) % m].0];
            let next = colors[gs[(i + width) % m].0];
            let len: f64 = (0..width).map(|k| gs[(i + k) % m].2).sum();
            if prev == next
                && prev != plain
                && len <= close
                && (0..width).all(|k| colors[gs[(i + k) % m].0] != prev)
            {
                for k in 0..width {
                    paint(colors, gs[(i + k) % m], prev);
                }
            }
        }
    }
    // Short groups after a group that holds, then after a painted group.
    for after_painted in [false, true] {
        let gs = groups(colors);
        let m = gs.len();
        if m < 2 {
            return;
        }
        for i in 0..m {
            let (g, next) = (gs[i], gs[(i + 1) % m]);
            let c = colors[g.0];
            let holds = if after_painted {
                c != plain
            } else {
                g.2 >= RUN_HOLDS
            };
            if holds && colors[next.0] != c && next.2 <= absorb {
                paint(colors, next, c);
            }
        }
    }
}

/// The piece of a triangle between the heights `lo` and `hi`, seen from above, counterclockwise in internal
/// units (fewer than three points when nothing of it is there).
fn clip_slab(tri: [[f64; 3]; 3], lo: f64, hi: f64) -> Vec<IntPoint<i32>> {
    let keep = |poly: Vec<[f64; 3]>, z: f64, above: bool| -> Vec<[f64; 3]> {
        let inside = |p: &[f64; 3]| if above { p[2] >= z } else { p[2] <= z };
        let mut out = Vec::with_capacity(poly.len() + 2);
        for (k, p) in poly.iter().enumerate() {
            let Some(q) = poly.get((k + 1) % poly.len()) else {
                continue;
            };
            if inside(p) {
                out.push(*p);
            }
            if inside(p) != inside(q) {
                let t = (z - p[2]) / (q[2] - p[2]);
                out.push([p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t, z]);
            }
        }
        out
    };
    let mut poly = tri.to_vec();
    if lo.is_finite() {
        poly = keep(poly, lo, true);
    }
    if hi.is_finite() && poly.len() >= 3 {
        poly = keep(poly, hi, false);
    }
    #[allow(clippy::cast_possible_truncation, reason = "a point inside the bed")]
    let mut ring: Vec<IntPoint<i32>> = poly
        .iter()
        .map(|p| IntPoint::new((p[0] * SCALE).round() as i32, (p[1] * SCALE).round() as i32))
        .collect();
    ring.dedup();
    if ring.len() >= 3 && crate::geom::area2_int(&ring) < 0 {
        ring.reverse();
    }
    ring
}

/// The depth limit in mm under an unpainted top or bottom surface `j` layers away (the surface layer is 1).
fn depth_limit(j: usize) -> f64 {
    #[allow(clippy::cast_precision_loss, reason = "shell layer counts are small")]
    let jf = j as f64;
    if j <= 1 {
        // The surface layer itself shows no paint from the walls.
        return -1.0;
    }
    TAPER * jf - LEAD
}

/// The most rows a layer's grid may have for its fields to be kept in a band ([`banded`]). Up to this, the column pass of
/// [`distance`] gives each cell exactly the square of its distance in cells to the nearest source in its column, and
/// [`banded`] uses that in place of the pass. Why, for a column of `n` cells, each a source (0) or not ([`INF`]):
/// - every square up to `(n - 1)^2` is under `2^24`, so it is exact in f32, as is a difference of two of them;
/// - two sources `p < q` meet at `(q^2 - p^2) / 2(q - p) = (q + p) / 2`, a half integer under `n`, so exact;
/// - a cell that is no source meets a source before it past `(INF - 2^24) / 2n`, over `1.2e8` (beyond the column's end),
///   and a source meets a cell that is no source before it under `-1.2e8`, which is before the column's start but after
///   `-INF`, where the envelope starts, so a source drops every cell that is no source above it in the envelope; two cells
///   that are no source meet within `8.5e6` of 0, which only orders them among themselves;
/// - so wherever the column has a source, each cell takes the nearest one (the lower one at a tie, at the same distance)
///   and its value is `d * d + 0`. A column with no source gives the same values in every column of the grid.
///
/// Past this the squares round in f32, and the pass can take a farther source than the nearest, so a taller grid keeps
/// full grids. `the_column_pass_is_the_nearest_source_squared` checks the pass against the nearest source, at this
/// many cells too.
const BAND_MAX_ROWS: usize = 4096;

/// The most painted colors a layer may have for its fields to be kept in a band: a sign bit each in a byte, beside the
/// bit that marks the band.
const BAND_MAX_COLORS: usize = 7;

/// Whether a layer's grid of `ny` rows with `colors` filaments with sources (all but one painted) keeps its fields in a
/// band ([`banded`]) rather than in full grids.
fn takes_band(ny: usize, colors: usize) -> bool {
    ny <= BAND_MAX_ROWS && colors.saturating_sub(1) <= BAND_MAX_COLORS
}

/// Layers the tests split both ways, and how many came out different (none should).
#[cfg(test)]
static BAND_SAME: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static BAND_DIFFERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A mask of grid cells a bit a cell, column by column, so the next marked cell down a column is a word scan away.
struct CellBits {
    nx: usize,
    ny: usize,
    words: Vec<u64>,
}

impl CellBits {
    fn new(g: &Grid) -> Self {
        Self {
            nx: g.nx,
            ny: g.ny,
            words: vec![0; mask_bytes(g.len()) / 8],
        }
    }

    /// The bit of cell `c` (row by row, as the grids count cells).
    fn bit(&self, c: usize) -> usize {
        (c % self.nx) * self.ny + c / self.nx
    }

    fn set(&mut self, c: usize) {
        if c < self.nx * self.ny {
            let i = self.bit(c);
            if let Some(w) = self.words.get_mut(i / 64) {
                *w |= 1 << (i % 64);
            }
        }
    }

    fn get(&self, c: usize) -> bool {
        if c >= self.nx * self.ny {
            return false;
        }
        let i = self.bit(c);
        self.words.get(i / 64).is_some_and(|w| w >> (i % 64) & 1 == 1)
    }

    fn any(&self) -> bool {
        self.words.iter().any(|&w| w != 0)
    }

    /// The marked cells, column by column.
    fn cells(&self) -> impl Iterator<Item = usize> + '_ {
        self.words.iter().enumerate().flat_map(move |(k, &w)| {
            let mut w = w;
            std::iter::from_fn(move || {
                if w == 0 {
                    return None;
                }
                let i = k * 64 + w.trailing_zeros() as usize;
                w &= w - 1;
                Some((i % self.ny) * self.nx + i / self.ny)
            })
        })
    }

    /// The first row at or after `from` marked in column `ix`, `ny` when there is none.
    fn next_set(&self, ix: usize, from: usize) -> usize {
        let (base, end) = (ix * self.ny, ix * self.ny + self.ny);
        let mut i = base + from;
        while i < end {
            let w = self.words.get(i / 64).copied().unwrap_or(0) >> (i % 64);
            if w != 0 {
                let k = i + w.trailing_zeros() as usize;
                return if k < end { k - base } else { self.ny };
            }
            i = (i / 64 + 1) * 64;
        }
        self.ny
    }
}

/// The depth limit of a cell from its step ([`LayerPaint::depth_steps`]): none for 0.
fn step_limit(j: u16) -> f32 {
    if j == 0 {
        return f32::INFINITY;
    }
    #[allow(clippy::cast_possible_truncation, reason = "a depth in mm")]
    let limit = depth_limit(usize::from(j)) as f32;
    limit
}

/// A color's field at a cell, from the distance to its own sources (`mine`), the nearest other color's (`other`,
/// infinite when no other color has any) and the depth limit there: how much nearer its sources are than both. The cell
/// is the color's at 0 or more; 1 stands in where there is nothing to be nearer than.
fn field_value(mine: f32, other: f32, limit: f32) -> f32 {
    let closer = if other.is_finite() { other - mine } else { 1.0 };
    let reach = limit - mine;
    closer.min(if reach.is_finite() { reach } else { 1.0 })
}

/// A layer's fields kept near their boundaries ([`banded`]): per cell, a bit for each painted color set where its field
/// is at or above 0, and the top bit where its exact values are kept; those cells in order, and each painted color's
/// value there; and how many 2 by 2 squares each painted color's boundary passes through.
struct Band {
    signs: Vec<u8>,
    cells: Vec<u32>,
    values: Vec<Vec<f32>>,
    mixed: Vec<usize>,
}

impl Band {
    /// Painted color `j`'s field at cell `c`: exact in the band, its sign anywhere else.
    fn value(&self, j: usize, c: usize) -> Option<f32> {
        let m = *self.signs.get(c)?;
        Some(if m & 0x80 != 0 {
            let i = self.cells.binary_search(&u32::try_from(c).ok()?).ok()?;
            *self.values.get(j)?.get(i)?
        } else if m >> j & 1 == 1 {
            1.0
        } else {
            -1.0
        })
    }

    /// What the band takes beside the sign grid, bytes.
    fn bytes(&self) -> usize {
        let values: usize = self.values.iter().map(Vec::capacity).sum();
        self.cells.capacity().saturating_add(values).saturating_mul(4)
    }
}

/// A layer's fields without a full grid per color. Each color's distances are made a row at a time, all colors at once:
/// the nearest source up and down each column stands for the column pass of [`distance`] (exactly: see
/// [`BAND_MAX_ROWS`]), then the same row pass. A row's fields are kept as a sign per painted color and cell, and
/// exactly only in a band of one cell around where any of them changes sign (every cell of a 2 by 2 square whose signs
/// differ, the only cells whose values [`contour`] reads), and in the grid's two outer rings, where [`contour`] counts
/// the outermost ring as outside. `cols`: each color's sources; `painted`: the painted ones among them, by index;
/// `limit`: the depth limit's steps. `None` once `stop` says so.
#[allow(
    clippy::indexing_slicing,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "rows and columns stay inside the grid"
)]
fn banded(
    g: &Grid,
    cols: &[(u8, CellBits)],
    painted: &[usize],
    limit: &[u16],
    stop: Stop<'_>,
) -> Option<Band> {
    let (nx, ny, n) = (g.nx, g.ny, g.len());
    // A column with no source: the column pass gives the same values for every such column.
    let empty_column = {
        let line = vec![INF; ny];
        let mut out = vec![0.0f32; ny];
        squared_1d(&line, &mut out, &mut Envelope::new(ny));
        out
    };
    let r = g.r as f32;
    let mut above: Vec<Vec<usize>> = vec![vec![usize::MAX; nx]; cols.len()];
    let mut below: Vec<Vec<usize>> = cols
        .iter()
        .map(|(_, m)| (0..nx).map(|ix| m.next_set(ix, 0)).collect())
        .collect();
    let mut line = vec![0.0f32; nx];
    let mut scratch = Envelope::new(nx);
    let mut rows: Vec<Vec<f32>> = vec![vec![0.0; nx]; cols.len()];
    let mut prev: Vec<Vec<f32>> = vec![vec![0.0; nx]; painted.len()];
    let mut cur: Vec<Vec<f32>> = vec![vec![0.0; nx]; painted.len()];
    let mut band_prev = vec![false; nx];
    let mut band_cur = vec![false; nx];
    let mut band = Band {
        signs: vec![0; n],
        cells: Vec::new(),
        values: vec![Vec::new(); painted.len()],
        mixed: vec![0; painted.len()],
    };
    let edge = |i: usize, len: usize| i <= 1 || i + 2 >= len;
    let keep = |band: &mut Band, row: &[Vec<f32>], flags: &[bool], iy: usize| {
        for (ix, _) in flags.iter().enumerate().filter(|(_, f)| **f) {
            let c = iy * nx + ix;
            band.signs[c] |= 0x80;
            band.cells.push(c as u32);
            for (values, field) in band.values.iter_mut().zip(row) {
                values.push(field[ix]);
            }
        }
    };
    for (iy, &no_source) in empty_column.iter().enumerate() {
        if iy % STOP_ROWS == STOP_ROWS - 1 && stop() {
            return None;
        }
        for (t, (_, sources)) in cols.iter().enumerate() {
            for ix in 0..nx {
                if below[t][ix] == iy {
                    above[t][ix] = iy;
                    below[t][ix] = sources.next_set(ix, iy + 1);
                }
                let (up, down) = (above[t][ix], below[t][ix]);
                line[ix] = if up == usize::MAX && down >= ny {
                    no_source
                } else {
                    let k = if up == usize::MAX {
                        down - iy
                    } else if down >= ny {
                        iy - up
                    } else {
                        (iy - up).min(down - iy)
                    };
                    let k = k as f32;
                    k * k + 0.0
                };
            }
            squared_1d(&line, &mut rows[t], &mut scratch);
            for v in &mut rows[t] {
                *v = if *v >= INF { INF } else { v.sqrt() * r };
            }
        }
        for (j, &t) in painted.iter().enumerate() {
            for ix in 0..nx {
                let c = iy * nx + ix;
                let other = (0..cols.len())
                    .filter(|&u| u != t)
                    .map(|u| rows[u][ix])
                    .fold(f32::INFINITY, f32::min);
                let v = field_value(rows[t][ix], other, step_limit(limit[c]));
                cur[j][ix] = v;
                if v >= 0.0 {
                    band.signs[c] |= 1 << j;
                }
            }
        }
        let row_edge = edge(iy, ny);
        for (ix, b) in band_cur.iter_mut().enumerate() {
            *b = row_edge || edge(ix, nx);
        }
        if iy > 0 {
            for ix in 0..nx.saturating_sub(1) {
                let mut any = false;
                for (j, count) in band.mixed.iter_mut().enumerate() {
                    let s = [prev[j][ix], prev[j][ix + 1], cur[j][ix + 1], cur[j][ix]].map(|v| v >= 0.0);
                    if s.iter().any(|&x| x != s[0]) {
                        *count += 1;
                        any = true;
                    }
                }
                if any {
                    band_prev[ix] = true;
                    band_prev[ix + 1] = true;
                    band_cur[ix] = true;
                    band_cur[ix + 1] = true;
                }
            }
            keep(&mut band, &prev, &band_prev, iy - 1);
        }
        std::mem::swap(&mut prev, &mut cur);
        std::mem::swap(&mut band_prev, &mut band_cur);
    }
    if ny > 0 {
        keep(&mut band, &prev, &band_prev, ny - 1);
    }
    Some(band)
}

/// A layer's fields in full grids, for a layer past the band's limits ([`takes_band`]): a distance grid per color, then
/// a field grid per painted color.
#[allow(clippy::indexing_slicing, reason = "every grid has the grid's cells")]
fn full_fields(g: &Grid, cols: &[(u8, CellBits)], painted: &[usize], limit: &[u16]) -> Vec<Vec<f32>> {
    let dist: Vec<Vec<f32>> = cols.iter().map(|(_, m)| distance(g, m)).collect();
    painted
        .iter()
        .map(|&t| {
            (0..g.len())
                .map(|c| {
                    let other = (0..dist.len())
                        .filter(|&u| u != t)
                        .map(|u| dist[u][c])
                        .fold(f32::INFINITY, f32::min);
                    field_value(dist[t][c], other, step_limit(limit[c]))
                })
                .collect()
        })
        .collect()
}

/// The region where a field is at or above 0, its boundary straightened within a cell (the traced boundary follows the
/// grid's cells; straightened, it keeps no ripple for the walls to pinch small pockets off).
fn traced(g: &Grid, field: &dyn Fn(usize) -> Option<f32>) -> Shapes {
    #[allow(clippy::cast_possible_truncation, reason = "a grid cell in internal units")]
    let tol = (g.r * SCALE) as i64;
    let loops: Vec<Vec<IntPoint<i32>>> = contour(g, field)
        .into_iter()
        .map(|l| straightened(l, tol))
        .filter(|l| l.len() >= 3)
        .collect();
    loops_to_shapes(&loops)
}

impl LayerPaint<'_> {
    /// The heights between which a surface lies that layer `at` exposes: under it, down to the plane of the
    /// layer below (any depth for the first layer); or over it, up to the plane of the layer above.
    fn slab(&self, at: usize, top: bool) -> Option<(f64, f64)> {
        let z = self.plan.slice_z.get(at).copied()?;
        Some(if top {
            (z, self.plan.slice_z.get(at + 1).copied().unwrap_or(f64::INFINITY))
        } else {
            let below = at.checked_sub(1).and_then(|b| self.plan.slice_z.get(b).copied());
            (below.unwrap_or(f64::NEG_INFINITY), z)
        })
    }

    /// The longest color run along the outline that is absorbed, and the longest painted gap that is closed, mm:
    /// [`RUN_ABSORB`] and [`RUN_CLOSE`] at least, more with wider outer walls.
    fn run_limits(&self) -> (f64, f64) {
        let wall = 4.0 * f64::from(self.small.max(0)) / SCALE;
        (
            RUN_ABSORB.max(RUN_ABSORB_PER_WALL * wall),
            RUN_CLOSE.max(RUN_CLOSE_PER_WALL * wall),
        )
    }

    /// The layer's outline split by color: the part's own filament where nothing is painted, and
    /// each painted filament where paint reaches. Colors come from the walls (painted surfaces
    /// cut by the layer plane, reaching to the nearest wall of another color and, under an
    /// unpainted top or bottom surface, only as deep as the taper allows) and from painted top and
    /// bottom surfaces, flat or sloped (the area they expose, drawn in a little more on each layer
    /// below or above). Once `stop` says so, it ends early with the outline unsplit.
    pub(crate) fn split(&self) -> Vec<(u8, Shapes)> {
        let d = self.default_slot;
        let whole = || vec![(d, self.shapes.clone())];
        if self.shapes.is_empty() || self.facets.iter().all(|f| f.is_empty()) || (self.stop)() {
            return whole();
        }
        // Painted walls cut by the plane, and painted flat faces near this layer.
        let mut walls: BTreeMap<u8, Vec<Seg>> = BTreeMap::new();
        let top_shell = self.above.len();
        let bottom_shell = self.below.len();
        // Flat painted faces near this layer.
        let mut flat_tris: BTreeMap<FlatKey, Vec<Vec<IntPoint<i32>>>> = BTreeMap::new();
        for (i, (tri, state)) in self.facets.iter().flat_map(|f| f.iter()).enumerate() {
            if i % STOP_PIECES == STOP_PIECES - 1 && (self.stop)() {
                return whole();
            }
            let (tri, state) = (&tri, &state);
            let [a, b, c] = *tri;
            let Some(nz) = unit_nz(tri) else {
                continue;
            };
            if nz.abs() >= FLAT {
                // The layer of the face (the last one under a top, the first one over a bottom) and how far this
                // layer is from it.
                let first = self.plan.first_at_or_above(a[2]);
                let l = self.layer as usize;
                let top = nz > 0.0;
                let (s, ok) = if top {
                    let k = first.saturating_sub(1);
                    (k.wrapping_sub(l), k >= l && k - l < top_shell)
                } else {
                    (l.wrapping_sub(first), l >= first && l - first < bottom_shell)
                };
                if ok {
                    let ring: Vec<IntPoint<i32>> = [a, b, c]
                        .iter()
                        .map(|p| {
                            #[allow(clippy::cast_possible_truncation, reason = "a point inside the bed")]
                            IntPoint::new((p[0] * SCALE).round() as i32, (p[1] * SCALE).round() as i32)
                        })
                        .collect();
                    let mut ring = ring;
                    if crate::geom::area2_int(&ring) < 0 {
                        ring.reverse();
                    }
                    flat_tris.entry((*state, top, s)).or_default().push(ring);
                }
                continue;
            }
            // A sloped face is a top or bottom surface too: on each shell layer, the strip that layer exposes over
            // or under it is the piece of the face between that layer's plane and the next layer's.
            if nz.abs() > SLOPED {
                let top = nz > 0.0;
                let l = self.layer as usize;
                let (zlo, zhi) = (a[2].min(b[2]).min(c[2]), a[2].max(b[2]).max(c[2]));
                for s in 0..if top { top_shell } else { bottom_shell } {
                    let at = if top { l.checked_add(s) } else { l.checked_sub(s) };
                    let Some((lo, hi)) = at.and_then(|at| self.slab(at, top)) else {
                        break;
                    };
                    if zhi <= lo || zlo >= hi {
                        continue;
                    }
                    let ring = clip_slab(*tri, lo, hi);
                    if ring.len() >= 3 {
                        flat_tris.entry((*state, top, s)).or_default().push(ring);
                    }
                }
            }
            // A wall: the piece of the triangle the plane cuts.
            let z = self.z;
            let pts = [a, b, c];
            let mut cuts: Vec<(f64, f64)> = Vec::new();
            for k in 0..3 {
                let (Some(&p), Some(&q)) = (pts.get(k), pts.get((k + 1) % 3)) else {
                    continue;
                };
                if (p[2] > z) != (q[2] > z) {
                    let t = (z - p[2]) / (q[2] - p[2]);
                    cuts.push((p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t));
                }
            }
            if let [s, e] = cuts.as_slice() {
                walls.entry(*state).or_default().push((*s, *e));
            }
        }
        // A painted top or bottom: on its own layer, the face less what the layer beyond it covers; on the shell
        // layers beyond, the same face inside the outlines of every layer from it to this one, drawn in by one
        // step for each layer. Both are opened, so slivers narrower than a line go.
        let mut faces: BTreeMap<u8, Shapes> = BTreeMap::new();
        let mut shell: BTreeMap<u8, Shapes> = BTreeMap::new();
        // Every face of this layer, whatever its filament.
        let mut own: Shapes = Vec::new();
        // Per direction, by distance: this layer's outline inside every outline up to that far, drawn in a step
        // at a time.
        let mut limits: [Vec<Shapes>; 2] = [vec![self.shapes.clone()], vec![self.shapes.clone()]];
        // Per direction (below, above) and shell layer: where the surface exposed there is painted, a cell up to
        // a grid cell away included. Wall paint has no depth limit over it.
        let mut painted_surfaces: [Vec<Shapes>; 2] =
            [vec![Vec::new(); bottom_shell], vec![Vec::new(); top_shell]];
        for ((_, top, s), tris) in &flat_tris {
            if let Some(into) = painted_surfaces
                .get_mut(usize::from(*top))
                .and_then(|v| v.get_mut(*s))
            {
                into.extend(tris.iter().map(|r| vec![r.clone()]));
            }
        }
        for shapes in painted_surfaces.iter_mut().flatten() {
            if !shapes.is_empty() {
                if (self.stop)() {
                    return whole();
                }
                // The union without the specks and pinholes under a grid cell that faces meshed apart leave where they
                // meet, at the contour resolution. Grown in one pass with every point of a fine mesh, it crossed
                // itself too many times to finish.
                let cell = i64::from(crate::geom::mm(CELL));
                let area = perimeters::union_min_area(&[&*shapes], u64::try_from(cell * cell).unwrap_or(0));
                *shapes = perimeters::offset(&self.at_resolution(area), crate::geom::mm(CELL));
            }
        }
        for ((state, top, s), tris) in flat_tris {
            if (self.stop)() {
                return whole();
            }
            let mut work = || {
                let face = self.at_resolution(perimeters::union_all(&[&tris
                    .iter()
                    .map(|r| vec![r.clone()])
                    .collect::<Shapes>()]));
                let beyond = if top { self.above.get(s) } else { self.below.get(s) };
                self.opened(&match beyond {
                    Some(b) => perimeters::difference(&face, b),
                    None => face,
                })
            };
            // The face's own layer, where it is kept for every layer that reads it.
            let at = i64::try_from(s).ok().and_then(|s| {
                let l = i64::from(self.layer);
                u32::try_from(if top { l.saturating_add(s) } else { l - s }).ok()
            });
            let face = match (self.memo, at) {
                (Some((cache, part, cut)), Some(at)) => {
                    cache.face(part, at, cut, (state, top, self.small), &mut work)
                }
                _ => std::sync::Arc::new(work()),
            };
            if face.is_empty() {
                continue;
            }
            let area = if s == 0 {
                perimeters::intersection(&face, self.shapes)
            } else {
                let near = if top { self.above } else { self.below };
                let mut limit: &Shapes = &Vec::new();
                if let Some(steps) = limits.get_mut(usize::from(top)) {
                    while steps.len() <= s {
                        let inside = match (steps.last(), near.get(steps.len() - 1)) {
                            (Some(last), Some(o)) => perimeters::intersection(last, o),
                            _ => Vec::new(),
                        };
                        steps.push(perimeters::offset(&inside, -self.step));
                    }
                    limit = steps.get(s).unwrap_or(limit);
                }
                self.opened(&perimeters::intersection(&face, limit))
            };
            if !area.is_empty() {
                if s == 0 {
                    own = perimeters::union_all(&[&own, &area]);
                }
                let into = if s == 0 { &mut faces } else { &mut shell };
                let entry = into.entry(state).or_default();
                *entry = perimeters::union_all(&[entry, &area]);
            }
        }
        // The faces of this layer win over the shell beyond other layers' faces, and where colors meet there the
        // lower filament wins.
        for (state, more) in shell {
            let entry = faces.entry(state).or_default();
            *entry = perimeters::union_all(&[entry, &perimeters::difference(&more, &own)]);
        }
        let mut flat: Vec<(u8, Shapes)> = Vec::new();
        let mut taken: Shapes = Vec::new();
        for (state, area) in faces {
            let area = perimeters::difference(&area, &taken);
            if !area.is_empty() {
                taken = perimeters::union_all(&[&taken, &area]);
                flat.push((state, area));
            }
        }
        let mut colored: Vec<(u8, Shapes)> = Vec::new();
        if !walls.is_empty() {
            if (self.stop)() {
                return whole();
            }
            colored = self.voronoi(&walls, &painted_surfaces);
            // A voronoi that was told to stop gives no colors, which is no answer either.
            if (self.stop)() {
                return whole();
            }
        }
        // Painted tops and bottoms win over the colors of the walls.
        if !taken.is_empty() {
            for (_, have) in &mut colored {
                *have = perimeters::difference(have, &taken);
            }
        }
        for (state, shapes) in flat {
            match colored.iter_mut().find(|(s, _)| *s == state) {
                Some((_, have)) => *have = perimeters::union_all(&[have, &shapes]),
                None => colored.push((state, shapes)),
            }
        }
        colored.retain(|(_, s)| !s.is_empty());
        if colored.is_empty() {
            return whole();
        }
        let mut rest = self.shapes.clone();
        // Two colors on the same ground: the higher filament wins, as for overlapping parts.
        crate::sorting::sort_by_key(&mut colored, |(s, _)| *s);
        let mut raw: Vec<(u8, Shapes)> = Vec::new();
        for (state, shapes) in colored.into_iter().rev() {
            let piece = perimeters::intersection(&shapes, &rest);
            rest = perimeters::difference(&rest, &piece);
            if !piece.is_empty() {
                raw.push((state, piece));
            }
        }
        if !rest.is_empty() {
            match raw.iter_mut().find(|(s, _)| *s == d) {
                Some((_, have)) => *have = perimeters::union_all(&[have, &rest]),
                None => raw.push((d, rest)),
            }
        }
        settle_slivers(raw, d)
    }

    /// `shapes` at the contour resolution, like the layer's outlines. A union of mesh triangles keeps every edge of
    /// the mesh as a point; without the session's resolution (a split made on its own) it is left as it is.
    fn at_resolution(&self, shapes: Shapes) -> Shapes {
        let Some((_, _, (resolution, _, _))) = self.memo else {
            return shapes;
        };
        shapes
            .iter()
            .map(|s| {
                s.iter()
                    .map(|ring| perimeters::simplify_ring(ring, resolution))
                    .filter(|ring| ring.len() >= 3)
                    .collect::<Vec<_>>()
            })
            .filter(|s| !s.is_empty())
            .collect()
    }

    /// `area` without the pieces narrower than twice `small` (an opening) and without specks.
    fn opened(&self, area: &Shapes) -> Shapes {
        if self.small <= 0 || area.is_empty() {
            return perimeters::union_min_area(&[area], SPECK);
        }
        let area = perimeters::offset(&perimeters::offset(area, -self.small), self.small);
        perimeters::union_min_area(&[&area], SPECK)
    }

    /// The depth limit's step per cell under unpainted top and bottom surfaces: `j` where the nearest shell layer the cell
    /// is exposed to is `j` layers away (its limit is [`depth_limit`]`(j)`, [`step_limit`]), unless that surface is
    /// painted there; 0 where there is none. `surfaces` holds, per direction (below, above) and shell layer, where the
    /// surface exposed there is painted.
    fn depth_steps(&self, g: &Grid, surfaces: &[Vec<Shapes>; 2]) -> Vec<u16> {
        let n = g.len();
        let mut limit = vec![0u16; n];
        let apply = |limit: &mut Vec<u16>, layers: &[Shapes], painted: &[Shapes]| {
            // Cells outside the outline count as exposed, so a region stops at the outline.
            let mut open = vec![true; n];
            for (i, beyond) in layers.iter().enumerate() {
                let here = fill(g, beyond);
                let over_paint = painted.get(i).filter(|p| !p.is_empty()).map(|p| fill(g, p));
                // The limit grows with the step, so the nearest layer's step is the least.
                let j = u16::try_from(i + 1).unwrap_or(u16::MAX);
                for (c, ((o, h), l)) in open.iter_mut().zip(&here).zip(limit.iter_mut()).enumerate() {
                    if *o && !*h {
                        *o = false;
                        if !over_paint
                            .as_ref()
                            .is_some_and(|p| p.get(c).copied().unwrap_or(false))
                            && (*l == 0 || j < *l)
                        {
                            *l = j;
                        }
                    }
                }
            }
        };
        let [below, above] = surfaces;
        if !self.above.is_empty() {
            apply(&mut limit, self.above, above);
        }
        if !self.below.is_empty() {
            apply(&mut limit, self.below, below);
        }
        if !self.above.is_empty() || !self.below.is_empty() {
            edge_limits(g, &fill(g, self.shapes), &mut limit);
        }
        limit
    }

    /// Regions painted on the walls: each cell of the layer takes the color of the nearest wall
    /// (painted or not), within the depth an unpainted top or bottom surface allows. `surfaces` holds,
    /// per direction (below, above) and shell layer, where the surface exposed there is painted. Nothing once `stop`
    /// says so.
    #[allow(
        clippy::indexing_slicing,
        reason = "outline point indexes are taken modulo the point count"
    )]
    fn voronoi(&self, walls: &BTreeMap<u8, Vec<Seg>>, surfaces: &[Vec<Shapes>; 2]) -> Vec<(u8, Shapes)> {
        let Some(b) = perimeters::bounds(self.shapes) else {
            return Vec::new();
        };
        let g = Grid::new([
            f64::from(b[0]) / SCALE,
            f64::from(b[1]) / SCALE,
            f64::from(b[2]) / SCALE,
            f64::from(b[3]) / SCALE,
        ]);
        // The grids below are megabytes each on a big layer, and the layers are cut side by side: past the budget, a
        // layer waits for others to finish theirs (the bytes are the same, only when it runs changes).
        // The painted segments by cell (`near` below) count too ([`NEAR_STEP`] for each step of half a cell).
        let near_bytes: usize = walls
            .values()
            .flatten()
            .map(|&(a, e)| {
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a step count"
                )]
                let steps = ((e.0 - a.0).m_hypot(e.1 - a.1) / (g.r * 0.5)).ceil().max(1.0) as usize;
                steps + 1
            })
            .sum::<usize>()
            .saturating_mul(NEAR_STEP);
        let colors = walls.len() + usize::from(!walls.contains_key(&self.default_slot));
        let shells = !self.above.is_empty() || !self.below.is_empty();
        let painted_surface = surfaces.iter().flatten().any(|s| !s.is_empty());
        let band = takes_band(g.ny, colors);
        let top = grid_bytes(g.nx, g.ny, colors, shells, painted_surface, band).saturating_add(near_bytes);
        let mut held = GRIDS.hold(top, grid_cap);
        // A layer may have waited for the others' grids above.
        if (self.stop)() {
            return Vec::new();
        }
        // Sources: the outline, each stretch in the color painted on it (paint off the outline does not count),
        // with short runs absorbed and short painted gaps closed, loop by loop.
        // Painted segments by the grid cells they pass through, for looking up the ones near a point.
        let mut near: std::collections::HashMap<usize, Vec<(u8, Seg)>> = std::collections::HashMap::new();
        for (state, segs) in walls {
            for &(a, e) in segs {
                let len = (e.0 - a.0).m_hypot(e.1 - a.1);
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a step count"
                )]
                let steps = (len / (g.r * 0.5)).ceil().max(1.0) as usize;
                let mut last = usize::MAX;
                for k in 0..=steps {
                    #[allow(clippy::cast_precision_loss, reason = "a step count")]
                    let t = k as f64 / steps as f64;
                    if let Some(c) = g.cell(a.0 + (e.0 - a.0) * t, a.1 + (e.1 - a.1) * t)
                        && c != last
                    {
                        near.entry(c).or_default().push((*state, (a, e)));
                        last = c;
                    }
                }
            }
        }
        // The painted color at a point of the outline: that of the nearest painted segment the point lies along
        // (projecting inside it, within a cell of it: the outline is simplified and closed, the cut is not), else the part's own.
        let tol = g.r;
        let color_at = |x: f64, y: f64| -> u8 {
            let Some(c) = g.cell(x, y) else {
                return self.default_slot;
            };
            let (cx, cy) = (c % g.nx, c / g.nx);
            let mut best = (f64::INFINITY, self.default_slot);
            for yy in cy.saturating_sub(1)..=(cy + 1).min(g.ny - 1) {
                for xx in cx.saturating_sub(1)..=(cx + 1).min(g.nx - 1) {
                    for (st, (a, e)) in near.get(&(yy * g.nx + xx)).into_iter().flatten() {
                        let (dx, dy) = (e.0 - a.0, e.1 - a.1);
                        let l2 = dx * dx + dy * dy;
                        if l2 <= 0.0 {
                            continue;
                        }
                        let t = ((x - a.0) * dx + (y - a.1) * dy) / l2;
                        if !(0.0..=1.0).contains(&t) {
                            continue;
                        }
                        let d = (x - a.0 - t * dx).m_hypot(y - a.1 - t * dy);
                        if d <= tol && d < best.0 {
                            best = (d, *st);
                        }
                    }
                }
            }
            best.1
        };
        if (self.stop)() {
            return Vec::new();
        }
        let (absorb, close) = self.run_limits();
        let mut sources: BTreeMap<u8, CellBits> = BTreeMap::new();
        // Painted walls away from the outline (where parts of one object meet inside it) are sources as they
        // are; on the outline, the cleaned runs below stand for them.
        let mut on_outline = CellBits::new(&g);
        for ring in self.shapes.iter().flatten() {
            let n = ring.len();
            for k in 0..n {
                if let (Some(&a), Some(&b)) = (ring.get(k), ring.get((k + 1) % n)) {
                    stamp(&g, &mut on_outline, to_mm(a), to_mm(b));
                }
            }
        }
        let by_outline = |c: usize| {
            let (cx, cy) = (c % g.nx, c / g.nx);
            (cy.saturating_sub(1)..=(cy + 1).min(g.ny - 1)).any(|yy| {
                (cx.saturating_sub(1)..=(cx + 1).min(g.nx - 1)).any(|xx| on_outline.get(yy * g.nx + xx))
            })
        };
        for (state, segs) in walls {
            let mut mask = CellBits::new(&g);
            for &(a, e) in segs {
                stamp(&g, &mut mask, a, e);
            }
            if mask.cells().any(|c| !by_outline(c)) {
                let into = sources.entry(*state).or_insert_with(|| CellBits::new(&g));
                for c in mask.cells().filter(|&c| !by_outline(c)) {
                    into.set(c);
                }
            }
        }
        for ring in self.shapes.iter().flatten() {
            if (self.stop)() {
                return Vec::new();
            }
            // Points every half cell around the loop, each with its color and the length it stands for.
            let mut pts: Vec<(f64, f64)> = Vec::new();
            let n = ring.len();
            for k in 0..n {
                let (Some(&a), Some(&b)) = (ring.get(k), ring.get((k + 1) % n)) else {
                    continue;
                };
                let (a, e) = (to_mm(a), to_mm(b));
                let len = (e.0 - a.0).m_hypot(e.1 - a.1);
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a step count"
                )]
                let steps = (len / (g.r * 0.5)).ceil().max(1.0) as usize;
                for i in 0..steps {
                    #[allow(clippy::cast_precision_loss, reason = "a step count")]
                    let t = i as f64 / steps as f64;
                    pts.push((a.0 + (e.0 - a.0) * t, a.1 + (e.1 - a.1) * t));
                }
            }
            let m = pts.len();
            if m == 0 {
                continue;
            }
            let mut colors: Vec<u8> = pts.iter().map(|&(x, y)| color_at(x, y)).collect();
            let lens: Vec<f64> = (0..m)
                .map(|i| {
                    let (a, b) = (pts[i], pts[(i + 1) % m]);
                    (b.0 - a.0).m_hypot(b.1 - a.1)
                })
                .collect();
            clean_runs(&mut colors, &lens, self.default_slot, absorb, close);
            let point_colors = colors;
            for i in 0..m {
                let mask = sources
                    .entry(point_colors[i])
                    .or_insert_with(|| CellBits::new(&g));
                stamp(&g, mask, pts[i], pts[(i + 1) % m]);
            }
        }
        drop(on_outline);
        // In filament order already (a map's order). Each color's field reads the distance to its own sources and to the
        // nearest of the others'; the part's own filament gets none.
        let cols: Vec<(u8, CellBits)> = sources.into_iter().filter(|(_, m)| m.any()).collect();
        let painted: Vec<usize> = (0..cols.len())
            .filter(|&t| cols[t].0 != self.default_slot)
            .collect();
        if painted.is_empty() {
            return Vec::new();
        }
        let states: Vec<u8> = painted.iter().map(|&t| cols[t].0).collect();
        if (self.stop)() {
            return Vec::new();
        }
        let limit = self.depth_steps(&g, surfaces);
        if (self.stop)() {
            return Vec::new();
        }
        let mut out = Vec::new();
        if band {
            let Some(kept) = banded(&g, &cols, &painted, &limit, self.stop) else {
                return Vec::new();
            };
            // The same layer in full grids, for the tests to hold the band to.
            #[cfg(test)]
            let full = full_fields(&g, &cols, &painted, &limit);
            drop((cols, limit));
            let mixed = kept.mixed.iter().copied().max().unwrap_or(0);
            held.grow(
                band_bytes(g.nx, g.ny, colors, kept.bytes(), mixed)
                    .saturating_add(near_bytes)
                    .saturating_sub(top),
            );
            for (j, state) in states.iter().enumerate() {
                if (self.stop)() {
                    return Vec::new();
                }
                let shapes = traced(&g, &|c| kept.value(j, c));
                if !shapes.is_empty() {
                    out.push((*state, shapes));
                }
            }
            #[cfg(test)]
            {
                let whole: Vec<(u8, Shapes)> = states
                    .iter()
                    .zip(&full)
                    .map(|(s, f)| (*s, traced(&g, &|c| f.get(c).copied())))
                    .filter(|(_, s)| !s.is_empty())
                    .collect();
                let count = if whole == out { &BAND_SAME } else { &BAND_DIFFERS };
                count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        } else {
            let fields = full_fields(&g, &cols, &painted, &limit);
            drop((cols, limit));
            for (state, field) in states.iter().zip(&fields) {
                if (self.stop)() {
                    return Vec::new();
                }
                let shapes = traced(&g, &|c| field.get(c).copied());
                if !shapes.is_empty() {
                    out.push((*state, shapes));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::float_cmp,
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "test points are small and exact"
    )]
    use super::*;

    /// Pieces kept in the object's frame read back as the same mm values as pieces placed when they were read, in the
    /// same order, at half the bytes.
    #[test]
    fn placed_pieces_read_as_their_corners_in_mm() {
        let file = [
            PaintFacet {
                v: [[0.1, 0.2, 0.3], [1.7, -2.25, 0.5], [3.3, 4.1, 9.9]],
                state: 2,
            },
            PaintFacet {
                v: [[-5.5, 0.0, 1.0], [2.0, 2.0, 2.0], [0.333, 0.667, 0.999]],
                state: 1,
            },
            PaintFacet {
                v: [[7.0, 8.0, 9.0], [7.5, 8.5, 9.0], [7.0, 8.5, 9.5]],
                state: 2,
            },
        ];
        // a turn about z, a scale and a move, column-major
        let t: [f64; 16] = [
            0.8, 0.6, 0.0, 0.0, -0.6, 0.8, 0.0, 0.0, 0.0, 0.0, 1.25, 0.0, 128.3, 97.1, 0.0, 1.0,
        ];
        let placed = Facets::placed(&file, &t);
        let mm: Vec<([[f64; 3]; 3], u8)> = file
            .iter()
            .map(|f| (f.v.map(|p| crate::plate::PlateObject::apply_with(&t, p)), f.state))
            .collect();
        assert_eq!(placed.iter().collect::<Vec<_>>(), mm);
        assert_eq!(placed.len(), 3);
        assert_eq!(placed.states().collect::<Vec<_>>(), [2, 1, 2]);
        let twos = placed.with_state(2);
        assert_eq!(twos.iter().collect::<Vec<_>>(), [mm[0], mm[2]]);
        let as_mm = Facets::from(mm.clone());
        assert_eq!(as_mm.iter().collect::<Vec<_>>(), mm);
        assert_eq!(as_mm.with_state(1).iter().collect::<Vec<_>>(), [mm[1]]);
        assert!(Facets::default().is_empty());
        // Read in place from the second part of a mesh, the pieces are the ones a copy of them gives.
        let part = |paint: &[PaintFacet]| crate::mesh::MeshPart {
            paint: paint.to_vec(),
            fuzzy_paint: paint[1..].to_vec(),
            ..crate::mesh::MeshPart::default()
        };
        let mesh = std::sync::Arc::new(crate::mesh::Mesh {
            parts: vec![part(&file[..1]), part(&file)],
            ..crate::mesh::Mesh::default()
        });
        let color = Facets::of_part(&mesh, 1, |p| &p.paint, &t);
        assert_eq!(color.iter().collect::<Vec<_>>(), mm);
        assert_eq!(color.states().collect::<Vec<_>>(), [2, 1, 2]);
        assert_eq!(color.with_state(2).iter().collect::<Vec<_>>(), [mm[0], mm[2]]);
        let fuzzy = Facets::of_part(&mesh, 1, |p| &p.fuzzy_paint, &t);
        assert_eq!(fuzzy.iter().collect::<Vec<_>>(), mm[1..]);
        assert_eq!(
            std::sync::Arc::strong_count(&mesh),
            3,
            "the pieces are not copied"
        );
        assert_eq!(
            std::mem::size_of::<PaintFacet>() * 2,
            std::mem::size_of::<([[f64; 3]; 3], u8)>()
        );
    }

    #[test]
    fn the_grid_budget_spaces_layers_out_past_its_cap() {
        static B: GridBudget = GridBudget {
            held: std::sync::Mutex::new(0),
            freed: std::sync::Condvar::new(),
            most: std::sync::atomic::AtomicUsize::new(0),
        };
        // A cap just past the floor: three layers of a third of the floor each fit, a fourth waits.
        let cap = GRID_FLOOR + 1;
        let third = GRID_FLOOR / 3;
        let held = || *B.held.lock().unwrap();
        let first = B.hold(third, || cap);
        let second = B.hold(third, || cap);
        let last = B.hold(third, || cap);
        assert_eq!(held(), 3 * third);
        // A fourth layer does not fit beside them, so it waits until one lets go. The wait is checked from the state
        // alone: nothing here depends on how the threads are scheduled, and only a budget that failed to space the
        // layer out could let it in early.
        let got = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            let fourth = s.spawn(|| {
                let _h = B.hold(third, || cap);
                got.store(true, std::sync::atomic::Ordering::SeqCst);
            });
            std::thread::sleep(std::time::Duration::from_millis(100));
            assert!(
                !got.load(std::sync::atomic::Ordering::SeqCst),
                "the fourth layer ran past the cap"
            );
            assert_eq!(held(), 3 * third);
            drop(first);
            fourth.join().unwrap();
            assert!(got.load(std::sync::atomic::Ordering::SeqCst));
        });
        let most = B.most.load(std::sync::atomic::Ordering::Relaxed);
        assert!(most <= cap, "{most} > {cap}");
        assert_eq!(most, 3 * third);
        drop((second, last));
        assert_eq!(held(), 0);
        // One layer over the cap alone still runs.
        drop(B.hold(2 * cap, || cap));
    }

    const TRI: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [20.0, 0.0, 0.0], [20.0, 20.0, 0.0]];

    fn area(f: &PaintFacet) -> f32 {
        let [a, b, c] = f.v;
        ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).abs() / 2.0
    }

    #[test]
    fn a_whole_triangle_and_the_extended_states() {
        assert_eq!(
            decode("4", TRI).iter().map(|f| f.state).collect::<Vec<_>>(),
            vec![1]
        );
        assert_eq!(decode("8", TRI)[0].state, 2);
        assert_eq!(decode("0C", TRI)[0].state, 3);
        assert_eq!(decode("1C", TRI)[0].state, 4);
        assert_eq!(decode("2C", TRI)[0].state, 5);
        // Unpainted, and text that is not hex.
        assert!(decode("0", TRI).is_empty());
        assert!(decode("zz", TRI).is_empty());
        assert!(decode("", TRI).is_empty());
        // A split that runs out of codes gives nothing.
        assert!(decode("1", TRI).is_empty());
    }

    #[test]
    fn filament_18_reads_from_two_codes_after_the_leaf() {
        let states = |t: &str| decode(t, TRI).iter().map(|f| f.state).collect::<Vec<_>>();
        assert_eq!(states("EC"), vec![17]);
        assert_eq!(states("0FC"), vec![18]);
        // 17 and 18 side by side in one split, in the order the text holds them.
        assert_eq!(states("EC0FC1"), vec![18, 17]);
        // A whole text of FC, as files saved before this wrote 18, still reads 18.
        assert_eq!(states("FC"), vec![18]);
    }

    #[test]
    fn every_filament_to_32_reads_and_past_it_is_unpainted() {
        let states = |t: &str| decode(t, TRI).iter().map(|f| f.state).collect::<Vec<_>>();
        for (text, state) in [
            ("DC", 16),
            ("EC", 17),
            ("0FC", 18),
            ("1FC", 19),
            ("2FC", 20),
            ("DFC", 31),
            ("EFC", 32),
        ] {
            assert_eq!(states(text), vec![state], "{text}");
            assert!(is_valid(text), "{text}");
        }
        // 33 reads, as unpainted.
        assert!(is_valid("0FFC"));
        assert!(states("0FFC").is_empty());
        // Trees with 19, 32 and 31 in them.
        assert_eq!(states("01FC9"), vec![19]);
        assert_eq!(states("2C0EFC43"), vec![1, 32, 5]);
        assert_eq!(states("0FC0C10DFC6"), vec![31, 3, 18]);
    }

    #[test]
    fn slic3rpe_texts_read_as_the_same_paint() {
        for (escape, run) in [
            ("4", "4"),
            ("DC", "DC"),
            ("00EC", "EC"),
            ("01EC", "0FC"),
            ("02EC", "1FC"),
            ("0FEC", "EFC"),
            ("FC", "0FC"),
            ("002EC9", "01FC9"),
            ("2C00FEC43", "2C0EFC43"),
            ("01EC0C100EEC6", "0FC0C10DFC6"),
            ("00EC01EC1", "EC0FC1"),
            // 33 in a split: that half unpainted.
            ("10EC41", "041"),
        ] {
            assert_eq!(escape_to_run(escape).as_deref(), Some(run), "{escape}");
        }
        // 33 and 255 on a whole triangle: unpainted, so no text.
        assert_eq!(escape_to_run("10EC"), None);
        assert_eq!(escape_to_run("EEEC"), None);
        // Codes past the tree are left out of the rewrite.
        assert_eq!(escape_to_run("1FC").as_deref(), Some("0FC"));
        for bad in ["EC", "0EC", "00ec", "4 4", ""] {
            assert_eq!(escape_to_run(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_text_that_runs_out_or_is_lower_case_does_not_read() {
        for text in ["0fc", "dc", "0fC", "c", "C", "FFC", "1", "FC1"] {
            assert!(decode(text, TRI).is_empty(), "{text}");
            assert!(!is_valid(text), "{text}");
        }
        // Codes past a whole tree are ignored.
        let states = |t: &str| decode(t, TRI).iter().map(|f| f.state).collect::<Vec<_>>();
        assert_eq!(states("48"), vec![2]);
        assert_eq!(states("02EC"), vec![17]);
        assert!(is_valid("48") && is_valid("4444443"));
    }

    /// The mesh tools read paint texts with their own copy of this reading (`sx_geom::paint_tree`); both must give the
    /// same pieces, so a picture or a paint target matches what slices.
    #[cfg(feature = "import")]
    #[test]
    fn the_mesh_tools_read_paint_texts_alike() {
        let tri64 = TRI.map(|p| p.map(f64::from));
        for text in [
            "4",
            "8",
            "0C",
            "1C",
            "2C",
            "481",
            "485",
            "489",
            "1C0C843",
            "88083",
            "0C01",
            "8048C4C3",
            "4444443",
            "zz",
            "",
            "1",
            "C3",
            "EC",
            "0FC",
            "FC",
            "1FC",
            "EFC",
            "0FFC",
            "01FC9",
            "2C0EFC43",
            "0FC0C10DFC6",
            "EC0FC1",
            "0FFC41",
            "0fc",
            "48",
            "FFC",
            "02EC",
        ] {
            let ours: Vec<([[f32; 3]; 3], u8)> = decode(text, TRI).iter().map(|f| (f.v, f.state)).collect();
            let theirs: Vec<([[f32; 3]; 3], u8)> = sx_geom::paint_tree::leaves(text, tri64)
                .unwrap_or_default()
                .into_iter()
                .filter(|(_, s)| *s > 0)
                .map(|(v, s)| (v.map(|p| p.map(|c| c as f32)), s))
                .collect();
            assert_eq!(ours, theirs, "{text}");
        }
    }

    #[test]
    fn one_split_side_halves_the_triangle_as_orca_prints_it() {
        // Special corner 0 splits the side opposite it: children (p0, mid, p2) then (p0, p1, mid).
        let both = decode("481", TRI);
        assert_eq!(both.len(), 2);
        let first = both.iter().find(|f| f.state == 2).unwrap();
        // The child next to the special corner and the far corner: (0,0) (20,10) (20,20).
        assert!(first.v.iter().any(|p| p[0] == 20.0 && p[1] == 10.0));
        assert!(first.v.iter().any(|p| p[0] == 20.0 && p[1] == 20.0));
        assert!((area(first) - 100.0).abs() < 1e-3);
        // Special corner 1 splits the other side, so the same first child moves.
        let moved = decode("485", TRI);
        let first = moved.iter().find(|f| f.state == 2).unwrap();
        assert!(first.v.iter().any(|p| p[0] == 10.0 && p[1] == 10.0), "{first:?}");
    }

    #[test]
    fn three_split_sides_make_four_children_that_add_up() {
        // Center, then the corners; states 1 to 4.
        let all = decode("1C0C843", TRI);
        assert_eq!(all.len(), 4);
        let total: f32 = all.iter().map(area).sum();
        assert!((total - 200.0).abs() < 1e-3);
        // The center child is a quarter of the triangle.
        let center = all.iter().find(|f| f.state == 1).unwrap();
        assert!((area(center) - 50.0).abs() < 1e-3);
    }

    #[test]
    fn nested_splits_partition_the_triangle() {
        // Root splits one side, its first child splits again.
        let all = decode("1C0C811", TRI);
        assert_eq!(all.len(), 3);
        let total: f32 = all.iter().map(area).sum();
        assert!((total - 200.0).abs() < 1e-3, "{total}");
        // The second split runs from the middle of the first child's far side.
        let two = all.iter().find(|f| f.state == 2).unwrap();
        assert!(two.v.iter().any(|p| p[0] == 10.0 && p[1] == 10.0));
    }

    fn square(x0: f64, y0: f64, x1: f64, y1: f64) -> Shapes {
        let p = |x: f64, y: f64| IntPoint::new((x * SCALE) as i32, (y * SCALE) as i32);
        vec![vec![vec![p(x0, y0), p(x1, y0), p(x1, y1), p(x0, y1)]]]
    }

    fn area_mm2(shapes: &Shapes) -> f64 {
        shapes
            .iter()
            .flat_map(|s| s.iter().enumerate())
            .map(|(i, r)| {
                let a = crate::geom::area2_int(r) as f64 / 2.0 / SCALE / SCALE;
                if i == 0 { a.abs() } else { -a.abs() }
            })
            .sum()
    }

    fn contains(shapes: &Shapes, x: f64, y: f64) -> bool {
        let g = Grid::new([x - 1.0, y - 1.0, x + 1.0, y + 1.0]);
        let mask = fill(&g, shapes);
        g.cell(x, y).is_some_and(|c| mask[c])
    }

    /// A 20 mm square column with its right face painted: the paint fills the wedge nearest that face.
    #[test]
    fn a_painted_wall_takes_the_wedge_nearest_it() {
        let plan = LayerPlan::new(10.0, 0.2, 0.2);
        let outline = square(118.0, 118.0, 138.0, 138.0);
        let facets: Facets = Facets::Mm(vec![
            (
                [[138.0, 118.0, 0.0], [138.0, 138.0, 0.0], [138.0, 138.0, 10.0]],
                2,
            ),
            (
                [[138.0, 118.0, 0.0], [138.0, 138.0, 10.0], [138.0, 118.0, 10.0]],
                2,
            ),
        ]);
        let above = vec![outline.clone(); 5];
        let below = vec![outline.clone(); 3];
        let ctx = LayerPaint {
            default_slot: 1,
            shapes: &outline,
            layer: 20,
            z: plan.slice_z[20],
            plan: &plan,
            above: &above,
            below: &below,
            facets: &[&facets],
            step: 7_970,
            small: 1_050,
            memo: None,
            stop: GO_ON,
        };
        let parts = ctx.split();
        let colored = parts.iter().find(|(s, _)| *s == 2).map(|(_, s)| s).unwrap();
        let plain = parts.iter().find(|(s, _)| *s == 1).map(|(_, s)| s).unwrap();
        // The wedge between the two diagonals from the face's corners: a quarter of the square.
        assert!((area_mm2(colored) - 100.0).abs() < 4.0, "{}", area_mm2(colored));
        assert!(contains(colored, 137.5, 128.0) && contains(colored, 137.5, 119.0));
        assert!(!contains(colored, 120.0, 128.0) && contains(plain, 120.0, 128.0));
        assert!((area_mm2(colored) + area_mm2(plain) - 400.0).abs() < 1.0);
        let b = perimeters::bounds(colored).unwrap();
        assert!(f64::from(b[2]) / SCALE <= 138.0 + 1e-3, "{b:?}");
        eprintln!("colored bounds {b:?}");
    }

    /// A 20 mm square column painted on two faces that meet, then on every face (no outline left in the part's own
    /// filament): each color takes the wedges nearest its faces.
    #[test]
    fn each_color_takes_the_wedges_nearest_its_faces() {
        // A face's two triangles, each with its filament.
        type Face = [([[f64; 3]; 3], u8); 2];
        let plan = LayerPlan::new(10.0, 0.2, 0.2);
        let outline = square(118.0, 118.0, 138.0, 138.0);
        let face = |a: [f64; 2], b: [f64; 2], state: u8| {
            [
                ([[a[0], a[1], 0.0], [b[0], b[1], 0.0], [b[0], b[1], 10.0]], state),
                ([[a[0], a[1], 0.0], [b[0], b[1], 10.0], [a[0], a[1], 10.0]], state),
            ]
        };
        let right = face([138.0, 118.0], [138.0, 138.0], 2);
        let left = face([118.0, 138.0], [118.0, 118.0], 3);
        let front = face([118.0, 118.0], [138.0, 118.0], 3);
        let back = face([138.0, 138.0], [118.0, 138.0], 3);
        let above = vec![outline.clone(); 5];
        let below = vec![outline.clone(); 3];
        let split = |faces: &[&Face]| {
            let facets = Facets::Mm(faces.iter().flat_map(|f| f.iter().copied()).collect());
            LayerPaint {
                default_slot: 1,
                shapes: &outline,
                layer: 20,
                z: plan.slice_z[20],
                plan: &plan,
                above: &above,
                below: &below,
                facets: &[&facets],
                step: 7_970,
                small: 1_050,
                memo: None,
                stop: GO_ON,
            }
            .split()
        };
        let area = |parts: &[(u8, Shapes)], slot: u8| -> f64 {
            parts
                .iter()
                .filter(|(s, _)| *s == slot)
                .map(|(_, sh)| area_mm2(sh))
                .sum()
        };
        let two = split(&[&right, &back]);
        for (slot, want) in [(2, 100.0), (3, 100.0), (1, 200.0)] {
            let got = area(&two, slot);
            assert!((got - want).abs() < 4.0, "{slot}: {got}");
        }
        let all = split(&[&right, &left, &front, &back]);
        for (slot, want) in [(2, 100.0), (3, 300.0), (1, 0.0)] {
            let got = area(&all, slot);
            assert!((got - want).abs() < 4.0, "{slot}: {got}");
        }
        // Painted one filament on every face, no strip of the part's own filament is left along any edge of the
        // outline: such a strip prints nothing, but the layer is planned as printing that filament.
        let one = split(&[&face([138.0, 118.0], [138.0, 138.0], 3), &left, &front, &back]);
        assert_eq!(
            one.len(),
            1,
            "{:?}",
            one.iter().map(|(s, sh)| (*s, area_mm2(sh))).collect::<Vec<_>>()
        );
        assert!((area(&one, 3) - 400.0).abs() < 1e-6, "{}", area(&one, 3));
    }

    /// A painted overhang is a bottom surface in its own color: each layer's strip over it takes the paint, where
    /// an unpainted bottom (here the bed face under a painted upright side) still holds wall paint back on the
    /// layers over it, and a top surface still does under it.
    #[test]
    fn a_painted_overhang_keeps_its_color_and_an_unpainted_bottom_holds_wall_paint_back() {
        let plan = LayerPlan::new(10.0, 0.2, 0.2);
        // The right side leans out 2 mm per mm of height, painted filament 2: every layer overhangs the one
        // below by about 0.4 mm there.
        let right = |z: f64| 136.0 + 2.0 * z;
        let outline_at = |k: usize| square(118.0, 118.0, right(plan.slice_z[k]), 138.0);
        let leaning: Facets = Facets::Mm(vec![
            (
                [
                    [136.0, 118.0, 0.0],
                    [136.0, 138.0, 0.0],
                    [right(10.0), 138.0, 10.0],
                ],
                2,
            ),
            (
                [
                    [136.0, 118.0, 0.0],
                    [right(10.0), 138.0, 10.0],
                    [right(10.0), 118.0, 10.0],
                ],
                2,
            ),
        ]);
        let above: Vec<Shapes> = (4..9).map(outline_at).collect();
        let below: Vec<Shapes> = (0..3).rev().map(outline_at).collect();
        let outline = outline_at(3);
        let ctx = LayerPaint {
            default_slot: 1,
            shapes: &outline,
            layer: 3,
            z: plan.slice_z[3],
            plan: &plan,
            above: &above,
            below: &below,
            facets: &[&leaning],
            step: 7_970,
            small: 1_050,
            memo: None,
            stop: GO_ON,
        };
        let parts = ctx.split();
        let colored = parts
            .iter()
            .find(|(s, _)| *s == 2)
            .map(|(_, s)| s.clone())
            .unwrap_or_default();
        let edge = right(plan.slice_z[3]);
        // The strip over the layer below, and the wedge of wall paint behind it.
        assert!(contains(&colored, edge - 0.2, 128.0), "{parts:?}");
        assert!(contains(&colored, edge - 0.6, 128.0) && contains(&colored, edge - 0.2, 120.0));
        assert!(area_mm2(&colored) > 40.0, "{}", area_mm2(&colored));

        // An upright painted side over an unpainted bed face: no paint on the first layer.
        let outline = square(118.0, 118.0, 138.0, 138.0);
        let upright: Facets = Facets::Mm(vec![
            (
                [[138.0, 118.0, 0.0], [138.0, 138.0, 0.0], [138.0, 138.0, 10.0]],
                2,
            ),
            (
                [[138.0, 118.0, 0.0], [138.0, 138.0, 10.0], [138.0, 118.0, 10.0]],
                2,
            ),
        ]);
        let column = vec![outline.clone(); 5];
        let none = vec![Vec::new(); 3];
        let at = |layer: u32, above: &[Shapes], below: &[Shapes]| {
            LayerPaint {
                default_slot: 1,
                shapes: &outline,
                layer,
                z: plan.slice_z[layer as usize],
                plan: &plan,
                above,
                below,
                facets: &[&upright],
                step: 7_970,
                small: 1_050,
                memo: None,
                stop: GO_ON,
            }
            .split()
        };
        assert!(at(0, &column, &none).iter().all(|(s, _)| *s == 1));
        // And none on the top layer either.
        assert!(at(49, &none, &column[..3]).iter().all(|(s, _)| *s == 1));
    }

    /// Runs as `(color, mm)` around a loop, cleaned with the part's own color 1 and the default limits.
    fn cleaned(runs: &[(u8, f64)]) -> Vec<u8> {
        let mut colors: Vec<u8> = runs.iter().map(|r| r.0).collect();
        let lens: Vec<f64> = runs.iter().map(|r| r.1).collect();
        clean_runs(&mut colors, &lens, 1, RUN_ABSORB, RUN_CLOSE);
        colors
    }

    #[test]
    fn short_runs_are_absorbed_and_short_painted_gaps_close() {
        // A painted run of 0.15 mm between plain ones goes; one of 0.3 mm stays.
        assert_eq!(cleaned(&[(1, 5.0), (2, 0.15), (1, 5.0)]), [1, 1, 1]);
        assert_eq!(cleaned(&[(1, 5.0), (2, 0.3), (1, 5.0)]), [1, 2, 1]);
        // A plain gap of 0.4 mm inside one painted color closes; one of 0.7 mm stays.
        assert_eq!(cleaned(&[(2, 5.0), (1, 0.4), (2, 5.0)]), [2, 2, 2]);
        assert_eq!(cleaned(&[(2, 5.0), (1, 0.7), (2, 5.0)]), [2, 1, 2]);
        // Two runs together of 0.45 mm between the same painted color close.
        assert_eq!(cleaned(&[(2, 5.0), (1, 0.2), (3, 0.25), (2, 5.0)]), [2, 2, 2, 2]);
        // A plain run around a painted one does not close a gap: 0.4 mm of paint between plain stays.
        assert_eq!(cleaned(&[(1, 5.0), (2, 0.4), (1, 5.0)]), [1, 2, 1]);
        // A loop of one color, and the wrap: the short run at the start follows the long one before it.
        assert_eq!(cleaned(&[(2, 3.0)]), [2]);
        assert_eq!(cleaned(&[(3, 0.1), (2, 5.0), (1, 5.0)]), [1, 2, 1]);
    }

    #[test]
    fn the_run_limits_grow_with_the_outer_wall() {
        let plan = LayerPlan::new(1.0, 0.2, 0.2);
        let outline = square(0.0, 0.0, 10.0, 10.0);
        let at = |small: i32| {
            LayerPaint {
                default_slot: 1,
                shapes: &outline,
                layer: 0,
                z: plan.slice_z[0],
                plan: &plan,
                above: &[],
                below: &[],
                facets: &[],
                step: 0,
                small,
                memo: None,
                stop: GO_ON,
            }
            .run_limits()
        };
        // No wall known, and a 0.42 mm wall: the floors.
        assert_eq!(at(0), (RUN_ABSORB, RUN_CLOSE));
        let (a, c) = at(1_050);
        assert!((a - 0.2).abs() < 0.001 && (c - 0.5).abs() < 0.001, "{a} {c}");
        // A 0.8 mm wall.
        let (a, c) = at(2_000);
        assert!((a - 0.381).abs() < 0.001 && (c - 0.952).abs() < 0.001, "{a} {c}");
    }

    /// A stripe painted 0.15 mm wide down a face prints no color; one 3 mm wide does.
    #[test]
    fn a_stripe_narrower_than_a_short_run_prints_no_color() {
        let plan = LayerPlan::new(10.0, 0.2, 0.2);
        let outline = square(118.0, 118.0, 138.0, 138.0);
        let stripe = |y0: f64, y1: f64| -> Facets {
            Facets::Mm(vec![
                ([[138.0, y0, 0.0], [138.0, y1, 0.0], [138.0, y1, 10.0]], 2),
                ([[138.0, y0, 0.0], [138.0, y1, 10.0], [138.0, y0, 10.0]], 2),
            ])
        };
        let column = vec![outline.clone(); 3];
        let colors = |facets: &Facets| {
            LayerPaint {
                default_slot: 1,
                shapes: &outline,
                layer: 20,
                z: plan.slice_z[20],
                plan: &plan,
                above: &column,
                below: &column,
                facets: &[facets],
                step: 7_970,
                small: 1_050,
                memo: None,
                stop: GO_ON,
            }
            .split()
        };
        assert!(colors(&stripe(128.0, 128.15)).iter().all(|(s, _)| *s == 1));
        let wide = colors(&stripe(126.5, 129.5));
        let painted = wide
            .iter()
            .find(|(s, _)| *s == 2)
            .map_or(0.0, |(_, s)| area_mm2(s));
        assert!(painted > 1.0, "{painted}");
    }

    /// A painted strip thinner than a tip cut, poking into another painted color, goes to that color rather than to
    /// the part's own filament, and no area is lost.
    #[test]
    fn a_painted_sliver_goes_to_the_color_it_borders_most() {
        let strip = square(10.0, 4.95, 15.0, 5.1);
        let two = perimeters::union_all(&[&square(0.0, 0.0, 10.0, 10.0), &strip]);
        let three = perimeters::difference(&square(10.0, 0.0, 20.0, 10.0), &strip);
        let out = settle_slivers(vec![(2, two), (3, three)], 1);
        let area = |slot: u8| {
            out.iter()
                .filter(|(s, _)| *s == slot)
                .map(|(_, s)| area_mm2(s))
                .sum::<f64>()
        };
        assert!(area(1) < 1e-6, "{}", area(1));
        assert!((area(2) - 100.0).abs() < 0.05, "{}", area(2));
        assert!((area(3) - 100.0).abs() < 0.05, "{}", area(3));
    }

    /// The pieces where a sliver meets its neighbors are found for the sliver they belong to even when their points lie
    /// on the sliver's grown outline (a point-in-ring test is undecided there): thin strips of filament 2 at many
    /// positions and slants, poking into filament 3, each go to filament 3 whole.
    #[test]
    fn every_sliver_finds_the_region_it_borders() {
        for k in 0..24 {
            let off = f64::from(k) * 0.0137;
            let tilt = f64::from(k % 5) * 0.003;
            let p = |x: f64, y: f64| IntPoint::new((x * SCALE).round() as i32, (y * SCALE).round() as i32);
            let strip: Shapes = vec![vec![vec![
                p(10.0, 4.9 + off),
                p(15.0, 4.9 + off + tilt),
                p(15.0, 5.05 + off + tilt),
                p(10.0, 5.05 + off),
            ]]];
            let two = perimeters::union_all(&[&square(0.0, 0.0, 10.0, 10.0), &strip]);
            let three = perimeters::difference(&square(10.0, 0.0, 20.0, 10.0), &strip);
            let strip_area = area_mm2(&strip);
            let out = settle_slivers(vec![(2, two), (3, three)], 1);
            let area = |slot: u8| {
                out.iter()
                    .filter(|(s, _)| *s == slot)
                    .map(|(_, s)| area_mm2(s))
                    .sum::<f64>()
            };
            assert!(
                (area(3) - 100.0).abs() < 0.05,
                "case {k}: {} (strip {strip_area})",
                area(3)
            );
            assert!((area(2) - 100.0).abs() < 0.05, "case {k}: {}", area(2));
        }
    }

    /// A loop around a thin curved strip, a cell wide (as around a slit where two parts meet), keeps its shape:
    /// straightened within a cell it folds onto itself and loses half its area. A wide band is straightened.
    #[test]
    fn a_thin_traced_loop_is_not_straightened_flat() {
        use crate::fm::Fm as _;
        let tol = (0.1 * SCALE) as i64;
        // A band around a center from 0 to `deg` degrees, from radius `r` out to `r + w`, in `m` steps.
        let band = |r: f64, w: f64, deg: f64, m: usize| -> Vec<IntPoint<i32>> {
            let at = |rad: f64, k: usize| {
                let (sn, cs) = (deg.to_radians() * k as f64 / m as f64).m_sin_cos();
                IntPoint::new(
                    (rad * cs * SCALE).round() as i32,
                    (rad * sn * SCALE).round() as i32,
                )
            };
            let mut ring: Vec<IntPoint<i32>> = (0..=m).map(|k| at(r + w, k)).collect();
            ring.extend((0..=m).rev().map(|k| at(r, k)));
            ring
        };
        let thin = band(1.0, 0.1, 270.0, 94);
        assert!(
            crate::geom::area2_int(&perimeters::simplify_ring(&thin, tol)) * 3
                < crate::geom::area2_int(&thin) * 2
        );
        assert_eq!(straightened(thin.clone(), tol), thin);
        let wide = band(3.0, 3.0, 90.0, 94);
        let straight = straightened(wide.clone(), tol);
        assert!(
            straight.len() * 4 < wide.len(),
            "{} of {} points",
            straight.len(),
            wide.len()
        );
        let (was, now) = (crate::geom::area2_int(&wide), crate::geom::area2_int(&straight));
        assert!((now - was).abs() * 20 < was.abs(), "{was} {now}");
    }

    /// A color boundary traced on the grid is straightened within a cell: half the side of a round column painted
    /// gives a boundary across it of a few straight edges, not a point per cell (walls pinch small pockets off the
    /// cell ripples).
    #[test]
    fn a_traced_color_boundary_is_straight() {
        use crate::fm::Fm as _;
        let plan = LayerPlan::new(10.0, 0.2, 0.2);
        let n = 48;
        let at = |k: usize| {
            let a = std::f64::consts::TAU * (k % n) as f64 / n as f64;
            let (s, c) = a.m_sin_cos();
            (128.0 + 10.0 * c, 128.0 + 10.0 * s)
        };
        let ring: Vec<IntPoint<i32>> = (0..n)
            .map(|k| {
                let (x, y) = at(k);
                IntPoint::new((x * SCALE).round() as i32, (y * SCALE).round() as i32)
            })
            .collect();
        let outline: Shapes = vec![vec![ring]];
        // The side from -80 to +80 degrees painted filament 2.
        let mut facets = Vec::new();
        for k in 0..n {
            let deg = 360.0 * k as f64 / n as f64;
            if !(deg < 80.0 || deg >= 280.0) {
                continue;
            }
            let ((x0, y0), (x1, y1)) = (at(k), at(k + 1));
            facets.push(([[x0, y0, 0.0], [x1, y1, 0.0], [x1, y1, 10.0]], 2));
            facets.push(([[x0, y0, 0.0], [x1, y1, 10.0], [x0, y0, 10.0]], 2));
        }
        let facets = Facets::Mm(facets);
        let column = vec![outline.clone(); 3];
        let parts = LayerPaint {
            default_slot: 1,
            shapes: &outline,
            layer: 20,
            z: plan.slice_z[20],
            plan: &plan,
            above: &column,
            below: &column,
            facets: &[&facets],
            step: 7_970,
            small: 1_050,
            memo: None,
            stop: GO_ON,
        }
        .split();
        let plain = parts.iter().find(|(s, _)| *s == 1).map(|(_, s)| s).unwrap();
        let points: usize = plain.iter().flatten().map(Vec::len).sum();
        // About 80 with the boundary straightened (21 of them on the outline), over 300 traced cell by cell.
        assert!(points <= 120, "{points} points");
    }

    #[test]
    fn a_painted_top_fills_its_layer_and_reaches_a_step_in_below() {
        let plan = LayerPlan::new(10.0, 0.2, 0.2);
        let outline = square(100.0, 100.0, 160.0, 160.0);
        let facets: Facets = Facets::Mm(vec![
            (
                [[100.0, 100.0, 10.0], [160.0, 100.0, 10.0], [160.0, 160.0, 10.0]],
                2,
            ),
            (
                [[100.0, 100.0, 10.0], [160.0, 160.0, 10.0], [100.0, 160.0, 10.0]],
                2,
            ),
        ]);
        let top = plan.first_at_or_above(10.0) - 1;
        let colors = |layer: usize, above: &[Shapes]| {
            let ctx = LayerPaint {
                default_slot: 1,
                shapes: &outline,
                layer: u32::try_from(layer).unwrap(),
                z: plan.slice_z[layer],
                plan: &plan,
                above,
                below: &[],
                facets: &[&facets],
                step: 7_970,
                small: 1_050,
                memo: None,
                stop: GO_ON,
            };
            let parts = ctx.split();
            let area = |slot| {
                parts
                    .iter()
                    .find(|(s, _)| *s == slot)
                    .map_or(0.0, |(_, s)| area_mm2(s))
            };
            (area(2), area(1))
        };
        let none = Vec::new();
        // The top layer is all painted.
        let (painted, plain) = colors(top, &[none.clone(), none.clone(), none.clone()]);
        assert!((painted - 3600.0).abs() < 1.0 && plain < 1.0, "{painted} {plain}");
        // One layer down, the paint stays a step (0.797 mm) inside the outline.
        let (painted, plain) = colors(top - 1, &[outline.clone(), none.clone(), none.clone()]);
        let inner = (60.0 - 2.0 * 0.797) * (60.0 - 2.0 * 0.797);
        assert!((painted - inner).abs() < 1.0, "{painted} vs {inner}");
        assert!((painted + plain - 3600.0).abs() < 1.0);
        // Past the top shell layers, nothing.
        let (painted, _) = colors(top - 3, &[outline.clone(), outline.clone(), outline.clone()]);
        assert!(painted < 1e-6, "{painted}");
    }

    #[test]
    fn distances_and_outlines_of_a_grid_are_right() {
        let g = Grid::new([0.0, 0.0, 10.0, 10.0]);
        let mut mask = CellBits::new(&g);
        stamp(&g, &mut mask, (0.0, 5.0), (10.0, 5.0));
        let d = distance(&g, &mask);
        let at = |x: f64, y: f64| d[g.cell(x, y).unwrap()];
        assert!((at(5.0, 8.0) - 3.0).abs() < 0.15, "{}", at(5.0, 8.0));
        assert!((at(2.0, 1.0) - 4.0).abs() < 0.15, "{}", at(2.0, 1.0));
        // A field that is positive on the right half gives one loop around it.
        let field: Vec<f32> = (0..g.len())
            .map(|c| {
                let (x, _) = g.center(c % g.nx, c / g.nx);
                (x - 5.0) as f32
            })
            .collect();
        let loops = contour(&g, &|c| field.get(c).copied());
        assert_eq!(loops.len(), 1, "{}", loops.len());
        let shapes = loops_to_shapes(&loops);
        assert!(contains(&shapes, 8.0, 5.0) && !contains(&shapes, 2.0, 5.0));
    }

    /// A mask reads back the cells marked in it, row by row as the grids count them, and finds the next marked cell down
    /// a column across its words.
    #[test]
    fn a_cell_mask_reads_back_what_was_marked() {
        let g = Grid::new([0.0, 0.0, 9.0, 3.0]);
        let mut m = CellBits::new(&g);
        assert!(!m.any());
        let marked = [0, 5, g.nx, g.nx * 3 + 7, g.len() - 1];
        for &c in &marked {
            m.set(c);
        }
        // Past the grid nothing is marked.
        m.set(g.len());
        assert!(m.any() && !m.get(g.len()));
        let mut got: Vec<usize> = m.cells().collect();
        got.sort_unstable();
        assert_eq!(got, marked);
        assert!((0..g.len()).all(|c| m.get(c) == marked.contains(&c)));
        assert_eq!(
            (m.next_set(0, 0), m.next_set(0, 1), m.next_set(0, 2)),
            (0, 1, g.ny)
        );
        assert_eq!((m.next_set(7, 0), m.next_set(7, 4)), (3, g.ny));
        assert_eq!(m.next_set(g.nx - 1, 0), g.ny - 1);
        assert_eq!(m.next_set(1, 0), g.ny);
    }

    /// The column pass of the distance transform gives every cell exactly the square of its distance to the nearest
    /// source in its column, as the banded split assumes ([`BAND_MAX_ROWS`]): every pattern of up to 12 cells, and at
    /// 2049, 4095 and 4096 cells single sources, two sources, regular spacings, clusters and random patterns.
    #[test]
    fn the_column_pass_is_the_nearest_source_squared() {
        let check = |marks: &[bool]| {
            let n = marks.len();
            if !marks.iter().any(|&m| m) {
                return;
            }
            let f: Vec<f32> = marks.iter().map(|&m| if m { 0.0 } else { INF }).collect();
            let mut out = vec![0.0f32; n];
            squared_1d(&f, &mut out, &mut Envelope::new(n));
            // The nearest source above and below each cell.
            let mut near = vec![usize::MAX; n];
            let mut last = None;
            for q in 0..n {
                if marks[q] {
                    last = Some(q);
                }
                if let Some(p) = last {
                    near[q] = q - p;
                }
            }
            let mut last = None;
            for q in (0..n).rev() {
                if marks[q] {
                    last = Some(q);
                }
                if let Some(p) = last {
                    near[q] = near[q].min(p - q);
                }
            }
            for q in 0..n {
                let k = near[q] as f32;
                assert_eq!(
                    out[q].to_bits(),
                    (k * k + 0.0).to_bits(),
                    "{n} cells, cell {q}: {}",
                    out[q]
                );
            }
        };
        for n in 1..=12usize {
            for bits in 0..1u32 << n {
                let marks: Vec<bool> = (0..n).map(|i| bits >> i & 1 == 1).collect();
                check(&marks);
            }
        }
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for n in [2049usize, 4095, BAND_MAX_ROWS] {
            let mut patterns: Vec<Vec<usize>> = Vec::new();
            for p in [0, 1, n / 2 - 1, n / 2, n - 2, n - 1] {
                patterns.push(vec![p]);
            }
            patterns.push(vec![0, n - 1]);
            patterns.push(vec![n / 3, n / 3 + 1]);
            for step in [1, 2, 3, 7, 64, 1000, n - 1] {
                patterns.push((0..n).step_by(step).collect());
            }
            // Close pairs far apart, far down the column, where the squares are largest.
            patterns.push(vec![5, 6, n - 3, n - 2]);
            patterns.push(vec![n - 200, n - 199, n - 197]);
            for share in [2u64, 100, 1000] {
                for _ in 0..4 {
                    patterns.push((0..n).filter(|_| next() % share == 0).collect());
                }
            }
            for at in patterns {
                let mut marks = vec![false; n];
                for p in at {
                    marks[p] = true;
                }
                check(&marks);
            }
        }
    }

    /// A layer holds for what its split holds at the top. Banded: a bit a cell per color's sources, 2 bytes a cell for
    /// the depth limit, and while the limit is made a byte a cell for the open cells and each shell layer's inside (and
    /// painted surface) and a list per grid row; then the rows, and the band once it is known. Past the band's limits:
    /// a distance grid per color and a field per painted color.
    #[test]
    fn a_layer_holds_its_grids_at_their_top() {
        // A 20 mm square: 205 by 205 cells of 0.1 mm with the margin.
        let g = Grid::new([0.0, 0.0, 20.0, 20.0]);
        assert_eq!((g.nx, g.ny, g.len()), (205, 205, 42_025));
        let mask = mask_bytes(42_025);
        assert_eq!(mask, 657 * 8);
        // One painted color and the part's own, no shell layers: the rows are the top.
        let rows = mask * 2 + 42_025 * 3 + 205 * (2 * 20 + 8 + 18) + 205 * 20;
        assert_eq!(rows_bytes(g.nx, g.ny, 2), rows);
        assert_eq!(grid_bytes(g.nx, g.ny, 2, false, false, true), rows);
        assert_eq!(grid_bytes(g.nx, g.ny, 2, false, false, true), 154_217);
        // Shell layers with a painted surface: making the limit is the top.
        let making = mask * 2 + 42_025 * 2 + 42_025 * 3 + 205 * (24 + 8 * 8);
        assert_eq!(grid_bytes(g.nx, g.ny, 2, true, true, true), making);
        assert_eq!(grid_bytes(g.nx, g.ny, 2, true, false, true), making - 42_025);
        // Full grids: two distance grids and one field beside the masks and the limit.
        assert_eq!(
            grid_bytes(g.nx, g.ny, 2, false, false, false),
            mask * 2 + 42_025 * 2 + 42_025 * 4 * 3
        );
        // Each more color is one more mask, and in full grids a distance grid and a field.
        for colors in 2..=8 {
            let more = |banded| {
                grid_bytes(g.nx, g.ny, colors + 1, true, true, banded)
                    - grid_bytes(g.nx, g.ny, colors, true, true, banded)
            };
            assert_eq!(more(true), mask);
            assert_eq!(more(false), mask + 42_025 * 8);
        }
        // The largest grid a layer gets (about 4 million cells) with four colors: a quarter of what full grids take.
        let big = Grid::new([0.0, 0.0, 400.0, 400.0]);
        assert!(big.len() <= 4_000_000 + 2 * big.nx + 2 * big.ny, "{}", big.len());
        let banded = grid_bytes(big.nx, big.ny, 4, true, true, true);
        let full = grid_bytes(big.nx, big.ny, 4, true, true, false);
        assert_eq!(banded, mask_bytes(big.len()) * 4 + big.len() * 5 + big.ny * 88);
        assert!(banded * 4 < full && banded < 25_000_000, "{banded} {full}");
        // Once the band is known: the rows with it, or the band and the signs while the longest boundary is traced.
        // The boundary may close through every square of the outer rings (4 by 205 of them here).
        let tracing = |band: usize, mixed: usize| 42_025 + band + (mixed + 4 * 205) * TRACE_STEP;
        for (band, mixed) in [(0, 0), (1_000, 0), (1_000, 10_000), (1_000_000, 10)] {
            assert_eq!(
                band_bytes(g.nx, g.ny, 2, band, mixed),
                (rows + band).max(tracing(band, mixed))
            );
        }
        assert!(band_bytes(g.nx, g.ny, 2, 1_000, 10_000) > tracing(0, 10_000));
        // Past any real grid it saturates instead of wrapping.
        assert_eq!(grid_bytes(usize::MAX, 2, 2, true, true, true), usize::MAX);
        assert_eq!(grid_bytes(usize::MAX, 2, 2, true, true, false), usize::MAX);
        assert_eq!(band_bytes(usize::MAX, 2, 2, 1, 1), usize::MAX);
        // The painted segments by cell, per step of half a cell: a new cell every other step, its list with room for 4
        // entries of 40 bytes and two map slots of 33.
        if cfg!(target_pointer_width = "64") {
            assert_eq!(NEAR_STEP, 113);
        }
    }

    /// A layer that grows its hold once its band is known holds the more at once, without waiting, past the cap too,
    /// and lets all of it go.
    #[test]
    fn a_grown_hold_counts_at_once() {
        static B: GridBudget = GridBudget {
            held: std::sync::Mutex::new(0),
            freed: std::sync::Condvar::new(),
            most: std::sync::atomic::AtomicUsize::new(0),
        };
        let cap = GRID_FLOOR + 1;
        let held = || *B.held.lock().unwrap();
        let mut first = B.hold(GRID_FLOOR / 2, || cap);
        let second = B.hold(GRID_FLOOR / 4, || cap);
        first.grow(0);
        assert_eq!(held(), GRID_FLOOR / 2 + GRID_FLOOR / 4);
        first.grow(GRID_FLOOR);
        assert_eq!(held(), GRID_FLOOR / 2 + GRID_FLOOR / 4 + GRID_FLOOR);
        assert_eq!(B.most.load(std::sync::atomic::Ordering::Relaxed), held());
        drop(first);
        assert_eq!(held(), GRID_FLOOR / 4);
        drop(second);
        assert_eq!(held(), 0);
    }

    /// A wall face's two triangles from `a` to `b`, 10 mm tall, in `state`.
    fn wall(a: [f64; 2], b: [f64; 2], state: u8) -> [([[f64; 3]; 3], u8); 2] {
        [
            ([[a[0], a[1], 0.0], [b[0], b[1], 0.0], [b[0], b[1], 10.0]], state),
            ([[a[0], a[1], 0.0], [b[0], b[1], 10.0], [a[0], a[1], 10.0]], state),
        ]
    }

    /// One layer of `outline` with no shell layers around it, split by the painted `faces`.
    fn split_walls(outline: &Shapes, faces: &[([[f64; 3]; 3], u8)]) -> Vec<(u8, Shapes)> {
        let plan = LayerPlan::new(10.0, 0.2, 0.2);
        let facets = Facets::Mm(faces.to_vec());
        LayerPaint {
            default_slot: 1,
            shapes: outline,
            layer: 20,
            z: plan.slice_z[20],
            plan: &plan,
            above: &[],
            below: &[],
            facets: &[&facets],
            step: 7_970,
            small: 1_050,
            memo: None,
            stop: GO_ON,
        }
        .split()
    }

    fn area_of(parts: &[(u8, Shapes)], slot: u8) -> f64 {
        parts
            .iter()
            .filter(|(s, _)| *s == slot)
            .map(|(_, sh)| area_mm2(sh))
            .sum()
    }

    /// A strip 420 mm long has more grid rows than the band takes, so it splits in full grids: its painted long side
    /// takes the half of the strip nearest it, less the ends' corners.
    #[test]
    fn a_layer_past_the_bands_rows_splits_in_full_grids() {
        let outline = square(10.0, 10.0, 14.0, 430.0);
        let b = perimeters::bounds(&outline).unwrap();
        let g = Grid::new(b.map(|v| f64::from(v) / SCALE));
        assert!(g.ny > BAND_MAX_ROWS && !takes_band(g.ny, 2), "{}", g.ny);
        let parts = split_walls(&outline, &wall([14.0, 10.0], [14.0, 430.0], 2));
        let (painted, plain) = (area_of(&parts, 2), area_of(&parts, 1));
        assert!((painted - 836.0).abs() < 5.0, "{painted}");
        assert!((painted + plain - 1_680.0).abs() < 1.0, "{plain}");
    }

    /// An octagon with each side in its own color has 8 painted colors, more than the band takes, so it splits in full
    /// grids: each side takes its eighth.
    #[test]
    fn eight_painted_colors_split_in_full_grids() {
        assert!(!takes_band(100, 9) && takes_band(100, 8));
        let corner = |k: usize| {
            let a = std::f64::consts::TAU * (k as f64 + 0.5) / 8.0;
            [128.0 + 10.0 * a.m_cos(), 128.0 + 10.0 * a.m_sin()]
        };
        let p = |c: [f64; 2]| IntPoint::new((c[0] * SCALE) as i32, (c[1] * SCALE) as i32);
        let outline: Shapes = vec![vec![(0..8).map(|k| p(corner(k))).collect()]];
        let faces: Vec<([[f64; 3]; 3], u8)> = (0..8)
            .flat_map(|k| wall(corner(k), corner(k + 1), 2 + k as u8))
            .collect();
        let parts = split_walls(&outline, &faces);
        let whole = area_mm2(&outline);
        // Each side's eighth, less or more what the corners' short runs move between neighbors.
        for slot in 2..=9 {
            let got = area_of(&parts, slot);
            assert!((got - whole / 8.0).abs() < 3.0, "{slot}: {got} of {whole}");
        }
        let all: f64 = (2..=9).map(|slot| area_of(&parts, slot)).sum();
        // The corners keep a little of the part's own filament.
        let plain = area_of(&parts, 1);
        assert!(
            (all + plain - whole).abs() < 1.0 && plain < 5.0,
            "{all} and {plain} of {whole}"
        );
    }

    /// Every painted layer of the painted files in the repository splits in its band exactly as in full grids: the
    /// split of each layer in a test build is made both ways and compared.
    #[test]
    fn the_band_splits_the_painted_files_as_the_full_grids_do() {
        use std::sync::atomic::Ordering::Relaxed;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let files = [
            "../../apps/desktop/src-tauri/src/testdata/painted-cube.3mf",
            "../../apps/web/e2e/fixtures/eight-colors.3mf",
            "cli/tests/fixtures/painted.3mf",
            "../geom/tests/corpus/bambu-painted.3mf",
            "../geom/tests/corpus/orca-painted.3mf",
            "../geom/tests/corpus/prusa-painted.3mf",
        ];
        let before = BAND_SAME.load(Relaxed);
        for file in files {
            let bytes = std::fs::read(root.join(file)).unwrap();
            let mesh = std::sync::Arc::new(crate::mesh::Mesh::load(&bytes, "painted.3mf").unwrap());
            let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
            for q in mesh.parts.iter().flat_map(|p| &p.positions) {
                for i in 0..3 {
                    lo[i] = lo[i].min(q[i]);
                    hi[i] = hi[i].max(q[i]);
                }
            }
            let (tx, ty, tz) = (
                100.0 - f64::from(lo[0] + hi[0]) / 2.0,
                100.0 - f64::from(lo[1] + hi[1]) / 2.0,
                -f64::from(lo[2]),
            );
            let req: crate::api::SliceRequest = serde_json::from_value(serde_json::json!({
                "plate": { "objects": [{ "id": "a", "mesh": "x", "transform": [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, tx, ty, tz, 1] }] },
                "config": { "filament_colour": ["#FFFFFF", "#FF0000", "#00FF00", "#0000FF", "#FFFF00", "#FF00FF", "#00FFFF", "#000000", "#808080"] },
                "options": {}
            }))
            .unwrap();
            let run = crate::api::run_request(&req, &move |_: &str| Ok(mesh.clone()));
            assert!(run.is_ok(), "{file}: {:?}", run.err());
        }
        let same = BAND_SAME.load(Relaxed) - before;
        assert_eq!(BAND_DIFFERS.load(Relaxed), 0, "layers whose band split differs");
        assert!(same >= 300, "only {same} layers compared");
    }
}
