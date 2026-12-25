// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! Safety preflight. Two passes, both run by [`crate::api`] so every entry
//! point (CLI, FFI, WASM, cloud, MCP) gets them:
//!
//! - [`clamp_config`] runs before slicing. It pulls layer height, line width,
//!   temperatures and speeds inside the nozzle and machine limits and reports
//!   each change as a warning, and it rejects values no printer can use.
//! - [`check_toolpaths`] runs on the sliced paths. Every extrusion move must
//!   stay on the real bed polygon and outside every `bed_exclude_area`, and
//!   every layer (with its z-hop) must fit under the printable height. Any
//!   miss is an error that blocks the file.
//!
//! Errors block; warnings are shown and need a person's yes.

use crate::config::PrintConfig;
use crate::fm::Fm;
use crate::gcode_lint::{Limits, Severity};
use crate::geom::SCALE;
use crate::output::{Feature, SliceOutput};
use serde_json::Value;

/// One finding of the preflight.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Issue {
    pub code: &'static str,
    pub severity: Severity,
    pub message: String,
    /// First layer where it happens, 0-based, for toolpath findings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer: Option<u32>,
}

impl Issue {
    fn new(code: &'static str, severity: Severity, message: String) -> Self {
        Self {
            code,
            severity,
            message,
            layer: None,
        }
    }
}

/// True when any issue blocks.
pub fn blocks(issues: &[Issue]) -> bool {
    issues.iter().any(|i| i.severity == Severity::Error)
}

/// Text of the blocking issues, for an error message.
pub fn blocking_text(issues: &[Issue]) -> String {
    issues
        .iter()
        .filter(|i| i.severity == Severity::Error)
        .map(|i| i.message.as_str())
        .collect::<Vec<_>>()
        .join("; ")
}

/// Keys a file may never set: `post_process` runs programs on this machine, and
/// the printer host credentials are secrets that belong in the keychain, not in a
/// profile, project, export or log.
pub fn is_never_imported(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    k == "post_process"
        || k.starts_with("printhost_")
            && ["user", "password", "apikey", "api_key", "authorization", "cafile"]
                .iter()
                .any(|s| k.contains(s))
        || [
            "password",
            "apikey",
            "api_key",
            "access_code",
            "secret",
            "token",
            "bearer",
        ]
        .iter()
        .any(|s| k.contains(s))
}

/// Lints rendered custom G-code with the request's limits and trust. Errors block.
pub fn vet_custom(
    section: crate::gcode_lint::Section,
    text: &str,
    cfg: &PrintConfig,
) -> crate::error::Result<()> {
    vet_text(section, text, trust(cfg), &cfg.limits, &[])
}

fn trust(cfg: &PrintConfig) -> crate::gcode_lint::Trust {
    if cfg.untrusted_gcode {
        crate::gcode_lint::Trust::Untrusted
    } else {
        crate::gcode_lint::Trust::Trusted
    }
}

/// Lints a finished file after an edit. Errors block, except as many of each as the file had `before`: those are
/// the engine's own lines (the end's `M84`) or custom G-code that was vetted in its own section.
pub(crate) fn vet_edit(before: &str, after: &str, cfg: &PrintConfig) -> crate::error::Result<()> {
    let lint =
        |text| crate::gcode_lint::lint(text, crate::gcode_lint::Section::Other, trust(cfg), &cfg.limits);
    let mut had = std::collections::BTreeMap::<String, usize>::new();
    for f in lint(before).errors() {
        *had.entry(f.message.clone()).or_default() += 1;
    }
    let after = lint(after);
    let added = after.errors().filter(|f| match had.get_mut(&f.message) {
        Some(n) if *n > 0 => {
            *n -= 1;
            false
        }
        _ => true,
    });
    refuse(added.map(|f| (f.line, f)))
}

/// The refusal that names each finding with its line, or `Ok` when there is none.
fn refuse<'a>(
    errors: impl Iterator<Item = (u32, &'a crate::gcode_lint::Finding)>,
) -> crate::error::Result<()> {
    let errs: Vec<String> = errors
        .map(|(line, f)| format!("line {line}: {} ({})", f.message, f.code))
        .collect();
    if errs.is_empty() {
        return Ok(());
    }
    Err(crate::error::Error::Blocked(format!(
        "custom G-code: {}",
        errs.join("; ")
    )))
}

/// Lints rendered custom G-code as `trust` says. Errors block. A finding names its line by `source_lines`, the
/// template line each rendered line came from, when that has it, so the number is the one the person sees in their
/// settings; else by the rendered line.
pub(crate) fn vet_text(
    section: crate::gcode_lint::Section,
    text: &str,
    trust: crate::gcode_lint::Trust,
    limits: &crate::gcode_lint::Limits,
    source_lines: &[u32],
) -> crate::error::Result<()> {
    let report = crate::gcode_lint::lint(text, section, trust, limits);
    let line = |rendered: u32| {
        usize::try_from(rendered)
            .ok()
            .and_then(|l| l.checked_sub(1))
            .and_then(|i| source_lines.get(i))
            .copied()
            .unwrap_or(rendered)
    };
    refuse(report.errors().map(|f| (line(f.line), f)))
}

/// Tolerance for a point on the edge of the bed or a zone, mm.
pub(crate) const EDGE_TOL_MM: f64 = 0.05;

/// How far a skirt may run past the bed's edge on a Bambu Lab printer, mm, in plate space. Bambu Studio slices a
/// skirt whose outermost centerline lies up to 2.0 mm past the edge, on every side and every Bambu Lab bed measured
/// (P1S, A1, A1 mini), and refuses it beyond; 1.9 stays inside that. Only for Bambu Lab printers, whose travel is
/// known to reach that far: on other machines a nozzle past the bed could hit the frame or an endstop, so their
/// skirts keep `EDGE_TOL_MM` like every other feature. The skirt is cut to the bed before this check
/// (`session::skirt_around`), so this margin only guards.
pub(crate) const BAMBU_SKIRT_EDGE_TOL_MM: f64 = 1.9;

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        Value::Array(a) => a.first().and_then(number),
        _ => None,
    }
}

/// A point as `"12x34"`, `"12,34"` or `[12, 34]`.
pub(crate) fn point(v: &Value) -> Option<[f64; 2]> {
    match v {
        Value::String(s) => {
            let (a, b) = s.split_once('x').or_else(|| s.split_once(','))?;
            Some([a.trim().parse().ok()?, b.trim().parse().ok()?])
        }
        Value::Array(a) if a.len() == 2 => Some([number(a.first()?)?, number(a.get(1)?)?]),
        _ => None,
    }
}

/// The exclusion zones of `bed_exclude_area`: several from a list of lists, or from a flat list of points
/// one per four points, as Orca reads it (`PartPlate::calc_bounding_boxes` makes a box of each four; the
/// Qidi X-Plus 4 lists two corner strips joined along the bed's edges that way). A shorter tail is dropped,
/// as Orca drops it, and so are zones with fewer than 3 points.
pub fn exclude_zones(cfg: &PrintConfig) -> Vec<Vec<[f64; 2]>> {
    let Some(Value::Array(items)) = cfg.raw.get("bed_exclude_area") else {
        return Vec::new();
    };
    let nested = items
        .iter()
        .all(|i| matches!(i, Value::Array(a) if a.len() != 2 || a.first().is_some_and(Value::is_array)));
    let zones: Vec<Vec<[f64; 2]>> = if nested && !items.is_empty() {
        items
            .iter()
            .filter_map(|z| match z {
                Value::Array(pts) => Some(pts.iter().filter_map(point).collect()),
                _ => None,
            })
            .collect()
    } else {
        let pts: Vec<[f64; 2]> = items.iter().filter_map(point).collect();
        if pts.len() <= 4 {
            vec![pts]
        } else {
            // A group that is only a line (the X-Plus 4's join along the right edge) excludes nothing.
            let area = |q: &[[f64; 2]; 4]| {
                let twice: f64 = q
                    .iter()
                    .zip(q.iter().cycle().skip(1))
                    .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
                    .sum();
                twice.abs() / 2.0
            };
            pts.as_chunks::<4>()
                .0
                .iter()
                .filter(|q| area(q) > 0.01)
                .map(|q| q.to_vec())
                .collect()
        }
    };
    zones.into_iter().filter(|z| z.len() >= 3).collect()
}

/// The corner the nozzle wrap check runs in (`head_wrap_detect_zone`, the A1 family), when the settings name one:
/// "80x95" from a preset, or [80, 95] once a host has read it into the schema's shape.
pub fn wrap_check_zone(cfg: &PrintConfig) -> Option<Vec<[f64; 2]>> {
    let Some(Value::Array(pts)) = cfg.raw.get("head_wrap_detect_zone") else {
        return None;
    };
    let poly: Vec<[f64; 2]> = pts.iter().filter_map(point).collect();
    (poly.len() >= 3).then_some(poly)
}

/// Every zone the printer keeps clear: the excluded areas (`bed_exclude_area`) and the nozzle wrap check corner
/// (`head_wrap_detect_zone`). The brim and the skirt are cut to the bed less these, and the tower stays out of them. A
/// path that enters an excluded area is refused: an object's by the collision check, which walks the same zones, and
/// any other by the safety preflight (which refuses every path in an excluded area). In the wrap check corner only a
/// skirt is refused, unless the plate's first layer lies wholly inside it: an object's own paths and travels may go
/// there, and the printer then skips its check.
pub fn keep_out_zones(cfg: &PrintConfig) -> Vec<Vec<[f64; 2]>> {
    let mut zones = exclude_zones(cfg);
    zones.extend(wrap_check_zone(cfg));
    zones
}

/// Point inside or on the border (within `tol`) of a polygon.
fn near_or_inside(poly: &[[f64; 2]], x: f64, y: f64, tol: f64) -> bool {
    let n = poly.len();
    let mut inside = false;
    for i in 0..n {
        let (Some(a), Some(b)) = (poly.get(i), poly.get((i + 1) % n)) else {
            continue;
        };
        if dist_to_segment(x, y, a, b) <= tol {
            return true;
        }
        if (a[1] > y) != (b[1] > y) && x < (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
    }
    inside
}

/// A point of the segment `a`-`b` that lies more than `tol` inside `poly` (with `inside`) or more than `tol` outside
/// it (without), or None. The segment is cut where it crosses the polygon's edges and each piece is tried at its
/// quarter points and middle (and at the segment's own ends), so a move whose ends both lie clear can still be
/// caught running through the polygon. A segment that only runs along or touches an edge, within `tol`, is clear.
pub(crate) fn segment_reaches(
    poly: &[[f64; 2]],
    a: [f64; 2],
    b: [f64; 2],
    inside: bool,
    tol: f64,
) -> Option<[f64; 2]> {
    let n = poly.len();
    if n < 3 {
        return None;
    }
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let mut cuts = vec![0.0, 1.0];
    for i in 0..n {
        let (Some(c), Some(d)) = (poly.get(i), poly.get((i + 1) % n)) else {
            continue;
        };
        let (ex, ey) = (d[0] - c[0], d[1] - c[1]);
        let den = dx * ey - dy * ex;
        if den.abs() < 1e-12 {
            continue;
        }
        let t = ((c[0] - a[0]) * ey - (c[1] - a[1]) * ex) / den;
        let u = ((c[0] - a[0]) * dy - (c[1] - a[1]) * dx) / den;
        if t > 0.0 && t < 1.0 && (-1e-9..=1.0 + 1e-9).contains(&u) {
            cuts.push(t);
        }
    }
    crate::sorting::sort_by(&mut cuts, f64::total_cmp);
    let clear = |t: f64| -> Option<[f64; 2]> {
        let p = [a[0] + t * dx, a[1] + t * dy];
        let depth = (0..n)
            .filter_map(|i| Some(dist_to_segment(p[0], p[1], poly.get(i)?, poly.get((i + 1) % n)?)))
            .fold(f64::INFINITY, f64::min);
        (depth > tol && near_or_inside(poly, p[0], p[1], 0.0) == inside).then_some(p)
    };
    if let Some(p) = clear(0.0).or_else(|| clear(1.0)) {
        return Some(p);
    }
    cuts.windows(2).find_map(|w| {
        let [t0, t1] = w else { return None };
        [0.5, 0.25, 0.75]
            .into_iter()
            .find_map(|f| clear(t0 + (t1 - t0) * f))
    })
}

/// Where a travel from `a` to `b` meets the zone `poly`, or None: a travel that runs more than `tol` inside it, or
/// one that passes closer to it than `clearance` (the nozzle's width) and closer than either of its own ends. A travel
/// leaving a print path that runs along the zone's edge starts that close by right, so only coming closer on the way
/// counts.
pub(crate) fn travel_meets(
    poly: &[[f64; 2]],
    a: [f64; 2],
    b: [f64; 2],
    clearance: f64,
    tol: f64,
) -> Option<[f64; 2]> {
    if let Some(p) = segment_reaches(poly, a, b, true, tol) {
        return Some(p);
    }
    let n = poly.len();
    let edge_dist = |p: [f64; 2]| {
        (0..n)
            .filter_map(|i| Some(dist_to_segment(p[0], p[1], poly.get(i)?, poly.get((i + 1) % n)?)))
            .fold(f64::INFINITY, f64::min)
    };
    // The travel's closest approach to the zone's edge: at a corner of the zone, or at an end of the travel.
    let mut best: Option<(f64, [f64; 2])> = None;
    let mut consider = |d: f64, p: [f64; 2]| {
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, p));
        }
    };
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    for c in poly {
        let t = if len2 == 0.0 {
            0.0
        } else {
            (((c[0] - a[0]) * dx + (c[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
        };
        let p = [a[0] + t * dx, a[1] + t * dy];
        consider(dist_to_segment(c[0], c[1], &a, &b), p);
    }
    for p in [a, b] {
        consider(edge_dist(p), p);
    }
    // Two segments that do not cross are closest at an end of one of them; one that crosses an edge enters the
    // zone, which the first test found unless it only grazes a corner, within `tol`.
    let (d, p) = best?;
    let ends = edge_dist(a).min(edge_dist(b));
    (d < clearance && d + tol < ends).then_some(p)
}

fn dist_to_segment(x: f64, y: f64, a: &[f64; 2], b: &[f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 {
        0.0
    } else {
        (((x - a[0]) * dx + (y - a[1]) * dy) / len2).clamp(0.0, 1.0)
    };
    ((x - (a[0] + t * dx)).m_powi(2) + (y - (a[1] + t * dy)).m_powi(2)).sqrt()
}

fn bounds(poly: &[[f64; 2]]) -> [f64; 4] {
    let mut r = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for p in poly {
        r[0] = r[0].min(p[0]);
        r[1] = r[1].min(p[1]);
        r[2] = r[2].max(p[0]);
        r[3] = r[3].max(p[1]);
    }
    r
}

fn is_axis_rect(poly: &[[f64; 2]]) -> bool {
    poly.len() == 4
        && (0..4).all(|i| {
            let (Some(a), Some(b)) = (poly.get(i), poly.get((i + 1) % 4)) else {
                return false;
            };
            (a[0] - b[0]).abs() < 1e-9 || (a[1] - b[1]).abs() < 1e-9
        })
}

/// Bed shape and zones of one settings index: (index, polygon, bounds, is an axis rectangle, zones, the edge
/// tolerance of the skirt).
type BedCache = (u16, Vec<[f64; 2]>, [f64; 4], bool, Vec<Zone>, f64);

struct Zone {
    poly: Vec<[f64; 2]>,
    bbox: [f64; 4],
    /// The nozzle wrap check corner, not an excluded area: the refusal names it.
    wrap: bool,
}

/// The keep-out zones of `cfg` with their bounds: the excluded areas, then the wrap check corner.
fn zone_list(cfg: &PrintConfig) -> Vec<Zone> {
    let wrap = wrap_check_zone(cfg);
    exclude_zones(cfg)
        .into_iter()
        .map(|p| (p, false))
        .chain(wrap.map(|p| (p, true)))
        .map(|(poly, wrap)| {
            let bbox = bounds(&poly);
            Zone { poly, bbox, wrap }
        })
        .collect()
}

/// Checks the toolpaths of `out` against the bed polygon, exclusion zones and
/// printable height of each layer's settings.
pub fn check_toolpaths(out: &SliceOutput, base: &PrintConfig) -> Vec<Issue> {
    let mut outside = Count::default();
    let mut outside_feature = None;
    // The objects whose own paths leave the bed, and the object the first point off it belongs to (none for the
    // skirt, a shared brim or the prime tower).
    let mut off_objects = std::collections::BTreeSet::new();
    let mut first_owner: Option<usize> = None;
    let mut in_zone = Count::default();
    let mut too_tall = Count::default();
    // On a printer with two extruders, each filament's paths stay inside its extruder's reach
    // (`extruder_printable_area`), as Orca's GCodeProcessor::check_multi_extruder_gcode_valid requires.
    let reach = out.filament_map.as_ref().map(|m| {
        let ext = crate::nozzles::extruders(base);
        (m, crate::nozzles::reach_boxes(base, ext))
    });
    let mut unreachable = Count::default();
    let mut unreachable_by = (0u8, 0usize, Feature::OuterWall);
    // The object of the first path past its extruder's reach, of the first move into an excluded area (with its
    // feature), and of the first layer over the height.
    let mut unreachable_owner: Option<usize> = None;
    let mut zone_first: (Feature, Option<usize>) = (Feature::OuterWall, None);
    let mut zone_wrap = false;
    let mut tall_owner: Option<usize> = None;
    let mut bed_cache: Vec<BedCache> = Vec::new();
    let wrap_free = !base.print_by_object() && crate::customgcode::wholly_in_head_wrap_detect_zone(base, out);
    for l in &out.layers {
        if !bed_cache.iter().any(|(k, ..)| *k == l.cfg) {
            let c = out.config_at(base, l.cfg);
            let poly = c.printable_area.clone();
            let bb = bounds(&poly);
            let rect = is_axis_rect(&poly);
            let mut zones = zone_list(c);
            // A plate whose first layer lies wholly in the nozzle wrap check corner keeps nothing out of it, its
            // skirt included: the printer skips its check there.
            if wrap_free {
                zones.retain(|z| !z.wrap);
            }
            let skirt_tol = if crate::firmware::bambu_printer(c, c.gcode_flavor) {
                BAMBU_SKIRT_EDGE_TOL_MM
            } else {
                EDGE_TOL_MM
            };
            bed_cache.push((l.cfg, poly, bb, rect, zones, skirt_tol));
        }
        let Some((_, poly, bb, rect, zones, skirt_tol)) = bed_cache.iter().find(|(k, ..)| *k == l.cfg) else {
            continue;
        };
        let c = out.config_at(base, l.cfg);
        let top = f64::from(l.z) + if c.z_hop > 0.0 { c.z_hop } else { 0.0 };
        if top > c.printable_height + 1e-3 {
            if too_tall.n == 0 {
                tall_owner = l.paths.iter().find_map(|p| object_of(out, p));
            }
            too_tall.hit(l.index, 0.0, f64::from(l.z), top);
        }
        for p in &l.paths {
            let pts = l.path_points(p);
            // The bed's edge tolerance for this path: wider for a skirt on a Bambu Lab printer.
            let tol = if p.feature == Feature::Skirt {
                *skirt_tol
            } else {
                EDGE_TOL_MM
            };
            for (i, pt) in pts.iter().enumerate() {
                let (x, y) = (f64::from(pt.x) / SCALE, f64::from(pt.y) / SCALE);
                // The move from the point before: on a bed or zone that is not convex, or a zone the move runs
                // through, its ends alone do not tell.
                let from = i
                    .checked_sub(1)
                    .and_then(|k| pts.get(k))
                    .map_or([x, y], |q| [f64::from(q.x) / SCALE, f64::from(q.y) / SCALE]);
                let in_bbox = x >= bb[0] - tol && x <= bb[2] + tol && y >= bb[1] - tol && y <= bb[3] + tol;
                let off = if !in_bbox || (!*rect && !near_or_inside(poly, x, y, tol)) {
                    Some([x, y])
                } else if *rect {
                    None
                } else {
                    segment_reaches(poly, from, [x, y], false, tol)
                };
                if let Some(q) = off {
                    let owner = object_of(out, p);
                    if outside.n == 0 {
                        outside_feature = Some(p.feature);
                        first_owner = owner;
                    }
                    off_objects.extend(owner);
                    outside.hit(l.index, q[0], q[1], 0.0);
                    continue;
                }
                if let Some((m, boxes)) = &reach {
                    let e = m.extruder_of(p.tool);
                    if let Some(Some(r)) = boxes.get(e)
                        && (x < r[0] - EDGE_TOL_MM
                            || x > r[2] + EDGE_TOL_MM
                            || y < r[1] - EDGE_TOL_MM
                            || y > r[3] + EDGE_TOL_MM)
                    {
                        if unreachable.n == 0 {
                            unreachable_by = (p.tool, e, p.feature);
                            unreachable_owner = object_of(out, p);
                        }
                        unreachable.hit(l.index, x, y, 0.0);
                    }
                }
                for z in zones {
                    // In the wrap check corner only the skirt is held: an object may print there, and the printer
                    // then skips its check (`in_head_wrap_detect_zone`).
                    if z.wrap && p.feature != Feature::Skirt {
                        continue;
                    }
                    // Only moves that run clearly inside a zone: touching or running along its edge is allowed.
                    let reach = [from[0].min(x), from[1].min(y), from[0].max(x), from[1].max(y)];
                    if reach[2] > z.bbox[0] + EDGE_TOL_MM
                        && reach[0] < z.bbox[2] - EDGE_TOL_MM
                        && reach[3] > z.bbox[1] + EDGE_TOL_MM
                        && reach[1] < z.bbox[3] - EDGE_TOL_MM
                        && let Some(q) = segment_reaches(&z.poly, from, [x, y], true, EDGE_TOL_MM)
                    {
                        if in_zone.n == 0 {
                            zone_first = (p.feature, object_of(out, p));
                            zone_wrap = z.wrap;
                        }
                        in_zone.hit(l.index, q[0], q[1], 0.0);
                    }
                }
            }
        }
    }
    let mut issues = Vec::new();
    if outside.n > 0 {
        let feature = outside_feature
            .map_or("toolpath", Feature::gcode_label)
            .to_lowercase();
        let tower = outside_feature == Some(Feature::PrimeTower) && off_objects.is_empty();
        // A point that belongs to no object (the skirt, a shared brim) goes with the object nearest it, as moving that
        // object moves it too. The prime tower has a place of its own.
        let nearest = if first_owner.is_none() && !tower {
            nearest_object(out, [outside.x, outside.y])
        } else {
            None
        };
        let whose = whose(out, &feature, first_owner, nearest);
        let mut movers: Vec<usize> = off_objects.iter().copied().collect();
        if movers.is_empty() {
            movers.extend(nearest);
        }
        let fix = if tower {
            "move the prime tower onto the bed".to_owned()
        } else {
            match movers.as_slice() {
                [] => "move the objects onto the bed or arrange the plate".to_owned(),
                [one] => format!(
                    "move {} onto the bed or arrange the plate",
                    object_name(out, *one)
                ),
                many if many.len() <= 3 => format!(
                    "move {} onto the bed or arrange the plate",
                    join_and(&many.iter().map(|&o| object_name(out, o)).collect::<Vec<_>>())
                ),
                many => format!(
                    "move the {} objects onto the bed or arrange the plate",
                    many.len()
                ),
            }
        };
        let mut i = Issue::new(
            "outside_bed",
            Severity::Error,
            format!(
                "toolpaths lie outside the printable area from layer {} (X{:.1} Y{:.1}, {whose}), {}; {fix}",
                outside.layer + 1,
                outside.x,
                outside.y,
                counted(&outside, "point", "points"),
            ),
        );
        i.layer = Some(outside.layer);
        issues.push(i);
    }
    if unreachable.n > 0 {
        let (slot, e, feature) = unreachable_by;
        let feature = feature.gcode_label().to_lowercase();
        let nearest = if unreachable_owner.is_none() {
            nearest_object(out, [unreachable.x, unreachable.y])
        } else {
            None
        };
        let part = unreachable_owner
            .or(nearest)
            .map_or_else(|| "the part".to_owned(), |o| object_name(out, o));
        let mut i = Issue::new(
            "outside_extruder_reach",
            Severity::Error,
            format!(
                "toolpaths of filament {slot} lie outside the reach of extruder {} from layer {} (X{:.1} Y{:.1}, {}), {}; map the filament to the other extruder or move {part}",
                e + 1,
                unreachable.layer + 1,
                unreachable.x,
                unreachable.y,
                whose(out, &feature, unreachable_owner, nearest),
                counted(&unreachable, "point", "points"),
            ),
        );
        i.layer = Some(unreachable.layer);
        issues.push(i);
    }
    if in_zone.n > 0 {
        let mut i = Issue::new("in_exclusion_zone", Severity::Error, {
            let (feature, owner) = zone_first;
            let feature = feature.gcode_label().to_lowercase();
            let nearest = if owner.is_none() {
                nearest_object(out, [in_zone.x, in_zone.y])
            } else {
                None
            };
            let bridge = (zone_first.0 == Feature::Skirt && owner.is_none())
                .then(|| plate_skirt_bridge(out, base, [in_zone.x, in_zone.y]))
                .flatten();
            let fix = if let Some((a, b)) = bridge {
                format!(
                    "the skirt round the whole plate runs into it between {} and {}: move them apart or give each part a skirt of its own",
                    object_name(out, a),
                    object_name(out, b)
                )
            } else {
                owner.or(nearest).map_or_else(
                    || "move the objects out of it or arrange the plate".to_owned(),
                    |o| format!("move {} out of it or arrange the plate", object_name(out, o)),
                )
            };
            // The wrap check corner keeps the excluded area's words, which hosts read, and says which it is.
            let area = if zone_wrap {
                "an excluded bed area (the nozzle wrap check corner)"
            } else {
                "an excluded bed area"
            };
            format!(
                "toolpaths enter {area} from layer {} (X{:.1} Y{:.1}, {}), {}; {fix}",
                in_zone.layer + 1,
                in_zone.x,
                in_zone.y,
                whose(out, &feature, owner, nearest),
                counted(&in_zone, "move", "moves"),
            )
        });
        i.layer = Some(in_zone.layer);
        issues.push(i);
    }
    if too_tall.n > 0 {
        let mut i = Issue::new(
            "over_height",
            Severity::Error,
            format!(
                "layers reach above the printable height (with z-hop) from layer {} (Z{:.2} mm{}), {}",
                too_tall.layer + 1,
                too_tall.z,
                tall_owner.map_or_else(String::new, |o| format!(", {}", object_name(out, o))),
                counted(&too_tall, "layer", "layers"),
            ),
        );
        i.layer = Some(too_tall.layer);
        issues.push(i);
    }
    issues
}

/// What the second head of a dual-head printer does while the first prints: copy every move a fixed distance to the
/// right (duplication), or mirror every move about the middle of the X travel (mirror). Either way it prints a second
/// part from the same moves, and that part has to land on the bed too. Marlin's `M605` sets the first two; Klipper's
/// `SET_DUAL_CARRIAGE` sets the last two.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CopyMode {
    /// The copy prints this many mm to the right of the move (`M605 S2`).
    Shift(f64),
    /// The copy mirrors the move about this X, mm (`M605 S3`).
    Mirror(f64),
    /// `SET_DUAL_CARRIAGE MODE=COPY`: the copy prints as far to the right as the carriages stand apart when the mode
    /// is set, which the command does not say; taken as this many mm, half the X travel.
    CarriageCopy(f64),
    /// `SET_DUAL_CARRIAGE MODE=MIRROR`: the copy mirrors the move about this X, mm, the middle of the travel.
    CarriageMirror(f64),
}

impl CopyMode {
    /// Where the copy of a move to `p` prints.
    fn copy(self, p: [f64; 2]) -> [f64; 2] {
        match self {
            Self::Shift(d) | Self::CarriageCopy(d) => [p[0] + d, p[1]],
            Self::Mirror(mid) | Self::CarriageMirror(mid) => [2.0 * mid - p[0], p[1]],
        }
    }
}

/// The copy mode the rendered start G-code `start` leaves the printer in, from its last `M605` with `S2`
/// (duplication) or `S3` (mirror) outside a comment; another `M605` mode (one head, auto-park, backup) clears it.
/// A duplication with an `X` word shifts the copy that far; without one the firmware shifts it half the bed's X
/// travel. Klipper's `SET_DUAL_CARRIAGE` counts the same way: `MODE=COPY` copies, `MODE=MIRROR` mirrors, and any
/// other mode, or none given (the primary carriage alone), clears it. A copy there shifts as far as the carriages
/// stand apart, which the command does not say, so half the travel is taken. Macros are not expanded: what they do
/// lives on the printer. The travel and the middle come from the printer's `printable_area`.
pub fn copy_mode(start: &str, cfg: &PrintConfig) -> Option<CopyMode> {
    let bb = bounds(&cfg.printable_area);
    let (lo, hi) = (bb[0], bb[2]);
    let mut mode = None;
    for line in start.lines() {
        let code = line.split(';').next().unwrap_or("");
        let mut words = code.split_whitespace();
        let Some(first) = words.next() else {
            continue;
        };
        if first.eq_ignore_ascii_case("SET_DUAL_CARRIAGE") {
            // Klipper also takes `#` as a comment
            let picked = code
                .split('#')
                .next()
                .unwrap_or("")
                .split_whitespace()
                .skip(1)
                .filter_map(|w| w.split_once('='))
                .filter(|(k, _)| k.eq_ignore_ascii_case("MODE"))
                .map(|(_, v)| v.to_ascii_uppercase())
                .last();
            mode = match picked.as_deref() {
                Some("COPY") => Some(CopyMode::CarriageCopy((hi - lo) / 2.0)),
                Some("MIRROR") => Some(CopyMode::CarriageMirror(f64::midpoint(lo, hi))),
                _ => None,
            };
            continue;
        }
        if !first.eq_ignore_ascii_case("M605") {
            continue;
        }
        let mut s = None;
        let mut x = None;
        for w in words {
            let (letter, value) = w.split_at(w.chars().next().map_or(0, char::len_utf8));
            match letter {
                "S" | "s" => s = value.parse::<f64>().ok(),
                "X" | "x" => x = value.parse::<f64>().ok(),
                _ => {}
            }
        }
        mode = match s {
            Some(v) if (v - 2.0).abs() < 1e-9 => {
                Some(CopyMode::Shift(x.filter(|d| *d > 0.0).unwrap_or((hi - lo) / 2.0)))
            }
            Some(v) if (v - 3.0).abs() < 1e-9 => Some(CopyMode::Mirror(f64::midpoint(lo, hi))),
            _ => None,
        };
    }
    mode
}

/// The moves of `out` whose copy (see [`CopyMode`]) would not print where the printer can: the copy of the move off
/// the bed's X travel or inside one of its `bed_exclude_area` zones, or, in mirror mode, a move past the middle,
/// where the two heads would cross. Errors block.
pub fn check_copy(out: &SliceOutput, base: &PrintConfig, mode: CopyMode) -> Vec<Issue> {
    let bb = bounds(&base.printable_area);
    let zones: Vec<Zone> = zone_list(base);
    let mut past = Count::default();
    let mut first: Option<(usize, [f64; 2], &'static str)> = None;
    for l in &out.layers {
        for p in &l.paths {
            let pts = l.path_points(p);
            for (i, pt) in pts.iter().enumerate() {
                let at = [f64::from(pt.x) / SCALE, f64::from(pt.y) / SCALE];
                let from = i
                    .checked_sub(1)
                    .and_then(|k| pts.get(k))
                    .map_or(at, |q| [f64::from(q.x) / SCALE, f64::from(q.y) / SCALE]);
                let (c, cf) = (mode.copy(at), mode.copy(from));
                let why = if matches!(mode, CopyMode::Mirror(mid) | CopyMode::CarriageMirror(mid) if at[0] > mid + EDGE_TOL_MM)
                {
                    Some("where the two heads would cross")
                } else if c[0] < bb[0] - EDGE_TOL_MM || c[0] > bb[2] + EDGE_TOL_MM {
                    Some("past the bed")
                } else if zones.iter().any(|z| {
                    let reach = [cf[0].min(c[0]), cf[1].min(c[1]), cf[0].max(c[0]), cf[1].max(c[1])];
                    reach[2] > z.bbox[0] + EDGE_TOL_MM
                        && reach[0] < z.bbox[2] - EDGE_TOL_MM
                        && reach[3] > z.bbox[1] + EDGE_TOL_MM
                        && reach[1] < z.bbox[3] - EDGE_TOL_MM
                        && segment_reaches(&z.poly, cf, c, true, EDGE_TOL_MM).is_some()
                }) {
                    Some("in an excluded bed area")
                } else {
                    None
                };
                if let Some(why) = why {
                    if past.n == 0 {
                        first = Some((
                            object_of(out, p)
                                .or_else(|| nearest_object(out, at))
                                .unwrap_or(usize::MAX),
                            c,
                            why,
                        ));
                    }
                    past.hit(l.index, at[0], at[1], 0.0);
                }
            }
        }
    }
    let Some((owner, c, why)) = first else {
        return Vec::new();
    };
    let part = if owner == usize::MAX {
        "the parts".to_owned()
    } else {
        object_name(out, owner)
    };
    let what = match mode {
        CopyMode::Shift(d) => format!(
            "prints a copy {} mm to the right (M605 S2, duplication mode)",
            crate::firmware::fmt_g(d)
        ),
        CopyMode::Mirror(mid) => format!(
            "mirrors every move about X{} (M605 S3, mirror mode)",
            crate::firmware::fmt_g(mid)
        ),
        CopyMode::CarriageCopy(d) => format!(
            "prints a copy {} mm to the right (SET_DUAL_CARRIAGE MODE=COPY, copy mode; the command does not say how far apart the carriages stand, so half the X travel is assumed)",
            crate::firmware::fmt_g(d)
        ),
        CopyMode::CarriageMirror(mid) => format!(
            "mirrors every move about X{} (SET_DUAL_CARRIAGE MODE=MIRROR, mirror mode)",
            crate::firmware::fmt_g(mid)
        ),
    };
    // Which way helps depends on where the copy lands. A shifted copy lands to the right of the part, so the part
    // moves left. A mirrored copy lands on the far side of the middle: past the right edge or in a right-side
    // excluded area, the part sits too far out and moves toward the middle; crossing heads mean the part reaches
    // past the middle and has to stay on its left.
    let hint = match mode {
        CopyMode::Shift(_) | CopyMode::CarriageCopy(_) => format!("move {part} toward the left of the bed"),
        CopyMode::Mirror(mid) | CopyMode::CarriageMirror(mid) if why == "where the two heads would cross" => {
            format!("keep {part} left of X{}", crate::firmware::fmt_g(mid))
        }
        CopyMode::Mirror(_) | CopyMode::CarriageMirror(_) => {
            format!("move {part} toward the middle of the bed")
        }
    };
    let mut i = Issue::new(
        "copy_off_bed",
        Severity::Error,
        format!(
            "the start G-code {what}: the copy of the move to X{:.1} Y{:.1} from layer {} ({part}) prints at X{:.1}, {why}, {}; {hint} or print without the copy",
            past.x,
            past.y,
            past.layer + 1,
            c[0],
            counted(&past, "point", "points"),
        ),
    );
    i.layer = Some(past.layer);
    vec![i]
}

/// A count with the layers its hits are on: "1 point in layer 3", "5 points in layers 1 to 27". A sliced plate is
/// checked one shard of layers at a time and refused at the first shard that fails, so a count covers the layers
/// checked, never the whole plate.
fn counted(c: &Count, one: &str, many: &str) -> String {
    let (n, lo, hi) = (c.n, c.layer + 1, c.last + 1);
    let what = if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    };
    if lo == hi {
        format!("{what} in layer {lo}")
    } else {
        format!("{what} in layers {lo} to {hi}")
    }
}

/// The feature at a point and the object it belongs to: "outer wall of "cube"", or for a point of no object (the
/// skirt, a shared brim) "skirt nearest "cube"".
fn whose(out: &SliceOutput, feature: &str, owner: Option<usize>, nearest: Option<usize>) -> String {
    match (owner, nearest) {
        (Some(o), _) => format!("{feature} of {}", object_name(out, o)),
        (None, Some(o)) => format!("{feature} nearest {}", object_name(out, o)),
        (None, None) => feature.to_owned(),
    }
}

/// How far `q` is from the outline `hull` (its edges; a single point for a one-point hull), mm.
fn hull_gap(hull: &[[f64; 2]], q: [f64; 2]) -> f64 {
    match hull {
        [] => f64::INFINITY,
        [only] => (only[0] - q[0]).m_hypot(only[1] - q[1]),
        _ => (0..hull.len())
            .filter_map(|k| Some((hull.get(k)?, hull.get((k + 1) % hull.len())?)))
            .map(|(a, b)| dist_to_segment(q[0], q[1], a, b))
            .fold(f64::INFINITY, f64::min),
    }
}

/// The two objects a plate skirt runs between at `q`, a skirt point in a keep-out zone. With one skirt round the
/// whole plate (printed by layer, no skirt per part, no draft shield), the skirt follows the convex hull of every
/// part, so between two parts it runs along a straight edge that belongs to neither. When `q` lies on such a stretch
/// (more than 1 mm closer to the plate's hull than to any part), moving one part toward the open bed may not clear the
/// zone: the parts have to move apart, or each part needs a skirt of its own.
fn plate_skirt_bridge(out: &SliceOutput, base: &PrintConfig, q: [f64; 2]) -> Option<(usize, usize)> {
    let text = |k: &str, v: &str| matches!(base.raw.get(k), Some(Value::String(t)) if t == v);
    if text("skirt_type", "perobject")
        || text("draft_shield", "enabled")
        || base.print_by_object()
        || out.objects.len() < 2
    {
        return None;
    }
    let hull =
        crate::firmware::convex_hull(out.objects.iter().flat_map(|o| o.hull.iter().copied()).collect());
    let n = hull.len();
    if n < 3 {
        return None;
    }
    let (k, to_plate) = (0..n)
        .filter_map(|k| {
            Some((
                k,
                dist_to_segment(q[0], q[1], hull.get(k)?, hull.get((k + 1) % n)?),
            ))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))?;
    let to_part = out
        .objects
        .iter()
        .map(|o| hull_gap(&o.hull, q))
        .fold(f64::INFINITY, f64::min);
    if to_part - to_plate < 1.0 {
        return None;
    }
    // The edge's two ends are corners of the parts it joins.
    let owner = |p: &[f64; 2]| {
        out.objects.iter().position(|o| {
            o.hull
                .iter()
                .any(|v| (v[0] - p[0]).abs() < 1e-9 && (v[1] - p[1]).abs() < 1e-9)
        })
    };
    let (a, b) = (owner(hull.get(k)?)?, owner(hull.get((k + 1) % n)?)?);
    (a != b).then_some((a, b))
}

/// The plate object a path prints, when it belongs to one (not the skirt, a shared brim or the prime tower).
fn object_of(out: &SliceOutput, p: &crate::output::PathInfo) -> Option<usize> {
    if matches!(p.feature, Feature::Skirt | Feature::PrimeTower | Feature::Custom)
        || p.owner == crate::preview::OBJECT_NONE
    {
        return None;
    }
    Some(usize::from(p.owner)).filter(|&i| i < out.objects.len())
}

/// The object whose outline lies nearest the point `q` (mm) as the messages name it: in quotes, or "the plate" when
/// there are no objects.
pub(crate) fn nearest_name(objects: &[crate::output::ObjectFootprint], q: [f64; 2]) -> String {
    nearest_of(objects, q).map_or_else(|| "the plate".to_owned(), |i| name_of(objects, i))
}

/// The object whose outline lies nearest the point `q`, mm.
fn nearest_object(out: &SliceOutput, q: [f64; 2]) -> Option<usize> {
    nearest_of(&out.objects, q)
}

/// [`nearest_object`] among `objects`.
fn nearest_of(objects: &[crate::output::ObjectFootprint], q: [f64; 2]) -> Option<usize> {
    let gap = |hull: &[[f64; 2]]| -> f64 {
        match hull {
            [] => f64::INFINITY,
            [only] => (only[0] - q[0]).m_hypot(only[1] - q[1]),
            _ => (0..hull.len())
                .filter_map(|k| Some((hull.get(k)?, hull.get((k + 1) % hull.len())?)))
                .map(|(a, b)| {
                    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                    let len2 = dx * dx + dy * dy;
                    let t = if len2 > 0.0 {
                        (((q[0] - a[0]) * dx + (q[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    (a[0] + t * dx - q[0]).m_hypot(a[1] + t * dy - q[1])
                })
                .fold(f64::INFINITY, f64::min),
        }
    };
    objects
        .iter()
        .enumerate()
        .map(|(i, o)| (i, gap(&o.hull)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// An object as the messages name it: its name in quotes, or its id when it has none.
fn object_name(out: &SliceOutput, i: usize) -> String {
    name_of(&out.objects, i)
}

/// [`object_name`] among `objects`.
pub(crate) fn name_of(objects: &[crate::output::ObjectFootprint], i: usize) -> String {
    objects.get(i).map_or_else(
        || format!("object {}", i + 1),
        |o| {
            let n = if o.name.is_empty() { &o.id } else { &o.name };
            format!("\"{n}\"")
        },
    )
}

/// `a`, `a and b`, `a, b and c`.
fn join_and(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[derive(Default)]
struct Count {
    n: u64,
    /// The first hit's layer (0-based), with its point.
    layer: u32,
    /// The last layer (0-based) a hit is on.
    last: u32,
    x: f64,
    y: f64,
    z: f64,
}

impl Count {
    fn hit(&mut self, layer: u32, x: f64, y: f64, z: f64) {
        if self.n == 0 {
            self.layer = layer;
            self.last = layer;
            self.x = x;
            self.y = y;
            self.z = z;
        }
        self.last = self.last.max(layer);
        self.n += 1;
    }
}

// --------------------------------------------------------------------- config

/// Layer height as a share of the nozzle diameter: the most a nozzle can lay down.
const MAX_LAYER_OF_NOZZLE: f64 = 1.0;
/// Least layer height any slicer offers, mm.
const MIN_LAYER_MM: f64 = 0.04;
/// Line width limits as a share of the nozzle diameter.
const MIN_WIDTH_OF_NOZZLE: f64 = 0.1;
const MAX_WIDTH_OF_NOZZLE: f64 = 2.5;

fn raw_number(cfg: &PrintConfig, key: &str) -> Option<f64> {
    cfg.raw.get(key).and_then(number)
}

/// The smallest positive of the first entry of a raw list, or the scalar.
fn machine_limit(cfg: &PrintConfig, key: &str) -> Option<f64> {
    raw_number(cfg, key).filter(|v| *v > 0.0)
}

/// Pulls settings inside the limits and returns what changed (warnings) and
/// what cannot be used at all (errors, the config is then left as it was for those keys).
pub fn clamp_config(cfg: &mut PrintConfig, limits: &Limits) -> Vec<Issue> {
    let mut issues = Vec::new();
    let warn = |code: &'static str, message: String| Issue::new(code, Severity::Warning, message);
    let error = |code: &'static str, message: String| Issue::new(code, Severity::Error, message);

    if !cfg.nozzle_diameter.is_finite() || cfg.nozzle_diameter <= 0.0 {
        issues.push(error(
            "nozzle_diameter",
            "the nozzle diameter must be above 0 mm".to_owned(),
        ));
        return issues;
    }
    if !cfg.filament_diameter.is_finite() || cfg.filament_diameter <= 0.0 {
        issues.push(error(
            "filament_diameter",
            "the filament diameter must be above 0 mm".to_owned(),
        ));
        return issues;
    }
    let nozzle = cfg.nozzle_diameter;

    // Layer height. A height the user set prints as set: the printer's `min_layer_height` and `max_layer_height` bound
    // generated variable layers and support layers, never a fixed or per-object height. Only the nozzle (a layer
    // taller than the nozzle cannot be laid down) and the least height any slicer offers stay hard limits.
    let max_h = nozzle * MAX_LAYER_OF_NOZZLE;
    if !cfg.layer_height.is_finite() || cfg.layer_height <= 0.0 {
        issues.push(error(
            "layer_height",
            "the layer height must be above 0 mm".to_owned(),
        ));
    } else if cfg.layer_height > max_h + 1e-9 {
        issues.push(warn(
            "layer_height_clamped",
            format!(
                "layer height {} mm is above the {max_h:.2} mm this nozzle can print; using {max_h:.2} mm",
                cfg.layer_height
            ),
        ));
        cfg.layer_height = max_h;
    } else if cfg.layer_height < MIN_LAYER_MM - 1e-9 {
        issues.push(warn(
            "layer_height_clamped",
            format!(
                "layer height {} mm is below the {MIN_LAYER_MM:.2} mm minimum; using {MIN_LAYER_MM:.2} mm",
                cfg.layer_height
            ),
        ));
        cfg.layer_height = MIN_LAYER_MM;
    }
    if !cfg.initial_layer_print_height.is_finite() || cfg.initial_layer_print_height <= 0.0 {
        issues.push(error(
            "initial_layer_print_height",
            "the first layer height must be above 0 mm".to_owned(),
        ));
    } else if cfg.initial_layer_print_height > nozzle * MAX_LAYER_OF_NOZZLE + 1e-9 {
        let v = nozzle * MAX_LAYER_OF_NOZZLE;
        issues.push(warn(
            "first_layer_clamped",
            format!(
                "first layer height {} mm is above the nozzle diameter; using {v:.2} mm",
                cfg.initial_layer_print_height
            ),
        ));
        cfg.initial_layer_print_height = v;
    }

    // Line width.
    let (lo_w, hi_w) = (nozzle * MIN_WIDTH_OF_NOZZLE, nozzle * MAX_WIDTH_OF_NOZZLE);
    if !cfg.line_width.is_finite() || cfg.line_width <= 0.0 {
        issues.push(error(
            "line_width",
            "the line width must be above 0 mm".to_owned(),
        ));
    } else if cfg.line_width > hi_w + 1e-9 || cfg.line_width < lo_w - 1e-9 {
        let v = cfg.line_width.clamp(lo_w, hi_w);
        issues.push(warn(
            "line_width_clamped",
            format!(
                "line width {} mm is outside {lo_w:.2} to {hi_w:.2} mm for this nozzle; using {v:.2} mm",
                cfg.line_width
            ),
        ));
        cfg.line_width = v;
    }

    // Temperatures.
    issues.extend(plate_temps(cfg));
    issues.extend(clamp_temperatures(cfg, limits));

    issues.extend(check_materials(cfg, limits));

    // Speeds against the machine's axis limits.
    let axis = [
        machine_limit(cfg, "machine_max_speed_x"),
        machine_limit(cfg, "machine_max_speed_y"),
    ];
    if let Some(cap) = axis.iter().flatten().copied().reduce(f64::min) {
        for (name, v) in [
            ("outer_wall_speed", &mut cfg.outer_wall_speed),
            ("inner_wall_speed", &mut cfg.inner_wall_speed),
            ("sparse_infill_speed", &mut cfg.sparse_infill_speed),
            (
                "internal_solid_infill_speed",
                &mut cfg.internal_solid_infill_speed,
            ),
            ("top_surface_speed", &mut cfg.top_surface_speed),
            ("initial_layer_speed", &mut cfg.initial_layer_speed),
            ("initial_layer_infill_speed", &mut cfg.initial_layer_infill_speed),
        ] {
            if *v > cap {
                issues.push(warn(
                    "speed_clamped",
                    format!("{name} {v} mm/s is above the machine limit of {cap} mm/s; using {cap} mm/s"),
                ));
                *v = cap;
            }
        }
        // Travel is left as the profile asks: Orca writes it as it is (the A1's 700 mm/s against its 500 mm/s
        // axes), the firmware caps each axis, and the time estimate caps it the same way.
    }
    issues
}

/// Holds the nozzle and bed temperatures to the machine's limits. Every config the G-code is
/// written from goes through it: the plate's, and each object's, modifier's and height range's
/// settings on top of it.
pub(crate) fn hold_temperatures(cfg: &mut PrintConfig) -> Vec<Issue> {
    let limits = cfg.limits;
    clamp_temperatures(cfg, &limits)
}

/// [`hold_temperatures`] against `limits`.
fn clamp_temperatures(cfg: &mut PrintConfig, limits: &Limits) -> Vec<Issue> {
    let mut issues = Vec::new();
    let warn = |code: &'static str, message: String| Issue::new(code, Severity::Warning, message);
    let error = |code: &'static str, message: String| Issue::new(code, Severity::Error, message);
    let nozzle_max = limits
        .nozzle_max_c
        .unwrap_or(crate::gcode_lint::FALLBACK_NOZZLE_C);
    let bed_max = limits.bed_max_c.unwrap_or(crate::gcode_lint::FALLBACK_BED_C);
    for (name, list) in [
        ("nozzle_temperature", &mut cfg.nozzle_temperature),
        (
            "nozzle_temperature_initial_layer",
            &mut cfg.nozzle_temperature_initial_layer,
        ),
    ] {
        for t in list.iter_mut() {
            if !t.is_finite() || *t < 0.0 {
                issues.push(error("temperature", format!("{name} must be 0 or more")));
            } else if *t > nozzle_max {
                issues.push(warn(
                    "nozzle_temperature_clamped",
                    format!("{name} {t} C is above the hotend limit of {nozzle_max} C; using {nozzle_max} C"),
                ));
                *t = nozzle_max;
            }
        }
    }
    for (name, v) in [
        ("hot_plate_temp", &mut cfg.hot_plate_temp),
        (
            "hot_plate_temp_initial_layer",
            &mut cfg.hot_plate_temp_initial_layer,
        ),
    ] {
        if !v.is_finite() || *v < 0.0 {
            issues.push(error("temperature", format!("{name} must be 0 or more")));
        } else if *v > bed_max {
            issues.push(warn(
                "bed_temperature_clamped",
                format!("{name} {v} C is above the bed limit of {bed_max} C; using {bed_max} C"),
            ));
            *v = bed_max;
        }
    }
    // Each filament's chamber target, which the start G-code reads as the highest of them
    // (`overall_chamber_temperature`): held to the printer's chamber limit when the request gives one (the H3C
    // heats to 65 C), as the nozzle and bed are. Without a limit it stays as given.
    if let (Some(chamber_max), Some(Value::Array(list))) = (
        limits.chamber_max_c.filter(|c| c.is_finite()),
        cfg.raw.get_mut("chamber_temperature"),
    ) {
        for v in list.iter_mut() {
            if let Some(t) = number(v).filter(|t| *t > chamber_max) {
                issues.push(warn(
                    "chamber_temperature_clamped",
                    format!(
                        "chamber_temperature {t} C is above the chamber limit of {chamber_max} C; using {chamber_max} C"
                    ),
                ));
                *v = Value::from(chamber_max);
            }
        }
    }
    // The per-filament lists of every plate type, which the G-code writer and the start G-code variables
    // read from the raw config.
    for key in PLATES
        .iter()
        .flat_map(|(_, k)| [(*k).to_owned(), format!("{k}_initial_layer")])
    {
        if let Some(Value::Array(list)) = cfg.raw.get_mut(&key) {
            for v in list.iter_mut().filter(|v| number(v).is_some_and(|t| t > bed_max)) {
                *v = Value::from(bed_max);
            }
        }
    }
    issues
}

/// Bed and plate temperature keys by Orca's plate type name.
pub(crate) const PLATES: [(&str, &str); 6] = [
    ("Cool Plate", "cool_plate_temp"),
    ("Engineering Plate", "eng_plate_temp"),
    ("High Temp Plate", "hot_plate_temp"),
    ("Textured PEI Plate", "textured_plate_temp"),
    ("Supertack Plate", "supertack_plate_temp"),
    ("Textured Cool Plate", "textured_cool_plate_temp"),
];

/// The plate type a config prints on, as its row of [`PLATES`]: `curr_bed_type`, else the printer's
/// `default_bed_type`, as the app picks it. A name matches in any letter case; `default_bed_type` may also be the number
/// older printer profiles write (1 Cool Plate, 2 Engineering Plate, 3 High Temp Plate, 4 Textured PEI Plate). None
/// when neither names a plate type here: the bed then follows the high temp plate's keys.
pub(crate) fn plate_type(raw: &serde_json::Map<String, Value>) -> Option<(&'static str, &'static str)> {
    let named = |key: &str| {
        let v = raw.get(key)?;
        let v = match v {
            Value::Array(a) => a.first()?,
            v => v,
        };
        let text = match v {
            Value::String(s) => s.trim().to_owned(),
            Value::Number(n) => n.to_string(),
            _ => return None,
        };
        if let Ok(n) = text.parse::<usize>() {
            return (key == "default_bed_type" && (1..=4).contains(&n))
                .then(|| PLATES.get(n - 1).copied())
                .flatten();
        }
        PLATES
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(&text))
            .copied()
    };
    named("curr_bed_type").or_else(|| named("default_bed_type"))
}

/// A plate's bed temperatures for the first layer (`first`) or the others, one per filament. A first layer entry that
/// is missing or 0 is the other layers' temperature of the same plate, and a plate with only its first layer key prints
/// every layer at it. When the config has neither key of the plate, the settings schema's defaults stand, as the app
/// shows them for keys a request leaves out. Empty when nothing names the temperatures.
pub(crate) fn plate_layer_temps(raw: &serde_json::Map<String, Value>, key: &str, first: bool) -> Vec<f64> {
    let list = |v: &Value| -> Vec<f64> {
        match v {
            Value::Array(a) => a.iter().filter_map(number).collect(),
            v => number(v).into_iter().collect(),
        }
    };
    let first_key = format!("{key}_initial_layer");
    match (raw.get(key).map(list), raw.get(&first_key).map(list)) {
        (None, None) => crate::config::schema_default(if first { &first_key } else { key })
            .map(list)
            .unwrap_or_default(),
        (Some(other), None) => other,
        (None, Some(own)) => own,
        (Some(other), Some(_)) if !first => other,
        (Some(other), Some(own)) => (0..own.len().max(other.len()))
            .filter_map(|i| {
                let rest = other.get(i).or_else(|| other.last()).copied();
                match own.get(i).or_else(|| own.last()).copied() {
                    Some(t) if t > 0.0 => Some(t),
                    _ => rest,
                }
            })
            .collect(),
    }
}

/// Sets the bed temperatures from the chosen plate type. Runs before the temperature limits, so
/// the plate's temperatures are held to the bed limit like any other.
fn plate_temps(cfg: &mut PrintConfig) -> Vec<Issue> {
    let mut issues = Vec::new();
    // Plate type: use that plate's temperatures, since the engine reads only hot_plate_temp.
    if let Some((plate, key)) = plate_type(&cfg.raw)
        && let Some(t) = plate_layer_temps(&cfg.raw, key, false).first().copied()
    {
        if t <= 0.0 {
            issues.push(Issue::new(
                "plate_unsupported",
                Severity::Warning,
                format!("the filament has no bed temperature for the {plate}; it may not stick or may damage the plate"),
            ));
        } else {
            cfg.hot_plate_temp = t;
            cfg.hot_plate_temp_initial_layer = plate_layer_temps(&cfg.raw, key, true)
                .first()
                .copied()
                .filter(|v| *v > 0.0)
                .unwrap_or(t);
        }
    }
    issues
}

/// Hardness of a nozzle type in HRC, 0 when unknown: the table Orca falls back to in
/// `Print::get_hrc_by_nozzle_type` (Print.cpp).
fn nozzle_type_hrc(t: &str) -> f64 {
    match t {
        "hardened_steel" => 55.0,
        "stainless_steel" => 20.0,
        "tungsten_carbide" => 85.0,
        "brass" => 2.0,
        _ => 0.0,
    }
}

/// Abrasive filament on a soft nozzle, checked after slicing against the filaments the print uses
/// (`filament_mm`, per slot; empty counts every filament). Orca only warns (GCodeProcessor.cpp,
/// `process_filaments`, the `NOZZLE_HRC_CHECKER` warning): the nozzle's hardness is `nozzle_hrc`, or
/// when that is 0 the hardness of its `nozzle_type`, and a nozzle still at 0 is not checked. With
/// several nozzles the softest one counts.
pub fn nozzle_hardness(cfg: &PrintConfig, filament_mm: &[f64]) -> Option<Issue> {
    let used = |i: usize| filament_mm.is_empty() || filament_mm.get(i).is_some_and(|mm| *mm > 0.0);
    let required = match cfg.raw.get("required_nozzle_HRC") {
        Some(Value::Array(a)) => a
            .iter()
            .enumerate()
            .filter(|(i, _)| used(*i))
            .filter_map(|(_, v)| number(v))
            .fold(0.0, f64::max),
        Some(v) if used(0) => number(v).unwrap_or(0.0),
        _ => 0.0,
    };
    if required <= 0.0 {
        return None;
    }
    let by_type = match cfg.raw.get("nozzle_type") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .map(nozzle_type_hrc)
            .reduce(f64::min),
        Some(Value::String(s)) => Some(nozzle_type_hrc(s)),
        _ => None,
    };
    let hrc = match raw_number(cfg, "nozzle_hrc") {
        Some(h) if h > 0.0 => Some(h),
        Some(_) => Some(by_type.unwrap_or(0.0)),
        None => by_type,
    };
    match hrc {
        Some(h) if h >= required || h <= 0.0 => None,
        Some(h) => Some(Issue::new(
            "nozzle_too_soft",
            Severity::Warning,
            format!(
                "the filament needs a nozzle of hardness HRC {required} or more and this printer has HRC {h}; fit a hardened nozzle or change filament"
            ),
        )),
        None => Some(Issue::new(
            "nozzle_hardness_unknown",
            Severity::Warning,
            format!(
                "the filament needs a nozzle of hardness HRC {required} or more and the printer's nozzle is not known; check it before printing"
            ),
        )),
    }
}

/// Material and hardware rules: a PTFE-lined hotend kept below the temperature where the liner
/// breaks down. The nozzle hardness waits for the slice, see [`nozzle_hardness`].
fn check_materials(cfg: &PrintConfig, limits: &Limits) -> Vec<Issue> {
    let mut issues = Vec::new();
    // PTFE-lined hotends.
    if limits.ptfe_lined == Some(true) {
        let hottest = cfg
            .nozzle_temperature
            .iter()
            .chain(&cfg.nozzle_temperature_initial_layer)
            .copied()
            .fold(0.0, f64::max);
        if hottest > PTFE_BLOCK_C {
            issues.push(Issue::new(
                "ptfe_over_limit",
                Severity::Error,
                format!("{hottest} C is above {PTFE_BLOCK_C} C, where a PTFE-lined hotend breaks down and gives off fumes that are harmful to people and pet birds; use an all-metal hotend"),
            ));
        } else if hottest > PTFE_WARN_C {
            issues.push(Issue::new(
                "ptfe_near_limit",
                Severity::Warning,
                format!("{hottest} C is close to the limit of a PTFE-lined hotend ({PTFE_BLOCK_C} C); ventilate and keep pet birds out of the room"),
            ));
        }
    }
    issues
}

/// A PTFE liner starts to degrade above about 240 C and fails quickly at 260 C.
const PTFE_WARN_C: f64 = 240.0;
const PTFE_BLOCK_C: f64 = 260.0;

/// Lowers the speed of every path of a layer to what the machine's axes and the
/// filament's volumetric limit allow, before the time estimate is made from it.
/// A bead at `width` by the layer height and `flow` times its usual cross-section, times the
/// flow multipliers its extrusion carries ([`crate::config::CapFlow`]), may not push more than
/// `filament_max_volumetric_speed` mm3/s through the nozzle.
pub(crate) fn cap_speeds(layer: &mut crate::output::LayerPaths, cfg: &PrintConfig) {
    let axis = axis_cap(cfg);
    let height = f64::from(layer.height);
    let flows = cfg.cap_flow(layer.index == 0);
    for p in &mut layer.paths {
        let mut cap = axis.unwrap_or(f64::INFINITY);
        if let Some(v) = flow_cap_mm_s(cfg, p.tool, f64::from(p.width_mm), height) {
            cap = cap.min(v / (f64::from(p.flow).max(0.05) * flows.ratio(p.tool, p.feature)));
        }
        if cap.is_finite() && f64::from(p.speed_mm_s) > cap {
            #[allow(clippy::cast_possible_truncation, reason = "speeds are small")]
            {
                p.speed_mm_s = cap as f32;
            }
        }
    }
}

/// The lower of the machine's X and Y speed limits, mm/s. `None` when the profile sets neither.
pub(crate) fn axis_cap(cfg: &PrintConfig) -> Option<f64> {
    [
        machine_limit(cfg, "machine_max_speed_x"),
        machine_limit(cfg, "machine_max_speed_y"),
    ]
    .into_iter()
    .flatten()
    .reduce(f64::min)
}

/// Highest print speed the filament's volumetric limit allows for a line of
/// `width` by `height` mm, in mm/s. `None` when the profile sets no limit.
pub fn flow_cap_mm_s(cfg: &PrintConfig, slot: u8, width: f64, height: f64) -> Option<f64> {
    let limit = match cfg.raw.get("filament_max_volumetric_speed")? {
        Value::Array(a) => a
            .get(usize::from(slot.saturating_sub(1)))
            .or_else(|| a.first())
            .and_then(number)?,
        v => number(v)?,
    };
    let area = crate::gcode::bead_area(width, height);
    (limit > 0.0 && area > 0.0).then(|| limit / area)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Point;
    use crate::output::{Feature, LayerPaths, PathInfo};
    use serde_json::json;

    /// A bed 324 mm wide with a strip at x 312 to 324 that nothing may print on.
    fn j1_bed() -> PrintConfig {
        PrintConfig::from_value(&json!({
            "printable_area": ["0x0", "324x0", "324x200", "0x200"],
            "bed_exclude_area": ["312x0", "324x0", "324x200", "312x200"]
        }))
        .unwrap()
    }

    #[test]
    fn the_start_gcode_sets_the_copy_mode_with_its_last_m605() {
        let bed = j1_bed();
        assert_eq!(
            copy_mode("G28\nM605 S2 X162 R0 ;IDEX Duplication\n", &bed),
            Some(CopyMode::Shift(162.0))
        );
        // without an X word the copy shifts half the travel
        assert_eq!(copy_mode("M605 S2\n", &bed), Some(CopyMode::Shift(162.0)));
        assert_eq!(copy_mode("m605 s3\n", &bed), Some(CopyMode::Mirror(162.0)));
        // a later mode clears it, and a comment is no command
        assert_eq!(copy_mode("M605 S2 X150\nM605 S1\n", &bed), None);
        assert_eq!(copy_mode("; M605 S2 X162\nG28\n", &bed), None);
        assert_eq!(copy_mode("M605 S4 ; backup\n", &bed), None);
        assert_eq!(copy_mode("G28\n", &bed), None);
    }

    #[test]
    fn klippers_dual_carriage_command_sets_the_copy_mode_too() {
        let bed = j1_bed();
        // copy: the shift is not in the command, so half the travel
        assert_eq!(
            copy_mode(
                "G28\nSET_DUAL_CARRIAGE CARRIAGE=1\nSET_DUAL_CARRIAGE MODE=COPY CARRIAGE=0\n",
                &bed
            ),
            Some(CopyMode::CarriageCopy(162.0))
        );
        assert_eq!(
            copy_mode("set_dual_carriage carriage=1 mode=mirror\n", &bed),
            Some(CopyMode::CarriageMirror(162.0))
        );
        // primary, or no mode at all, is one head; the last command counts, with M605 too
        assert_eq!(
            copy_mode(
                "SET_DUAL_CARRIAGE MODE=COPY\nSET_DUAL_CARRIAGE MODE=PRIMARY\n",
                &bed
            ),
            None
        );
        assert_eq!(
            copy_mode(
                "SET_DUAL_CARRIAGE MODE=COPY\nSET_DUAL_CARRIAGE CARRIAGE=0\n",
                &bed
            ),
            None
        );
        assert_eq!(copy_mode("SET_DUAL_CARRIAGE MODE=COPY\nM605 S1\n", &bed), None);
        assert_eq!(
            copy_mode("M605 S2 X150\nSET_DUAL_CARRIAGE MODE=MIRROR\n", &bed),
            Some(CopyMode::CarriageMirror(162.0))
        );
        // comments of either kind are no command, and a macro is not expanded
        assert_eq!(copy_mode("; SET_DUAL_CARRIAGE MODE=COPY\n", &bed), None);
        assert_eq!(copy_mode("SET_DUAL_CARRIAGE # MODE=COPY\n", &bed), None);
        assert_eq!(copy_mode("PRINT_START MODE=COPY\nDUPLICATION\n", &bed), None);
    }

    #[test]
    fn a_klipper_copy_off_the_bed_names_its_command_and_the_assumed_shift() {
        let bed = j1_bed();
        let off = output_with(&[(200.0, 90.0), (210.0, 90.0)], 0.2);
        let found = check_copy(&off, &bed, CopyMode::CarriageCopy(162.0));
        assert!(blocks(&found), "{found:?}");
        assert!(
            found[0].message.contains("SET_DUAL_CARRIAGE MODE=COPY")
                && found[0].message.contains("half the X travel is assumed")
                && found[0].message.contains("prints at X362.0, past the bed"),
            "{}",
            found[0].message
        );
        let found = check_copy(&off, &bed, CopyMode::CarriageMirror(162.0));
        assert!(
            found[0].message.contains("SET_DUAL_CARRIAGE MODE=MIRROR")
                && found[0].message.contains("where the two heads would cross"),
            "{}",
            found[0].message
        );
    }

    #[test]
    fn a_copy_off_the_bed_or_in_an_excluded_area_blocks_and_one_on_the_bed_does_not() {
        let bed = j1_bed();
        let shift = CopyMode::Shift(162.0);
        // copies at x 302 to 311.9, clear of the strip
        let on = output_with(&[(140.0, 90.0), (149.9, 90.0), (149.9, 100.0)], 0.2);
        assert!(check_copy(&on, &bed, shift).is_empty());
        // a copy at 362: past the bed
        let off = output_with(&[(200.0, 90.0), (210.0, 90.0)], 0.2);
        let found = check_copy(&off, &bed, shift);
        assert!(blocks(&found), "{found:?}");
        assert_eq!(found[0].code, "copy_off_bed");
        assert!(
            found[0].message.contains("M605 S2")
                && found[0].message.contains("prints at X362.0, past the bed"),
            "{}",
            found[0].message
        );
        // a copy at 317: on the bed, but in the strip
        let strip = output_with(&[(150.0, 90.0), (155.0, 90.0)], 0.2);
        let found = check_copy(&strip, &bed, shift);
        assert!(
            blocks(&found) && found[0].message.contains("in an excluded bed area"),
            "{found:?}"
        );
        // mirror about 162: moves left of the middle copy to its right; past the middle the heads would cross, and
        // near the left edge the copy lands in the strip
        let mirror = CopyMode::Mirror(162.0);
        assert!(check_copy(&on, &bed, mirror).is_empty());
        assert!(
            check_copy(&off, &bed, mirror)[0]
                .message
                .contains("where the two heads would cross")
        );
        let edge = output_with(&[(4.0, 90.0), (8.0, 90.0)], 0.2);
        assert!(
            check_copy(&edge, &bed, mirror)[0]
                .message
                .contains("in an excluded bed area")
        );
    }

    #[test]
    fn the_copy_refusal_says_which_way_to_move_from_where_the_copy_lands() {
        let bed = j1_bed();
        let say = |out: &SliceOutput, mode: CopyMode| check_copy(out, &bed, mode)[0].message.clone();
        // mirror about 162, part at the left edge: the copy lands at 322.6 in the strip, so move toward the middle
        let edge = output_with(&[(1.4, 90.0), (5.0, 90.0)], 0.2);
        assert_eq!(
            say(&edge, CopyMode::Mirror(162.0)),
            "the start G-code mirrors every move about X162 (M605 S3, mirror mode): the copy of the move to X1.4 Y90.0 from layer 1 (the parts) prints at X322.6, in an excluded bed area, 2 points in layer 1; move the parts toward the middle of the bed or print without the copy"
        );
        // mirror about 162, part reaching past the middle: the heads would cross, so keep it left of the middle
        let cross = output_with(&[(168.4, 90.0), (172.0, 90.0)], 0.2);
        assert_eq!(
            say(&cross, CopyMode::Mirror(162.0)),
            "the start G-code mirrors every move about X162 (M605 S3, mirror mode): the copy of the move to X168.4 Y90.0 from layer 1 (the parts) prints at X155.6, where the two heads would cross, 2 points in layer 1; keep the parts left of X162 or print without the copy"
        );
        // Klipper mirror about 150, part at 145 reaching 154.4
        let klipper = output_with(&[(154.4, 100.0), (146.0, 100.0)], 0.2);
        assert_eq!(
            say(&klipper, CopyMode::CarriageMirror(150.0)),
            "the start G-code mirrors every move about X150 (SET_DUAL_CARRIAGE MODE=MIRROR, mirror mode): the copy of the move to X154.4 Y100.0 from layer 1 (the parts) prints at X145.6, where the two heads would cross, 1 point in layer 1; keep the parts left of X150 or print without the copy"
        );
        // copy and duplicate modes keep sending the part left
        let off = output_with(&[(200.0, 90.0), (210.0, 90.0)], 0.2);
        for mode in [CopyMode::Shift(162.0), CopyMode::CarriageCopy(162.0)] {
            assert!(
                say(&off, mode)
                    .ends_with("; move the parts toward the left of the bed or print without the copy"),
                "{}",
                say(&off, mode)
            );
        }
        let strip = output_with(&[(150.0, 90.0), (155.0, 90.0)], 0.2);
        assert!(
            say(&strip, CopyMode::Shift(162.0))
                .ends_with("; move the parts toward the left of the bed or print without the copy")
        );
    }

    fn output_with(points: &[(f64, f64)], z: f32) -> SliceOutput {
        let pts: Vec<Point> = points.iter().map(|&(x, y)| Point::from_mm(x, y)).collect();
        let n = u32::try_from(pts.len()).unwrap_or(0);
        SliceOutput {
            layer_count: 1,
            layers: vec![LayerPaths {
                index: 0,
                z,
                height: 0.2,
                points: pts,
                paths: vec![PathInfo {
                    tower_wipe: false,
                    tower_hop: false,
                    slow_span: false,
                    start: 0,
                    end: n,
                    tool: 1,
                    feature: Feature::OuterWall,
                    speed_mm_s: 50.0,
                    width_mm: 0.42,
                    flow: 1.0,
                    dz: 0.0,
                    overhang_fan: false,
                    owner: crate::preview::OBJECT_NONE,
                }],
                ..LayerPaths::default()
            }],
            ..SliceOutput::default()
        }
    }

    /// `output_with`, its one path printing `feature`.
    fn output_as(points: &[(f64, f64)], feature: Feature) -> SliceOutput {
        let mut out = output_with(points, 0.2);
        out.layers[0].paths[0].feature = feature;
        out
    }

    #[test]
    fn a_bambu_lab_skirt_may_run_past_the_bed_edge_and_nothing_else_may() {
        let bed = json!(["0x0", "256x0", "256x256", "0x256"]);
        let bambu = cfg(json!({ "printable_area": bed, "printer_model": "Bambu Lab P1S" }));
        let other = cfg(json!({ "printable_area": bed, "printer_model": "Voron 2.4 250" }));
        let codes = |out: &SliceOutput, c: &PrintConfig| -> Vec<&str> {
            check_toolpaths(out, c).iter().map(|i| i.code).collect()
        };
        // A skirt line along each edge, 1.8 mm past it, then 2.1 mm past it.
        for past in [1.8, 2.1] {
            for side in [
                [(10.0, 256.0 + past), (246.0, 256.0 + past)],
                [(10.0, -past), (246.0, -past)],
                [(-past, 10.0), (-past, 246.0)],
                [(256.0 + past, 10.0), (256.0 + past, 246.0)],
            ] {
                let skirt = output_as(&side, Feature::Skirt);
                let want: &[&str] = if past < 1.9 { &[] } else { &["outside_bed"] };
                assert_eq!(codes(&skirt, &bambu), want, "{side:?}");
                // Other printers keep the bed's own edge for the skirt too.
                assert_eq!(codes(&skirt, &other), ["outside_bed"], "{side:?}");
            }
        }
        // Every other feature keeps the 0.05 mm tolerance on a Bambu Lab printer as well.
        for feature in [
            Feature::OuterWall,
            Feature::Brim,
            Feature::PrimeTower,
            Feature::Support,
        ] {
            let out = output_as(&[(10.0, 256.2), (246.0, 256.2)], feature);
            assert_eq!(codes(&out, &bambu), ["outside_bed"], "{feature:?}");
        }
    }

    #[allow(clippy::needless_pass_by_value, reason = "called with json! temporaries")]
    fn cfg(v: Value) -> PrintConfig {
        PrintConfig::from_value(&v).unwrap_or_default()
    }

    #[test]
    fn a_round_bed_rejects_the_corner_of_its_bounding_box() {
        let circle: Vec<Value> = (0..64)
            .map(|i| {
                let a = f64::from(i) * std::f64::consts::TAU / 64.0;
                json!(format!(
                    "{}x{}",
                    100.0 + 100.0 * a.m_cos(),
                    100.0 + 100.0 * a.m_sin()
                ))
            })
            .collect();
        let c = cfg(json!({ "printable_area": circle }));
        assert!(check_toolpaths(&output_with(&[(100.0, 100.0), (150.0, 120.0)], 0.2), &c).is_empty());
        let issues = check_toolpaths(&output_with(&[(100.0, 100.0), (190.0, 190.0)], 0.2), &c);
        assert_eq!(issues.iter().map(|i| i.code).collect::<Vec<_>>(), ["outside_bed"]);
        assert!(
            issues[0]
                .message
                .ends_with("(X190.0 Y190.0, outer wall), 1 point in layer 1; move the objects onto the bed or arrange the plate"),
            "{}",
            issues[0].message
        );
        assert!(blocks(&issues));
    }

    #[test]
    fn a_move_through_an_excluded_area_blocks_though_its_ends_lie_clear() {
        // A 2 mm excluded square at the bed's center, and an infill move across it from
        // (118.991, 118.991) to (137.009, 137.009).
        let c = cfg(json!({
            "printable_area": ["0x0", "256x0", "256x256", "0x256"],
            "bed_exclude_area": ["127x127", "129x127", "129x129", "127x129"]
        }));
        let issues = check_toolpaths(&output_with(&[(118.991, 118.991), (137.009, 137.009)], 0.2), &c);
        assert_eq!(
            issues.iter().map(|i| i.code).collect::<Vec<_>>(),
            ["in_exclusion_zone"]
        );
        assert!(
            issues[0].message.contains("X128.0 Y128.0"),
            "{}",
            issues[0].message
        );
        // Along the edge, 0.03 mm inside it, is within the 0.05 mm contact tolerance; 0.1 mm inside is not.
        assert!(check_toolpaths(&output_with(&[(120.0, 127.03), (135.0, 127.03)], 0.2), &c).is_empty());
        assert_eq!(
            check_toolpaths(&output_with(&[(120.0, 127.1), (135.0, 127.1)], 0.2), &c)[0].code,
            "in_exclusion_zone"
        );
        // Past the zone, clear of it.
        assert!(check_toolpaths(&output_with(&[(120.0, 126.9), (135.0, 126.9)], 0.2), &c).is_empty());
    }

    #[test]
    fn a_move_across_the_notch_of_an_l_shaped_bed_is_outside() {
        // Both ends on the bed, the move between them over the notch.
        let c = cfg(json!({ "printable_area": ["0x0", "200x0", "200x100", "100x100", "100x200", "0x200"] }));
        assert!(
            check_toolpaths(
                &output_with(&[(50.0, 150.0), (50.0, 50.0), (150.0, 50.0)], 0.2),
                &c
            )
            .is_empty()
        );
        assert_eq!(
            check_toolpaths(&output_with(&[(90.0, 190.0), (190.0, 90.0)], 0.2), &c)[0].code,
            "outside_bed"
        );
    }

    #[test]
    fn a_rectangular_bed_and_the_height_limit() {
        let c =
            cfg(json!({ "printable_area": ["0x0", "180x0", "180x180", "0x180"], "printable_height": 100 }));
        assert!(check_toolpaths(&output_with(&[(10.0, 10.0), (179.9, 100.0)], 50.0), &c).is_empty());
        assert_eq!(
            check_toolpaths(&output_with(&[(10.0, 10.0), (181.0, 100.0)], 50.0), &c)[0].code,
            "outside_bed"
        );
        assert_eq!(
            check_toolpaths(&output_with(&[(10.0, 10.0)], 100.5), &c)[0].code,
            "over_height"
        );
        let hop = cfg(
            json!({ "printable_area": ["0x0", "180x0", "180x180", "0x180"], "printable_height": 100, "z_hop": 0.8 }),
        );
        assert_eq!(
            check_toolpaths(&output_with(&[(10.0, 10.0)], 99.5), &hop)[0].code,
            "over_height"
        );
    }

    #[test]
    fn a_path_past_its_extruders_reach_blocks() {
        // H2D: the left nozzle reaches x 0 to 325, the right one 25 to 350, on a 350 mm bed.
        let c = cfg(json!({
            "printable_area": ["0x0", "350x0", "350x320", "0x320"],
            "nozzle_diameter": [0.4, 0.4],
            "extruder_printable_area": [
                ["0x0", "325x0", "325x320", "0x320"],
                ["25x0", "350x0", "350x320", "25x320"]
            ]
        }));
        let mapped = |e: u8, pts: &[(f64, f64)]| {
            let mut out = output_with(pts, 0.2);
            out.filament_map = Some(crate::nozzles::Map {
                extruder: vec![e],
                nozzle: vec![0],
                auto: false,
            });
            out
        };
        assert!(check_toolpaths(&mapped(1, &[(100.0, 100.0), (30.0, 100.0)]), &c).is_empty());
        let issues = check_toolpaths(&mapped(1, &[(100.0, 100.0), (10.0, 100.0)]), &c);
        assert_eq!(
            issues.iter().map(|i| i.code).collect::<Vec<_>>(),
            ["outside_extruder_reach"]
        );
        assert!(
            issues[0].message.contains("filament 1") && issues[0].message.contains("extruder 2"),
            "{}",
            issues[0].message
        );
        assert!(blocks(&issues));
        assert_eq!(
            check_toolpaths(&mapped(0, &[(100.0, 100.0), (340.0, 100.0)]), &c)[0].code,
            "outside_extruder_reach"
        );
        // No map, no per-extruder check: the bed alone bounds the path.
        assert!(check_toolpaths(&output_with(&[(10.0, 100.0), (340.0, 100.0)], 0.2), &c).is_empty());
    }

    #[test]
    fn exclusion_zones_block_paths_inside_them() {
        let c = cfg(json!({
            "printable_area": ["0x0", "256x0", "256x256", "0x256"],
            "bed_exclude_area": ["0x0", "18x0", "18x28", "0x28"]
        }));
        assert_eq!(exclude_zones(&c).len(), 1);
        assert!(check_toolpaths(&output_with(&[(30.0, 30.0), (18.0, 10.0)], 0.2), &c).is_empty());
        assert_eq!(
            check_toolpaths(&output_with(&[(30.0, 30.0), (9.0, 14.0)], 0.2), &c)[0].code,
            "in_exclusion_zone"
        );
        let two = cfg(
            json!({ "bed_exclude_area": [["0x0", "10x0", "10x10", "0x10"], ["100x100", "110x100", "110x110", "100x110"]] }),
        );
        assert_eq!(exclude_zones(&two).len(), 2);
        // A flat list longer than four points is a box per four points, as Orca reads it; a short tail and a
        // group without area are dropped.
        let qidi = cfg(json!({
            "printable_area": ["0x0", "305x0", "305x305", "0x305"],
            "bed_exclude_area": ["0x305", "0x302", "35x302", "35x305", "305x305", "305x305", "305x305", "305x20",
                "293x20", "293x0", "305x0", "305x20", "305x305"]
        }));
        assert_eq!(exclude_zones(&qidi).len(), 2);
        assert!(check_toolpaths(&output_with(&[(150.0, 150.0), (160.0, 150.0)], 0.2), &qidi).is_empty());
        assert_eq!(
            check_toolpaths(&output_with(&[(150.0, 150.0), (300.0, 10.0)], 0.2), &qidi)[0].code,
            "in_exclusion_zone"
        );
    }

    #[test]
    fn layer_height_line_width_and_temperatures_are_clamped() {
        // Built directly: PrintConfig::from_value already rejects some of these.
        let mut c = PrintConfig {
            layer_height: 1.2,
            line_width: 3.0,
            nozzle_temperature: vec![480.0],
            hot_plate_temp: 200.0,
            ..PrintConfig::default()
        };
        let limits = Limits {
            nozzle_max_c: Some(300.0),
            bed_max_c: Some(110.0),
            chamber_max_c: None,
            ptfe_lined: None,
        };
        let issues = clamp_config(&mut c, &limits);
        assert!((c.layer_height - 0.4).abs() < 1e-9);
        assert!((c.line_width - 1.0).abs() < 1e-9);
        assert_eq!(c.nozzle_temperature, vec![300.0]);
        assert!((c.hot_plate_temp - 110.0).abs() < 1e-9);
        assert!(!blocks(&issues));
        assert_eq!(issues.len(), 4);
    }

    #[test]
    fn a_chamber_target_over_the_printer_limit_is_lowered_to_it() {
        // Each filament's chamber target, as the start G-code reads them (overall_chamber_temperature).
        let mut c = cfg(json!({ "chamber_temperature": [70, 40] }));
        let limits = Limits {
            chamber_max_c: Some(65.0),
            ..Limits::default()
        };
        let issues = clamp_config(&mut c, &limits);
        assert_eq!(c.raw["chamber_temperature"], json!([65.0, 40]));
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].code, "chamber_temperature_clamped");
        assert!(!blocks(&issues));
        // Without the printer's limit the target stays as given.
        let mut c = cfg(json!({ "chamber_temperature": [70, 40] }));
        assert!(clamp_config(&mut c, &Limits::default()).is_empty());
        assert_eq!(c.raw["chamber_temperature"], json!([70, 40]));
    }

    #[test]
    fn the_printer_layer_limits_never_move_a_set_layer_height() {
        // min_layer_height and max_layer_height bound generated variable layers, not a height the user set.
        for lh in [0.32, 0.06] {
            let mut c = cfg(json!({
                "layer_height": lh,
                "max_layer_height": ["0.24"],
                "min_layer_height": ["0.1"],
                "nozzle_diameter": [0.4],
            }));
            let issues = clamp_config(&mut c, &Limits::default());
            assert!(
                (c.layer_height - lh).abs() < 1e-9,
                "{lh} became {}",
                c.layer_height
            );
            assert!(issues.is_empty(), "{lh}: {issues:?}");
        }
        // The nozzle stays a hard limit.
        let mut c = PrintConfig {
            layer_height: 1.2,
            ..PrintConfig::default()
        };
        c.raw.insert("max_layer_height".to_owned(), json!(["0.24"]));
        let issues = clamp_config(&mut c, &Limits::default());
        assert!((c.layer_height - 0.4).abs() < 1e-9);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "layer_height_clamped");
        assert_eq!(issues[0].severity, Severity::Warning);
    }

    #[test]
    fn machine_speed_limits_clamp_speeds() {
        let mut c = cfg(
            json!({ "outer_wall_speed": 400, "travel_speed": 700, "machine_max_speed_x": ["500", "200"], "machine_max_speed_y": ["500", "200"] }),
        );
        let issues = clamp_config(&mut c, &Limits::default());
        assert!((c.outer_wall_speed - 400.0).abs() < 1e-9);
        // travel is written as orca writes it, and the firmware caps it per axis
        assert!((c.travel_speed - 700.0).abs() < 1e-9);
        assert!(issues.is_empty());
    }

    #[test]
    fn files_may_not_set_post_process_or_credentials() {
        for k in [
            "post_process",
            "printhost_password",
            "printhost_apikey",
            "printhost_user",
            "print_host_token",
            "bambu_access_code",
        ] {
            assert!(is_never_imported(k), "{k}");
        }
        for k in ["print_host", "layer_height", "machine_start_gcode", "host_type"] {
            assert!(!is_never_imported(k), "{k}");
        }
        let c = cfg(json!({ "layer_height": 0.2, "post_process": ["/bin/sh"], "printhost_apikey": "abc" }));
        assert!(!c.raw.contains_key("post_process") && !c.raw.contains_key("printhost_apikey"));
        assert!(c.raw.contains_key("layer_height"));
    }

    #[test]
    fn vet_custom_blocks_dangerous_text() {
        let c = PrintConfig::default();
        assert!(vet_custom(crate::gcode_lint::Section::Start, "M104 S200", &c).is_ok());
        assert!(vet_custom(crate::gcode_lint::Section::Start, "M500", &c).is_err());
    }

    #[test]
    fn the_nozzle_hardness_check_follows_the_nozzle_type_and_the_filaments_used() {
        let code = |v: Value, used: &[f64]| nozzle_hardness(&cfg(v), used).map(|i| i.code);
        // Hardness 0 with no nozzle type is not checked, as in Orca; a known softer nozzle warns.
        assert_eq!(
            code(json!({ "required_nozzle_HRC": ["40"], "nozzle_hrc": 0 }), &[]),
            None
        );
        assert_eq!(
            code(json!({ "required_nozzle_HRC": ["40"], "nozzle_hrc": 20 }), &[]),
            Some("nozzle_too_soft")
        );
        assert_eq!(
            code(json!({ "required_nozzle_HRC": ["40"] }), &[]),
            Some("nozzle_hardness_unknown")
        );
        assert_eq!(
            code(json!({ "required_nozzle_HRC": ["40"], "nozzle_hrc": 55 }), &[]),
            None
        );
        // The stock Bambu Lab profiles leave nozzle_hrc at 0: the hardness comes from the nozzle type.
        let p1s = |req: Value| json!({ "required_nozzle_HRC": req, "nozzle_hrc": 0, "nozzle_type": ["stainless_steel"] });
        assert_eq!(code(p1s(json!(["40"])), &[]), Some("nozzle_too_soft"));
        assert_eq!(code(p1s(json!(["3"])), &[]), None);
        let hardened = json!({ "required_nozzle_HRC": ["40"], "nozzle_type": "hardened_steel" });
        assert_eq!(code(hardened, &[]), None);
        // Only filaments the print uses count: a carbon fiber spool loaded in slot 2 and not printed is fine.
        assert_eq!(code(p1s(json!(["3", "40"])), &[1200.0, 0.0]), None);
        assert_eq!(
            code(p1s(json!(["3", "40"])), &[1200.0, 35.0]),
            Some("nozzle_too_soft")
        );
    }

    #[test]
    fn plate_type_sets_the_bed_temperature_and_material_rules_apply() {
        let mut c = cfg(
            json!({ "curr_bed_type": "Cool Plate", "cool_plate_temp": ["35"], "hot_plate_temp": ["60"], "cool_plate_temp_initial_layer": ["40"] }),
        );
        let issues = clamp_config(&mut c, &Limits::default());
        assert!(issues.is_empty(), "{issues:?}");
        assert!(
            (c.hot_plate_temp - 35.0).abs() < 1e-9 && (c.hot_plate_temp_initial_layer - 40.0).abs() < 1e-9
        );
        // every plate type a project can name reads its own temperatures
        for (plate, key) in PLATES {
            let mut c = cfg(json!({
                "curr_bed_type": plate,
                "hot_plate_temp": ["60"],
                (key): ["42"],
                (format!("{key}_initial_layer")): ["47"],
            }));
            assert!(clamp_config(&mut c, &Limits::default()).is_empty(), "{plate}");
            assert!(
                (c.hot_plate_temp - 42.0).abs() < 1e-9
                    && (c.hot_plate_temp_initial_layer - 47.0).abs() < 1e-9,
                "{plate}"
            );
        }
        let mut c = cfg(json!({ "curr_bed_type": "Cool Plate", "cool_plate_temp": ["0"] }));
        assert_eq!(
            clamp_config(&mut c, &Limits::default())[0].code,
            "plate_unsupported"
        );
        let mut c = PrintConfig {
            nozzle_temperature: vec![270.0],
            ..PrintConfig::default()
        };
        let ptfe = Limits {
            ptfe_lined: Some(true),
            ..Limits::default()
        };
        assert_eq!(clamp_config(&mut c, &ptfe)[0].code, "ptfe_over_limit");
        c.nozzle_temperature = vec![250.0];
        let i = clamp_config(&mut c, &ptfe);
        assert!(!blocks(&i) && i[0].code == "ptfe_near_limit");
    }

    #[test]
    fn the_volumetric_limit_caps_speed() {
        let c = cfg(json!({ "filament_max_volumetric_speed": ["12"] }));
        let cap = flow_cap_mm_s(&c, 1, 0.42, 0.2).unwrap_or(0.0);
        assert!((cap - 12.0 / crate::gcode::bead_area(0.42, 0.2)).abs() < 1e-9);
        assert!(flow_cap_mm_s(&PrintConfig::default(), 1, 0.42, 0.2).is_none());
    }

    /// The speed `cap_speeds` leaves a 0.42 by 0.2 path of `feature` at, 300 mm/s asked, under `extra` settings
    /// on top of a 3 mm3/s limit at filament flow ratio 0.9.
    fn capped_speed(extra: &Value, feature: Feature, index: u32) -> f64 {
        let mut v = json!({ "filament_max_volumetric_speed": ["3"], "filament_flow_ratio": ["0.9"] });
        if let (Some(m), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            m.extend(e.clone());
        }
        let mut layer = LayerPaths {
            index,
            height: 0.2,
            points: vec![Point::new(0, 0), Point::new(10_000, 0)],
            paths: vec![PathInfo {
                tower_wipe: false,
                tower_hop: false,
                slow_span: false,
                start: 0,
                end: 2,
                tool: 1,
                feature,
                speed_mm_s: 300.0,
                width_mm: 0.42,
                flow: 1.0,
                dz: 0.0,
                overhang_fan: false,
                owner: crate::preview::OBJECT_NONE,
            }],
            ..LayerPaths::default()
        };
        cap_speeds(&mut layer, &cfg(v));
        f64::from(layer.paths[0].speed_mm_s)
    }

    #[test]
    fn the_volumetric_limit_holds_the_rate_the_path_extrudes() {
        let near = |a: f64, b: f64| (a - b).abs() < 0.01;
        // A printer other than Bambu Lab: the filament's flow ratio is in the extrusion, so in the limit too.
        let other = capped_speed(&json!({}), Feature::OuterWall, 3);
        assert!(near(other, 44.20), "{other}");
        // A Bambu Lab printer: the limit is the bead's alone, apart from the print flow ratio.
        let p1s = json!({ "printer_model": "Bambu Lab P1S" });
        let bambu = capped_speed(&p1s, Feature::OuterWall, 3);
        assert!(near(bambu, 39.78), "{bambu}");
        let pf = json!({ "printer_model": "Bambu Lab P1S", "print_flow_ratio": "0.95" });
        let bambu_pf = capped_speed(&pf, Feature::OuterWall, 3);
        assert!(near(bambu_pf, 41.87), "{bambu_pf}");
        // Role ratios count where they are on, the first layer's included.
        let roles = json!({ "set_other_flow_ratios": "1", "outer_wall_flow_ratio": "0.9", "first_layer_flow_ratio": "0.9" });
        let outer = capped_speed(&roles, Feature::OuterWall, 3);
        assert!(
            near(outer, 3.0 / (crate::gcode::bead_area(0.42, 0.2) * 0.81)),
            "{outer}"
        );
        let first = capped_speed(&roles, Feature::OuterWall, 0);
        assert!(
            near(first, 3.0 / (crate::gcode::bead_area(0.42, 0.2) * 0.729)),
            "{first}"
        );
        // The prime tower keeps the bead's limit.
        let tower = capped_speed(&json!({}), Feature::PrimeTower, 3);
        assert!(near(tower, 39.78), "{tower}");
    }
}
