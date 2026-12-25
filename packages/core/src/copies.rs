// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! Copies of one object on a plate printed layer by layer: each object is sliced once and every copy prints
//! its paths moved to its place, as Orca and Bambu Studio print the instances of an object.
//! Each plate layer then gets its time and cooling slowdown as one layer. When the copies' first layers
//! (brims included) would meet, the whole plate is sliced as one instead, so brims stay plate wide.

use crate::Progress;
use crate::config::PrintConfig;
use crate::error::Result;
use crate::output::{LayerPaths, SliceOutput};
use crate::session::SliceSession;
use std::ops::Range;

/// Slices `layers` of a plate of copies (`SliceSession::instances`).
pub(crate) fn slice(
    session: &SliceSession,
    config: &PrintConfig,
    layers: Range<u32>,
    progress: &dyn Progress,
) -> Result<SliceOutput> {
    let mut cfg = config.clone();
    cfg.slow_down_for_layer_cooling = false;
    let subs: Vec<&SliceSession> = session.sequence().collect();
    let mut outs: Vec<Option<SliceOutput>> = Vec::with_capacity(subs.len());
    for sub in &subs {
        if progress.cancelled() {
            return Err(crate::Error::Cancelled);
        }
        let hi = layers.end.min(sub.plan_count());
        outs.push(if layers.start < hi {
            Some(sub.slice_object_range(&cfg, layers.start..hi, progress)?)
        } else {
            None
        });
    }
    // Where each object's first layer reaches, brim included.
    let mut extents: Vec<Option<[i32; 4]>> = Vec::with_capacity(subs.len());
    for (sub, out) in subs.iter().zip(&outs) {
        let first = match out.as_ref().filter(|_| layers.start == 0) {
            Some(o) => extent(o.layers.first()),
            None => extent(
                sub.slice_object_range(&cfg, 0..1.min(sub.plan_count()), progress)?
                    .layers
                    .first(),
            ),
        };
        extents.push(first);
    }
    let placed: Vec<Option<[i32; 4]>> = session
        .instances()
        .iter()
        .map(|c| {
            let e = extents.get(c.sub).copied().flatten()?;
            Some([
                e[0] + c.shift[0],
                e[1] + c.shift[1],
                e[2] + c.shift[0],
                e[3] + c.shift[1],
            ])
        })
        .collect();
    let meet = placed.iter().enumerate().any(|(i, a)| {
        placed.iter().skip(i + 1).any(|b| match (a, b) {
            (Some(a), Some(b)) => a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3],
            _ => false,
        })
    });
    // A brim near the bed's edge or an excluded area is cut to the bed where its object stands (`brim::Bed`), so
    // a copy moved from there, or moved there, cannot reuse the original's: the whole plate is sliced instead.
    let near_edge = near_bed_edge(config);
    let edge = session.instances().iter().zip(&placed).any(|(c, at)| {
        c.shift != [0, 0]
            && (extents
                .get(c.sub)
                .copied()
                .flatten()
                .is_some_and(|e| near_edge(&e))
                || at.is_some_and(|e| near_edge(&e)))
    });
    if (meet || edge)
        && let Some(whole) = session.whole_plate()
    {
        let mut out = whole.slice_range_with(config, layers, progress)?;
        for w in session.warnings() {
            if !out.warnings.contains(w) {
                out.warnings.push(w.clone());
            }
        }
        return Ok(out);
    }
    // Every layer prints the copies one after another in the order of the copies on it (`objorder.rs`), by where
    // each copy stands: the same on every layer with the same copies, and the same in each shard.
    // Under `Chain` each copy stands at the middle of its object's first layer box, moved with the copy, as on a
    // plate sliced as one session (`SliceSession::plate_order_point`).
    let rule = crate::objorder::rule(config);
    let points: Vec<[f64; 2]> = subs
        .iter()
        .map(|s| s.plate_order_point(rule, [f64::NAN, f64::NAN]))
        .collect();
    let centers = |c: &crate::session::Instance| {
        let footprint = session
            .footprints()
            .get(usize::from(c.object))
            .map_or([0.0, 0.0], |o| o.center);
        match points.get(c.sub) {
            Some(p) if rule == crate::objorder::Rule::Chain && !p[0].is_nan() => [
                p[0] + f64::from(c.shift[0]) / crate::geom::SCALE,
                p[1] + f64::from(c.shift[1]) / crate::geom::SCALE,
            ],
            _ => footprint,
        }
    };
    let all: Vec<&crate::session::Instance> = session.instances().iter().collect();
    let copies = in_order(rule, &all, &centers);
    let mut info = crate::output::FirstLayerInfo::default();
    for c in &copies {
        #[allow(clippy::cast_possible_truncation, reason = "outlines are single precision")]
        let (dx, dy) = (
            (f64::from(c.shift[0]) / crate::geom::SCALE) as f32,
            (f64::from(c.shift[1]) / crate::geom::SCALE) as f32,
        );
        if let Some(sub) = subs.get(c.sub) {
            let own = sub.first_layer_info(&cfg);
            info.area_mm2 += own.area_mm2;
            info.rings.extend(
                own.rings
                    .iter()
                    .map(|r| r.iter().map(|p| [p[0] + dx, p[1] + dy]).collect()),
            );
            info.skirt_outline.extend(own.skirt_outline.iter().map(|p| {
                [
                    p[0] + f64::from(c.shift[0]) / crate::geom::SCALE,
                    p[1] + f64::from(c.shift[1]) / crate::geom::SCALE,
                ]
            }));
        }
    }
    // Each plate layer holds the copies' paths in print order and is timed and cooled as one layer. The layers
    // are made side by side: on a full plate this was a good part of the slice on one thread.
    let configs = outs
        .iter()
        .flatten()
        .next()
        .map_or(&[][..], |o| o.configs.as_slice());
    let count = outs.iter().flatten().map(|o| o.layers.len()).max().unwrap_or(0);
    let merged: Vec<LayerPaths> = crate::par::map_range(0..u32::try_from(count).unwrap_or(u32::MAX), |i| {
        let mut layer: Option<LayerPaths> = None;
        let here = |c: &&crate::session::Instance| {
            outs.get(c.sub)
                .and_then(Option::as_ref)
                .is_some_and(|o| o.layers.get(i as usize).is_some())
        };
        // A layer that some copies do not reach orders the ones it has.
        let on: Vec<&crate::session::Instance> = copies.iter().copied().filter(here).collect();
        let on = if on.len() == copies.len() {
            on
        } else {
            in_order(rule, &on, &centers)
        };
        for c in &on {
            let Some(l) = outs
                .get(c.sub)
                .and_then(Option::as_ref)
                .and_then(|o| o.layers.get(i as usize))
            else {
                continue;
            };
            let mut l = l.clone();
            move_layer(&mut l, c.shift);
            crate::owners::to_plate(&mut l, c.object);
            match layer.as_mut() {
                Some(dst) => append_layer(dst, l),
                None => layer = Some(l),
            }
        }
        let mut l = layer?;
        let own = usize::from(l.cfg)
            .checked_sub(1)
            .and_then(|i| configs.get(i))
            .unwrap_or(config);
        crate::paths::cool(&mut l, own);
        Some(l)
    })
    .into_iter()
    .flatten()
    .collect();
    let Some(mut out) = outs.iter_mut().find_map(Option::take) else {
        return session.slice_object_range(config, 0..0, progress);
    };
    for other in outs.into_iter().flatten() {
        out.plate_top_z = out.plate_top_z.max(other.plate_top_z);
        for w in other.warnings {
            if !out.warnings.contains(&w) {
                out.warnings.push(w);
            }
        }
    }
    out.layers = merged;
    out.layer_count = session.layer_count();
    out.first_layer = layers.start;
    out.tool_count = session.tool_count();
    out.plate_bounds = session.plate_bounds();
    out.first_layer_info = info;
    out.objects = session.footprints().to_vec();
    Ok(out)
}

/// `copies` in print order on a layer by `rule` (`objorder::order_by`), numbered for its ties by their plate objects.
fn in_order<'a>(
    rule: crate::objorder::Rule,
    copies: &[&'a crate::session::Instance],
    center: &dyn Fn(&crate::session::Instance) -> [f64; 2],
) -> Vec<&'a crate::session::Instance> {
    let mut numbered = copies.to_vec();
    crate::sorting::sort_by_key(&mut numbered, |c| c.object);
    let centers: Vec<[f64; 2]> = numbered.iter().map(|c| center(c)).collect();
    crate::objorder::order_by(rule, &centers)
        .into_iter()
        .filter_map(|k| numbered.get(k).copied())
        .collect()
}

/// Whether a first layer's extent (internal units) comes within a line width of the bed's edge or of an excluded
/// area or the nozzle wrap check corner, or past them: where a brim may have been cut to the bed.
fn near_bed_edge(cfg: &PrintConfig) -> impl Fn(&[i32; 4]) -> bool {
    let to_mm = |v: i32| f64::from(v) / crate::geom::SCALE;
    let margin = cfg.line_width.max(0.0);
    let bed = cfg.bed_rect();
    let zones: Vec<[f64; 4]> = crate::preflight::keep_out_zones(cfg)
        .iter()
        .map(|z| {
            z.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
                [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]
            })
        })
        .collect();
    move |e: &[i32; 4]| {
        let [x0, y0, x1, y1] = e.map(to_mm);
        x0 < bed[0] + margin
            || y0 < bed[1] + margin
            || x1 > bed[2] - margin
            || y1 > bed[3] - margin
            || zones
                .iter()
                .any(|z| x0 < z[2] + margin && z[0] - margin < x1 && y0 < z[3] + margin && z[1] - margin < y1)
    }
}

/// Bounds of a layer's points, internal units.
fn extent(l: Option<&LayerPaths>) -> Option<[i32; 4]> {
    let mut it = l?.points.iter();
    let f = it.next()?;
    Some(it.fold([f.x, f.y, f.x, f.y], |b, p| {
        [b[0].min(p.x), b[1].min(p.y), b[2].max(p.x), b[3].max(p.y)]
    }))
}

/// Moves a layer's paths and areas by `shift`, internal units.
fn move_layer(l: &mut LayerPaths, shift: [i32; 2]) {
    let moved = |shapes: &mut crate::perimeters::Shapes| {
        for p in shapes.iter_mut().flatten().flatten() {
            p.x += shift[0];
            p.y += shift[1];
        }
    };
    for p in &mut l.points {
        p.x += shift[0];
        p.y += shift[1];
    }
    if let Some(a) = l.areas.as_mut() {
        for s in [&mut a.slice, &mut a.top, &mut a.bottom, &mut a.solid] {
            moved(s);
        }
    }
    if let Some(s) = l.support_areas.as_mut() {
        moved(&mut s.islands);
    }
    if let Some(s) = l.lift_overhangs.as_mut() {
        moved(s);
    }
    for p in l.joins.iter_mut().flatten() {
        p.x += shift[0];
        p.y += shift[1];
    }
}

/// Adds the points of `l` after those of `dst`, with their own heights and flows (scarf seams).
pub(crate) fn append_points(dst: &mut LayerPaths, l: &mut LayerPaths) {
    // Per point heights and flows: a layer without them prints at its own height and usual flow.
    if !dst.zs.is_empty() || !l.zs.is_empty() {
        for x in [&mut *dst, &mut *l] {
            if x.zs.is_empty() {
                x.zs = vec![x.z; x.points.len()];
                x.flows = vec![1.0; x.points.len()];
            }
        }
        dst.zs.append(&mut l.zs);
        dst.flows.append(&mut l.flows);
    }
    dst.points.append(&mut l.points);
}

/// Adds the paths and areas of `l` after those of `dst` (the same layer of another copy).
fn append_layer(dst: &mut LayerPaths, mut l: LayerPaths) {
    let shift = u32::try_from(dst.points.len()).unwrap_or(0);
    append_points(dst, &mut l);
    for mut p in l.paths {
        p.start += shift;
        p.end += shift;
        dst.paths.push(p);
    }
    match (dst.areas.as_mut(), l.areas) {
        (Some(d), Some(a)) => {
            let a = *a;
            d.slice.extend(a.slice);
            d.top.extend(a.top);
            d.bottom.extend(a.bottom);
            d.solid.extend(a.solid);
        }
        (None, Some(a)) => dst.areas = Some(a),
        _ => {}
    }
    match (dst.support_areas.as_mut(), l.support_areas) {
        (Some(d), Some(a)) => {
            // Planned owners stay one per island: an island without one has none.
            if !d.owners.is_empty() || !a.owners.is_empty() {
                d.owners.resize(d.islands.len(), crate::preview::OBJECT_NONE);
                let mut own = a.owners;
                own.resize(a.islands.len(), crate::preview::OBJECT_NONE);
                d.owners.extend(own);
            }
            d.islands.extend(a.islands);
        }
        (None, Some(a)) => dst.support_areas = Some(a),
        _ => {}
    }
    match (dst.lift_overhangs.as_mut(), l.lift_overhangs) {
        (Some(d), Some(a)) => d.extend(*a),
        (None, Some(a)) => dst.lift_overhangs = Some(a),
        _ => {}
    }
    dst.joins.append(&mut l.joins);
}
