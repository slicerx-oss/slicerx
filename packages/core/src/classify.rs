// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! What each part of a layer's infill area is: top surface, bottom surface, internal solid shell or
//! sparse infill. Orca's order is `PrintObject::detect_surfaces_type` (top and bottom as the layer's
//! outline less its neighbor's), `discover_vertical_shells` or `discover_horizontal_shells` (the solid
//! shells under and over them, see `shells.rs`), then `LayerRegion::process_external_surfaces`
//! (the surfaces grow into the shell and sparse areas beside them, and small sparse pockets turn
//! solid). The areas are polygons, so the fills that follow work on the real surface shape.

use crate::config::PrintConfig;
use crate::geom::mm;
use crate::perimeters::{self, Shapes};

/// Everything the classification reads about one region of one layer.
pub(crate) struct In<'a> {
    pub(crate) cfg: &'a PrintConfig,
    pub(crate) layer: u32,
    pub(crate) count: u32,
    /// The region's outline and its infill area (inside the walls).
    pub(crate) region: &'a Shapes,
    pub(crate) inner: &'a Shapes,
    /// The outline of any layer by index, `None` past the ends of the plate.
    pub(crate) slice: &'a dyn Fn(i64) -> Option<Shapes>,
    /// The infill area of any layer by index.
    pub(crate) inner_of: &'a dyn Fn(i64) -> Option<Shapes>,
    /// The real infill area of a layer whose `only_one_wall_top` walls leave a slit ([`crate::shells::Input::slit`]).
    pub(crate) slit_of: Option<&'a dyn Fn(i64) -> Option<Shapes>>,
    pub(crate) top_layers: u32,
    pub(crate) bottom_layers: u32,
    pub(crate) wall_loops: u32,
    /// Per-layer results shared between the layers around, when the neighbors do not depend on this layer.
    pub(crate) cache: Option<&'a crate::shells::Cache>,
    /// Fingerprint of the settings the neighbors' infill areas come from.
    pub(crate) tag: u64,
    /// With `interface_shells`, `slice` gives the region's own filament; this is everything on the layer
    /// below, so a bottom resting on another filament prints as a bottom surface, not a bridge.
    pub(crate) whole_lower: Option<Shapes>,
    /// Where the surfaces over the region's classic walls start (`perimeters::classic_edges`), when its top surfaces
    /// are found out to the internal solid infill's edge rather than the infill area's (`top_from_spacing_edge`).
    pub(crate) classic: Option<perimeters::ClassicEdges>,
    /// A classic one-wall top band's part of the infill area
    /// (`perimeters::IslandWalls::band_area`): top surface out to where the band's lines end, also where the
    /// surface's growth into the area beside it stops short of that, as under a flat ledge whose layer above keeps
    /// sparse infill there.
    pub(crate) band_top: Option<&'a Shapes>,
}

/// The four kinds of infill area, disjoint and inside the infill area.
#[derive(Debug, Default, Clone)]
pub(crate) struct Classes {
    pub(crate) top: Shapes,
    pub(crate) bottom: Shapes,
    pub(crate) shell: Shapes,
    pub(crate) sparse: Shapes,
    /// The part of `shell` only the coverage band of the vertical shell rule makes solid (`shells::Band`), kept
    /// where a floating vertical shell can print (`vshell::wanted_for`).
    pub(crate) band: crate::shells::Band,
    /// Bottom surfaces over air above the first layer, grown into the areas beside them, with their strand direction.
    pub(crate) bridges: Vec<crate::bridging::Bridged>,
}

fn sub(a: &Shapes, b: &Shapes) -> Shapes {
    if a.is_empty() || b.is_empty() {
        a.clone()
    } else {
        perimeters::difference(a, b)
    }
}

fn union(a: &Shapes, b: &Shapes) -> Shapes {
    if a.is_empty() {
        b.clone()
    } else if b.is_empty() {
        a.clone()
    } else {
        perimeters::union_all(&[a, b])
    }
}

fn meet(a: &Shapes, b: &Shapes) -> Shapes {
    if a.is_empty() || b.is_empty() {
        Vec::new()
    } else {
        perimeters::intersection(a, b)
    }
}

/// The part of `piece` grown by `d` internal units that lies outside `inner`. A pocket is small and the layer's
/// infill area large, so natively only the part of `inner` near the grown piece is cut (see `perimeters::near`).
fn outside(piece: &Shapes, d: i32, inner: &Shapes) -> Shapes {
    let grown = perimeters::offset(piece, d);
    #[cfg(not(target_arch = "wasm32"))]
    if !grown.is_empty()
        && let Some(nearby) = perimeters::near(inner, perimeters::bounds(&grown))
    {
        return if nearby.is_empty() {
            perimeters::difference_apart(&grown)
        } else {
            perimeters::difference(&grown, &nearby)
        };
    }
    sub(&grown, inner)
}

/// `a` meeting `b`, reading only the pieces of `a` whose bounds reach `b`'s.
fn meet_near(a: &Shapes, b: &Shapes) -> Shapes {
    let reach = perimeters::bounds(b);
    let near: Shapes = a
        .iter()
        .filter(|s| perimeters::overlaps(perimeters::bounds(std::slice::from_ref(*s)), reach))
        .cloned()
        .collect();
    meet(&near, b)
}

/// `src` grown by `d` mm into the pieces of `zone` it touches (Orca's wave propagation, here the
/// offset cut by the zone), as the part of the zone the surface now covers. A wave enters a piece only where the
/// surface touches it, so the part of the offset farther than `d` from that contact, which the offset reaches
/// across a wall from another part of the surface, is left out.
fn grown_into(src: &Shapes, zone: &Shapes, d: f64, tiny: f64) -> Shapes {
    if src.is_empty() || zone.is_empty() || d <= 0.0 {
        return Vec::new();
    }
    let seed = perimeters::offset_round(src, mm(tiny));
    let reach = perimeters::offset_round(src, mm(d));
    // A piece is touched when some seed shape meets it; shapes whose bounds miss the piece cannot.
    let seed_bounds: Vec<Option<[i32; 4]>> = seed
        .iter()
        .map(|s| perimeters::bounds(std::slice::from_ref(s)))
        .collect();
    let touched: Shapes = zone
        .iter()
        .filter(|piece| {
            let b = perimeters::bounds(std::slice::from_ref(*piece));
            let near: Shapes = seed
                .iter()
                .zip(&seed_bounds)
                .filter(|(_, sb)| perimeters::overlaps(b, **sb))
                .map(|(s, _)| s.clone())
                .collect();
            !meet(&near, &vec![(*piece).clone()]).is_empty()
        })
        .cloned()
        .collect();
    let grown = meet(&reach, &touched);
    // Each piece within `d` of where the surface touches it. Rounding leaves slivers along the offsets' edges, so
    // only a part more than twice `tiny` thick counts as reached across a wall.
    let kept: Vec<Shapes> = touched
        .iter()
        .map(|piece| {
            let one = vec![piece.clone()];
            meet(&perimeters::offset_round(&meet(&seed, &one), mm(d + tiny)), &one)
        })
        .collect();
    let across = kept.iter().fold(grown.clone(), |rest, near| sub(&rest, near));
    if perimeters::offset(&across, -mm(tiny)).is_empty() {
        grown
    } else {
        let near: Vec<&Shapes> = kept.iter().collect();
        meet(&grown, &perimeters::union_all(&near))
    }
}

/// How many equal steps [`grown_in_steps`] takes after its seed.
const GROWTH_STEPS: u32 = 5;

/// `src` grown by `d` mm into the pieces of `zone` it touches, in steps that each stay inside the zone: first by
/// `tiny`, then by [`GROWTH_STEPS`] equal steps up to `d`, every one a round offset of the part grown so far cut to the
/// zone again. Where a piece of the zone wraps round a wall corner (the internal solid shell round a slot's closed end
/// and down the strips beside it), the growth follows the piece round the corner instead of cutting across the wall,
/// as one offset of `d` does: past the corner it reaches only as far as the piece's own path allows.
fn grown_in_steps(src: &Shapes, zone: &Shapes, d: f64, tiny: f64) -> Shapes {
    if src.is_empty() || zone.is_empty() || d <= 0.0 {
        return Vec::new();
    }
    let mut grown = meet_near(zone, &perimeters::offset_round(src, mm(tiny)));
    let step = (d - tiny) / f64::from(GROWTH_STEPS);
    if step > 0.0 {
        for _ in 0..GROWTH_STEPS {
            if grown.is_empty() {
                break;
            }
            grown = meet_near(zone, &perimeters::offset_round(&grown, mm(step)));
        }
    }
    grown
}

/// The classification of one region of one layer.
pub(crate) fn classify(i: &In<'_>) -> Classes {
    let cfg = i.cfg;
    let inner = i.inner;
    if inner.is_empty() {
        return Classes::default();
    }
    let layer = i64::from(i.layer);
    let w_ext = cfg.outer_wall_width();
    let w_in = cfg.inner_wall_width();
    let sp_ext = cfg.spacing_for(w_ext);
    let sp_in = cfg.spacing_for(w_in);
    let w_solid = cfg.solid_infill_width();
    let sp_solid = cfg.spacing_for(w_solid);
    let opening = 0.1 * w_ext;

    // detect_surfaces_type: what the neighbor does not cover.
    let upper = if i.layer + 1 < i.count {
        (i.slice)(layer + 1)
    } else {
        None
    };
    let lower = if i.layer > 0 { (i.slice)(layer - 1) } else { None };
    // A region that is the layer's whole outline has the same free surfaces the shell rule works out for
    // the layers around, so they are shared.
    let here = i
        .cache
        .filter(|_| i.top_layers > 0 || i.bottom_layers > 0)
        .and_then(|c| (i.slice)(layer).map(|h| (c, h)));
    let empty = Vec::new();
    let free = |toward: i64, other: Option<&Shapes>| -> Shapes {
        let other = other.unwrap_or(&empty);
        let work = || crate::shells::opened(&sub(i.region, other), opening);
        match &here {
            Some((c, h)) if h == i.region => c.free(layer, toward, opening, work),
            // A region of a layer of several is uncovered where it meets the layer's own uncovered part, which
            // is mostly small or empty, so the region does not cut the whole neighbor again.
            Some((c, h)) => {
                let cut = c.cut(layer, toward, || perimeters::difference(h, other));
                crate::shells::opened(&meet_near(i.region, &cut), opening)
            }
            None => work(),
        }
    };
    let uncovered = (i.top_layers > 0 && i.layer + 1 < i.count).then(|| free(1, upper.as_ref()));
    let mut top = match &uncovered {
        _ if i.top_layers == 0 => Vec::new(),
        Some(f) => meet(inner, f),
        None => inner.clone(),
    };
    // Over classic walls (`In::classic`) the top surface is found out to the edge the internal solid infill starts at,
    // the innermost wall's spacing edge less the overlap, where the infill area ends at the walls' widths further in.
    // A strip the layer above leaves uncovered only between the two edges (a ledge or a taper stepping in by about
    // the walls' width) is still a top surface: it grows into the infill area from there below, as a top does.
    let (lone, touch) = match (i.classic, &uncovered) {
        (Some(e), Some(f)) if e.solid < e.infill => {
            let touch = f64::from(e.infill - e.solid) / crate::geom::SCALE;
            let strip = sub(&meet(&perimeters::offset(i.region, -e.solid), f), inner);
            let alone: Shapes = strip
                .into_iter()
                .filter(|piece| {
                    let one = vec![piece.clone()];
                    meet(&perimeters::offset_round(&one, mm(touch)), &top).is_empty()
                })
                .collect();
            (alone, touch)
        }
        _ => (Vec::new(), 0.0),
    };
    let bottom = if i.bottom_layers == 0 {
        Vec::new()
    } else if i.layer == 0 {
        inner.clone()
    } else {
        meet(inner, &free(-1, lower.as_ref()))
    };
    top = sub(&top, &bottom);

    // discover_vertical_shells or discover_horizontal_shells.
    let mut band = crate::shells::Band::None;
    let mut strip = Vec::new();
    let solid = if i.top_layers == 0 && i.bottom_layers == 0 {
        Vec::new()
    } else {
        match crate::shells::mode_of(cfg) {
            None => {
                let input = crate::shells::Input {
                    cache: i.cache,
                    inner,
                    slice: i.slice,
                    layer,
                    top_layers: i64::from(i.top_layers),
                    bottom_layers: i64::from(i.bottom_layers),
                    spacing: sp_solid,
                    wall_offset: crate::shells::wall_offset(cfg, i.wall_loops),
                    opening,
                    surfaces_only: crate::shells::surfaces_only(cfg),
                    slit: i.slit_of.filter(|_| crate::shells::slit_counts(cfg)),
                    slit_tag: i.tag,
                    narrow: crate::tower::flag_or(cfg, "detect_narrow_internal_solid_infill", true),
                };
                let solid = crate::shells::solid_area(&input);
                strip = crate::shells::slit_strip(&input);
                if crate::vshell::wanted_for(cfg) {
                    band = crate::shells::Band::of(&input, solid.clone());
                }
                solid
            }
            Some(mode) => crate::shells::horizontal_area(&crate::shells::HInput {
                cache: i.cache,
                tag: i.tag,
                slice: i.slice,
                inner: i.inner_of,
                layer,
                top_layers: i64::from(i.top_layers),
                bottom_layers: i64::from(i.bottom_layers),
                mode,
                no_sparse: cfg.sparse_infill_density <= 0.0,
                wall_width: w_ext,
                solid_width: w_solid,
                opening,
            }),
        }
    };
    let surfaces = union(&top, &bottom);
    let mut shell = sub(&meet(inner, &solid), &surfaces);
    // prepare_fill_surfaces: sparse infill at 100 percent is internal solid infill.
    if cfg.sparse_infill_density >= 100.0 - 1e-6 {
        shell = sub(inner, &surfaces);
    }
    let mut sparse = sub(&sub(inner, &surfaces), &shell);

    // process_external_surfaces: bottoms, then tops, grow into the shell and sparse areas.
    let shell_width = if i.wall_loops > 0 {
        0.5 * w_ext + sp_ext + f64::from(i.wall_loops - 1) * sp_in
    } else {
        0.001
    };
    let into_shell = shell_width * std::f64::consts::SQRT_2;
    let into_sparse = if i.wall_loops > 0 { sp_in } else { 0.001 };
    let closing = 0.55 * 0.65 * 1.05 * sp_solid;
    let tiny = |full: f64| (0.25 * full).min(0.05);
    // Bottom surfaces over air (the layer above the first): bridges, which grow first.
    let mut bridges: Vec<crate::bridging::Bridged> = Vec::new();
    let mut bottom = bottom;
    // Orca's `detect_surfaces_type` with `interface_shells`: bottoms that rest on another filament are plain bottoms.
    let mut resting = Vec::new();
    if i.layer > 0
        && let Some(below) = &i.whole_lower
        && !bottom.is_empty()
    {
        resting = meet(&bottom, below);
        bottom = sub(&bottom, below);
    }
    // A piece over air narrower than half a solid line is no bridge: the elephant foot shrink of the first layer
    // leaves slivers a few hundredths of a millimeter wide along a part's edge. They print as the solid around them.
    if i.layer > 0 && !bottom.is_empty() {
        let (thin, wide): (Shapes, Shapes) = bottom.into_iter().partition(|piece| {
            let one = vec![piece.clone()];
            perimeters::offset(&one, -mm(w_solid / 4.0)).is_empty()
        });
        if !thin.is_empty() {
            shell = union(&shell, &thin);
        }
        bottom = wide;
    }
    if i.layer > 0 && !bottom.is_empty() {
        let e = crate::bridging::external(&bottom, &shell, &sparse, &top, into_shell, into_sparse, closing);
        shell = e.shell;
        sparse = e.sparse;
        top = e.top;
        bridges = e.bridges;
    }
    if i.layer > 0 {
        bottom = resting;
    }
    // Top surfaces on Bambu Lab printers with classic walls grow in steps that follow the shell and sparse areas round
    // wall corners ([`grown_in_steps`]); bottoms, and tops elsewhere, grow in one offset ([`grown_into`]).
    let stepped_tops = crate::firmware::bambu_printer(cfg, cfg.gcode_flavor) && !cfg.arachne_walls();
    // `touch`: how far, mm, `src` may lie from the areas it grows into and still reach them. `stepped`: grow in steps.
    let expand =
        |src: &Shapes, touch: f64, stepped: bool, shell: &mut Shapes, sparse: &mut Shapes| -> Shapes {
            if src.is_empty() {
                return Vec::new();
            }
            let grow = if stepped { grown_in_steps } else { grown_into };
            let a = grow(src, shell, into_shell, tiny(into_shell) + touch);
            let b = grow(src, sparse, into_sparse, tiny(into_sparse) + touch);
            let merged = union(&union(src, &a), &b);
            let merged = perimeters::offset(&perimeters::offset(&merged, mm(closing)), -mm(closing));
            // The closed surface stays inside the infill area.
            let merged = meet(&merged, inner);
            *shell = sub(shell, &merged);
            *sparse = sub(sparse, &merged);
            merged
        };
    let bottom = expand(&bottom, 0.0, false, &mut shell, &mut sparse);
    let top = expand(&top, 0.0, stepped_tops, &mut shell, &mut sparse);
    // The strips outside the infill area reach it across the gap between the two edges, and only what they grow
    // into stays.
    let lone = sub(&lone, &bottom);
    let mut top = union(&top, &expand(&lone, touch, stepped_tops, &mut shell, &mut sparse));
    if let Some(band) = i.band_top {
        let more = sub(&sub(&meet(band, inner), &top), &bottom);
        if !perimeters::offset(&more, -mm(0.005)).is_empty() {
            shell = sub(&shell, &more);
            sparse = sub(&sparse, &more);
            top = union(&top, &more);
        }
    }
    let top = sub(&top, &bottom);

    // Sparse pockets smaller than `minimum_sparse_infill_area` are printed solid. A pocket is measured out to the
    // middle of the innermost wall's spacing, the area that wall and the infill share, not the infill area alone:
    // where it meets solid infill instead of the wall it is not grown.
    if cfg.sparse_infill_density > 0.0 && !sparse.is_empty() {
        let min_area = crate::motion::raw_f(cfg, "minimum_sparse_infill_area").unwrap_or(15.0);
        let reach = if i.wall_loops > 0 { 0.5 * sp_in } else { 0.0 };
        let small_pocket = |s: &<Shapes as IntoIterator>::Item| {
            let one = std::slice::from_ref(s);
            // Growing only adds area, so a piece already bigger than the minimum stays sparse.
            crate::shells::area_mm2(one) <= min_area
                && (reach <= 0.0 || {
                    let one = one.to_vec();
                    crate::shells::area_mm2(&union(&one, &outside(&one, mm(reach), inner))) <= min_area
                })
        };
        let (small, big): (Shapes, Shapes) = sparse.into_iter().partition(small_pocket);
        shell = union(&shell, &small);
        sparse = big;
        // On a step of a sloped top, the sparse strip between the solid under the slope and the line under the slit
        // of the layer above ([`crate::shells::slit_strip`]) is a pocket of its own: that line parts it from the rest
        // of the sparse infill, but for necks narrower than a line at the line's ends. It is measured without the
        // necks. A layer is a step of a slope when its own top (its outline less the layer above's, opened as the
        // top surfaces are) meets the layer below's own top: the slope goes on down from it. Every other layer,
        // under a flat top or on one, keeps its pockets as they are.
        let slope_step = || {
            let own = |m: i64| -> Option<Shapes> {
                let here = (i.slice)(m)?;
                let over = (i.slice)(m + 1)?;
                let own = crate::shells::opened(&sub(&here, &over), opening);
                (!own.is_empty()).then_some(own)
            };
            match (own(layer), i.layer.checked_sub(1).and_then(|_| own(layer - 1))) {
                (Some(top), Some(below)) => !meet(&perimeters::offset(&top, mm(opening)), &below).is_empty(),
                _ => false,
            }
        };
        if !strip.is_empty() && !sparse.is_empty() && slope_step() {
            let neck = mm(0.25 * sp_solid);
            let parted = sub(&sparse, &perimeters::offset(&strip, neck));
            let pockets: Shapes = parted.into_iter().filter(small_pocket).collect();
            if !pockets.is_empty() {
                let back = meet(&sparse, &perimeters::offset(&pockets, neck));
                shell = union(&shell, &back);
                sparse = sub(&sparse, &back);
            }
        }
    }
    Classes {
        top,
        bottom,
        shell,
        sparse,
        band,
        bridges,
    }
}
