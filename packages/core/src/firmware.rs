// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! What firmware and hosts read out of the G-code besides the moves: object
//! labels (so a print can skip a failed object), progress and the statistics
//! footer.

use crate::config::{GcodeFlavor, PrintConfig};
use crate::fm::Fm as _;
use crate::output::{Feature, ObjectFootprint, SliceWarning, WarningCode};
use crate::plate::Plate;
use std::fmt::Write as _;

// ------------------------------------------------------------ object labels

/// Convex hull of points, counterclockwise, no repeated last point.
pub(crate) fn convex_hull(pts: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    let mut pts = sort_points(pts);
    pts.dedup();
    if pts.len() < 3 {
        return pts;
    }
    let cross =
        |o: [f64; 2], a: [f64; 2], b: [f64; 2]| (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]);
    let mut hull: Vec<[f64; 2]> = Vec::with_capacity(pts.len() * 2);
    for pass in 0..2 {
        let start = hull.len();
        let iter: Box<dyn Iterator<Item = &[f64; 2]>> = if pass == 0 {
            Box::new(pts.iter())
        } else {
            Box::new(pts.iter().rev())
        };
        for &p in iter {
            while hull.len() >= start + 2 {
                let (Some(&b), Some(&a)) = (hull.last(), hull.get(hull.len() - 2)) else {
                    break;
                };
                if cross(a, b, p) <= 0.0 {
                    hull.pop();
                } else {
                    break;
                }
            }
            hull.push(p);
        }
        hull.pop();
    }
    // Sized for twice the points: keep only the corners, as a footprint is held for the whole session.
    hull.shrink_to_fit();
    hull
}

/// Sorts points by x, then y, keeping equal points (0 and -0 alike) in the order they came: the shared stable sort's
/// order under `partial_cmp`.
fn sort_points(mut pts: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    #[cfg(feature = "parallel")]
    if pts.len() > PARALLEL_SORT && pts.iter().flatten().all(|v| !v.is_nan()) {
        // An object of millions of vertices spent most of a second in the shared sort on one thread. Keys in the
        // same order, made unique by the point's place, sort in parallel to the same result.
        let key = |v: f64| {
            let b = (v + 0.0).to_bits();
            if b >> 63 == 1 { !b } else { b | 1 << 63 }
        };
        let mut keyed: Vec<(u64, u64, usize)> = pts
            .iter()
            .enumerate()
            .map(|(i, p)| (key(p[0]), key(p[1]), i))
            .collect();
        crate::par::sort(&mut keyed);
        let sorted: Vec<[f64; 2]> = keyed
            .iter()
            .filter_map(|&(_, _, i)| pts.get(i).copied())
            .collect();
        return sorted;
    }
    crate::sorting::sort_by(&mut pts, |a, b| {
        a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)
    });
    pts
}

/// Points past which [`sort_points`] sorts in parallel.
#[cfg(feature = "parallel")]
const PARALLEL_SORT: usize = 50_000;

/// A footprint per plate object: the hull of every part's transformed vertices. The objects' hulls are worked
/// out side by side: on a part of millions of vertices each takes a good part of a second on one thread.
pub fn footprints(plate: &Plate) -> Vec<ObjectFootprint> {
    crate::par::map(&plate.objects, |obj| {
        let pts: Vec<[f64; 2]> = obj
            .mesh
            .parts
            .iter()
            .filter(|p| !p.triangles.is_empty())
            .flat_map(|p| p.positions.iter())
            .map(|&v| {
                let w = obj.apply(v);
                [w[0], w[1]]
            })
            .collect();
        let hull = convex_hull(pts);
        let bb = hull
            .iter()
            .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
                [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]
            });
        let center = if hull.is_empty() {
            [0.0, 0.0]
        } else {
            [f64::midpoint(bb[0], bb[2]), f64::midpoint(bb[1], bb[3])]
        };
        let name = if obj.name.is_empty() {
            obj.mesh.name.clone()
        } else {
            obj.name.clone()
        };
        ObjectFootprint {
            id: obj.id.clone(),
            name,
            hull,
            center,
        }
    })
}

/// `printf("%g")`: six significant digits, no trailing zeros, exponent form for very large or small values.
pub fn fmt_g(v: f64) -> String {
    if v == 0.0 || !v.is_finite() {
        return "0".to_owned();
    }
    #[allow(clippy::cast_possible_truncation, reason = "a decimal exponent")]
    let exp = v.abs().m_log10().floor() as i32;
    if !(-4..6).contains(&exp) {
        let s = format!("{v:.5e}");
        let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
        let m = if m.contains('.') {
            m.trim_end_matches('0').trim_end_matches('.')
        } else {
            m
        };
        let e: i32 = e.parse().unwrap_or(0);
        return format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs());
    }
    #[allow(clippy::cast_sign_loss, reason = "5 - exp is at least 0 here")]
    let decimals = (5 - exp).max(0) as usize;
    let s = format!("{v:.decimals$}");
    // Rounding can carry into a new digit (9.999999 to 10.0000): fine, the text is still six digits.
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        s
    }
}

#[cfg(test)]
fn area(hull: &[[f64; 2]]) -> f64 {
    let n = hull.len();
    (0..n)
        .map(|i| match (hull.get(i), hull.get((i + 1) % n)) {
            (Some(a), Some(b)) => a[0] * b[1] - b[0] * a[1],
            _ => 0.0,
        })
        .sum::<f64>()
        .abs()
        / 2.0
}

/// Which firmware syntax marks an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Firmware {
    Klipper,
    Marlin,
    /// `RepRapFirmware`: `M486` with the name on the start line.
    RepRap,
    /// Bambu firmware: `M624` with a 64 bit mask of objects as base64 of eight little endian bytes,
    /// `M625` to end.
    Bambu,
}

/// Most objects Bambu firmware can skip: the label mask is 64 bits (Orca's `g_max_label_object`).
const BAMBU_MAX_LABELS: usize = 64;

/// The warning for a Bambu Lab plate with more objects than the label mask holds: [`Labels::new`] writes no
/// firmware labels for it, so the printer cannot skip any of them.
pub(crate) fn label_limit_warning(
    objects: &[ObjectFootprint],
    cfg: &PrintConfig,
    flavor: GcodeFlavor,
) -> Option<SliceWarning> {
    (bambu_printer(cfg, flavor) && objects.len() > BAMBU_MAX_LABELS).then(|| SliceWarning {
        code: WarningCode::UnsupportedSetting,
        message: "This plate has more than 64 objects, so the printer can't skip any of them".to_owned(),
        layer: None,
    })
}

/// A Bambu Lab printer: the `bambu` flavor, or a `printer_model` that starts with "Bambu Lab" (the rule
/// Orca's command line uses for `Print::is_BBL_printer`, since Bambu presets say `marlin`).
pub fn bambu_printer(cfg: &PrintConfig, flavor: GcodeFlavor) -> bool {
    flavor == GcodeFlavor::Bambu
        || cfg
            .raw
            .get("printer_model")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|m| m.starts_with("Bambu Lab"))
}

/// An Elegoo Neptune 4, 4 Pro, 4 Plus or 4 Max: its `printer_model`, as the Elegoo profiles name it.
pub fn elegoo_neptune_4(cfg: &PrintConfig) -> bool {
    cfg.raw
        .get("printer_model")
        .and_then(serde_json::Value::as_str)
        .and_then(|m| m.strip_prefix("Elegoo Neptune 4"))
        .is_some_and(|rest| matches!(rest, "" | " Pro" | " Plus" | " Max"))
}

/// Object labels for one output: `OctoPrint` style comments (`gcode_label_objects`)
/// and firmware commands (`exclude_object`): `EXCLUDE_OBJECT_*` on Klipper and
/// `M486` on Marlin flavors. Bambu Lab printers always get theirs (`M624`), as Orca writes them.
pub struct Labels<'a> {
    objects: &'a [ObjectFootprint],
    comments: bool,
    firmware: Option<Firmware>,
}

/// A boolean profile key: `true`, `1`, `"1"`, or a list starting with one of those.
pub fn truthy(cfg: &PrintConfig, key: &str) -> bool {
    match cfg.raw.get(key) {
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::String(s)) => s == "1" || s.eq_ignore_ascii_case("true"),
        Some(serde_json::Value::Number(n)) => n.as_f64().is_some_and(|v| v != 0.0),
        Some(serde_json::Value::Array(a)) => a.first().is_some_and(|v| match v {
            serde_json::Value::String(s) => s == "1" || s.eq_ignore_ascii_case("true"),
            serde_json::Value::Bool(b) => *b,
            serde_json::Value::Number(n) => n.as_f64().is_some_and(|v| v != 0.0),
            _ => false,
        }),
        _ => false,
    }
}

// raw profiles can bypass the settings importer.
pub(crate) fn reduce_infill_retraction(cfg: &PrintConfig) -> bool {
    use serde_json::Value;
    let mode = cfg
        .raw
        .get("reduce_infill_retraction_mode")
        .and_then(|v| match v {
            Value::Array(a) if a.len() == 1 => a.first().and_then(Value::as_str),
            other => other.as_str(),
        });
    match mode.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("enabled") => true,
        Some("disabled") => false,
        Some("auto") => {
            let low = |v: &Value| {
                v.as_str()
                    .is_some_and(|s| matches!(s.trim().to_ascii_lowercase().as_str(), "none" | "low" | "nil"))
            };
            match cfg.raw.get("filament_metal_stickiness") {
                None => true,
                Some(Value::Array(a)) => a.iter().all(low),
                Some(v) => low(v),
            }
        }
        _ => truthy(cfg, "reduce_infill_retraction"),
    }
}

impl<'a> Labels<'a> {
    /// None when the profile asks for no labels or the plate has no objects.
    pub fn new(objects: &'a [ObjectFootprint], cfg: &PrintConfig, flavor: GcodeFlavor) -> Option<Self> {
        if objects.is_empty() {
            return None;
        }
        let comments = truthy(cfg, "gcode_label_objects");
        // Orca turns labels on for every Bambu Lab printer (`GCode::_do_export`), whatever `exclude_object`
        // says; a plate with more objects than the label mask holds gets none, where Orca's mask overflows.
        let firmware = if bambu_printer(cfg, flavor) {
            (objects.len() <= BAMBU_MAX_LABELS).then_some(Firmware::Bambu)
        } else {
            truthy(cfg, "exclude_object")
                .then_some(match flavor {
                    GcodeFlavor::Klipper => Some(Firmware::Klipper),
                    GcodeFlavor::Marlin | GcodeFlavor::Marlin2 => Some(Firmware::Marlin),
                    GcodeFlavor::RepRapFirmware => Some(Firmware::RepRap),
                    _ => None,
                })
                .flatten()
        };
        if !comments && firmware.is_none() {
            return None;
        }
        Some(Self {
            objects,
            comments,
            firmware,
        })
    }

    /// The object's number in the labels. On Bambu Lab printers it counts from 1: it is the printer's
    /// `identify_id`, where Bambu Studio reads 0 as no id, and the hosts send it back to skip the object.
    pub fn label_id(&self, i: usize) -> usize {
        if self.firmware == Some(Firmware::Bambu) {
            i + 1
        } else {
            i
        }
    }

    /// Orca's `; model label id:` header line on Bambu Lab printers: every label id in ascending order.
    /// The bit for an object in an `M624` mask is its place in this list.
    pub fn id_list(&self) -> Option<String> {
        (self.firmware == Some(Firmware::Bambu)).then(|| {
            let ids: Vec<String> = (0..self.objects.len())
                .map(|i| self.label_id(i).to_string())
                .collect();
            format!("; model label id: {}\n", ids.join(","))
        })
    }

    /// `M624` with the mask of the given objects (Orca's `GCode::_encode_label_ids_to_base64`).
    fn bambu_mask(objects: impl IntoIterator<Item = usize>) -> String {
        let bits = objects
            .into_iter()
            .filter(|&i| i < BAMBU_MAX_LABELS)
            .fold(0u64, |m, i| m | (1u64 << i));
        format!("M624 {}\n", crate::thumbnail::base64_encode(&bits.to_le_bytes()))
    }

    /// Orca's lines round the timelapse G-code of a layer on a Bambu Lab printer with several objects
    /// (`insert_timelapse_gcode` in `GCode::process_layer`): the mask of the objects printed on the layer
    /// (0-based `layer`), so the printer skips the block once all of them are skipped.
    pub fn layer_wrap(
        &self,
        layer: u32,
        objects: &std::collections::BTreeSet<usize>,
    ) -> Option<(String, String)> {
        if self.firmware != Some(Firmware::Bambu) || self.objects.len() < 2 || objects.is_empty() {
            return None;
        }
        let ids: Vec<String> = objects.iter().map(|&i| self.label_id(i).to_string()).collect();
        let (ids, n) = (ids.join(","), layer + 1);
        Some((
            format!(
                "; object ids of layer {n} start: {ids}\n{}",
                Self::bambu_mask(objects.iter().copied())
            ),
            format!("; object ids of this layer{n} end: {ids}\nM625\n"),
        ))
    }

    /// Name the firmware sees: safe characters only, and unique.
    fn fw_name(&self, i: usize) -> String {
        let base: String = self
            .objects
            .get(i)
            .map_or("object", |o| o.name.as_str())
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        format!("{base}_id_{i}_copy_0")
    }

    /// Lines for the header, before the start G-code.
    pub fn header(&self) -> String {
        let mut s = String::new();
        match self.firmware {
            Some(Firmware::Klipper) => {
                for (i, o) in self.objects.iter().enumerate() {
                    let poly: Vec<String> = o
                        .hull
                        .iter()
                        .chain(o.hull.first())
                        .map(|p| format!("[{},{}]", fmt_g(p[0]), fmt_g(p[1])))
                        .collect();
                    let _ = writeln!(
                        s,
                        "EXCLUDE_OBJECT_DEFINE NAME={} CENTER={},{} POLYGON=[{}]",
                        self.fw_name(i),
                        fmt_g(o.center[0]),
                        fmt_g(o.center[1]),
                        poly.join(",")
                    );
                }
            }
            Some(Firmware::Bambu) | None => {}
            Some(Firmware::Marlin) => {
                for i in 0..self.objects.len() {
                    let _ = writeln!(s, "M486 S{i}\nM486 A{}\nM486 S-1", self.fw_name(i));
                }
            }
            Some(Firmware::RepRap) => {
                for i in 0..self.objects.len() {
                    let _ = writeln!(s, "M486 S{i} A\"{}\"\nM486 S-1", self.fw_name(i));
                }
            }
        }
        s
    }

    /// The object a path is labelled with: its owner ([`PathInfo::owner`], set as the layer was made). Brim,
    /// skirt, prime tower and custom paths are labelled with none, as Orca labels them.
    pub fn owner_of(&self, p: &crate::output::PathInfo) -> Option<usize> {
        if matches!(
            p.feature,
            Feature::Brim | Feature::Skirt | Feature::PrimeTower | Feature::Custom
        ) || p.owner == crate::preview::OBJECT_NONE
        {
            return None;
        }
        Some(usize::from(p.owner)).filter(|&i| i < self.objects.len())
    }

    /// Text before the retract that leaves an object (comment style).
    pub fn comment_end(&self, i: usize) -> Option<String> {
        self.comments.then(|| {
            format!(
                "; stop printing object {} id:{} copy 0\n",
                self.display(i),
                self.label_id(i)
            )
        })
    }

    /// Text before the retract that starts an object (comment style).
    pub fn comment_start(&self, i: usize) -> Option<String> {
        self.comments.then(|| {
            format!(
                "; printing object {} id:{} copy 0\n",
                self.display(i),
                self.label_id(i)
            )
        })
    }

    /// Text after the retract that leaves an object (firmware style).
    pub fn fw_end(&self, i: usize) -> Option<String> {
        match self.firmware? {
            Firmware::Klipper => Some(format!("EXCLUDE_OBJECT_END NAME={}\n", self.fw_name(i))),
            Firmware::Marlin | Firmware::RepRap => Some("M486 S-1\n".to_owned()),
            Firmware::Bambu => Some(format!(
                "; stop printing object, unique label id: {}\nM625\n",
                self.label_id(i)
            )),
        }
    }

    /// Text after the retract that starts an object (firmware style).
    pub fn fw_start(&self, i: usize) -> Option<String> {
        match self.firmware? {
            Firmware::Klipper => Some(format!("EXCLUDE_OBJECT_START NAME={}\n", self.fw_name(i))),
            Firmware::Marlin | Firmware::RepRap => Some(format!("M486 S{i}\n")),
            Firmware::Bambu => Some(format!(
                "; start printing object, unique label id: {}\n{}",
                self.label_id(i),
                Self::bambu_mask([i])
            )),
        }
    }

    fn display(&self, i: usize) -> &str {
        self.objects.get(i).map_or("object", |o| o.name.as_str())
    }
}

// ------------------------------------------------------------ substitutions

/// The profile's `gcode_substitutions` rules. What they write is linted like any other custom
/// G-code, so a rule cannot slip `M500` or a heater past the limits into the file.
pub fn substitution_rules(cfg: &PrintConfig) -> crate::error::Result<Vec<crate::subst::Rule>> {
    let list: Vec<String> = match cfg.raw.get("gcode_substitutions") {
        Some(serde_json::Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
        _ => return Ok(Vec::new()),
    };
    let rules = crate::subst::rules(&list);
    for r in &rules {
        let text = crate::subst::unescaped(&r.replace);
        crate::preflight::vet_custom(crate::gcode_lint::Section::Other, &text, cfg)?;
    }
    Ok(rules)
}

/// Applies the substitutions to a finished file; the second value names rules that could not run.
/// The edited file is linted against the file before it, since a rule can also make a command out of
/// what it matched, or take a comment mark away.
pub fn substitute(gcode: Vec<u8>, cfg: &PrintConfig) -> crate::error::Result<(Vec<u8>, Vec<String>)> {
    let rules = substitution_rules(cfg)?;
    if rules.is_empty() {
        return Ok((gcode, Vec::new()));
    }
    let (edited, skipped) = crate::subst::apply(&gcode, &rules);
    if edited != gcode {
        crate::preflight::vet_edit(
            &String::from_utf8_lossy(&gcode),
            &String::from_utf8_lossy(&edited),
            cfg,
        )?;
    }
    Ok((edited, skipped))
}

// ------------------------------------------------------------ machine limits

/// The first entry of a list setting (normal mode; the second is silent mode), or the number.
fn first_number(cfg: &PrintConfig, key: &str) -> Option<f64> {
    match cfg.raw.get(key)? {
        serde_json::Value::Array(a) => a.first().and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        }),
        serde_json::Value::String(s) => s.trim().parse().ok(),
        v => v.as_f64(),
    }
}

/// `M201`, `M203`, `M204` and `M205` with the machine's limits (Orca's `GCode::print_machine_envelope`), for a
/// profile that asks for them (`emit_machine_limits_to_gcode`, on by default) on Marlin and `RepRapFirmware`, so
/// the printer and the time estimate agree. A limit the profile lacks is left out. Marlin before 2 takes the
/// extruding acceleration for travel too; `RepRapFirmware` counts speeds and jerk in mm/min and uses `M566`.
pub fn machine_limits_lines(cfg: &PrintConfig, flavor: GcodeFlavor) -> String {
    let asked = match cfg.raw.get("machine_limits_usage") {
        Some(serde_json::Value::String(s)) => s == "emit_to_gcode",
        _ => truthy_or(cfg, "emit_machine_limits_to_gcode", true),
    };
    let marlin = matches!(flavor, GcodeFlavor::Marlin | GcodeFlavor::Marlin2);
    if !asked || !(marlin || flavor == GcodeFlavor::RepRapFirmware) {
        return String::new();
    }
    let factor = if flavor == GcodeFlavor::RepRapFirmware {
        60.0
    } else {
        1.0
    };
    let n = |k: &str| first_number(cfg, k);
    let axes = |prefix: &str, decimals: usize, scale: f64| -> Option<String> {
        let mut s = String::new();
        for (axis, key) in [("X", "x"), ("Y", "y"), ("Z", "z"), ("E", "e")] {
            let v = n(&format!("{prefix}_{key}"))? * scale;
            let _ = write!(s, " {axis}{v:.decimals$}");
        }
        Some(s)
    };
    let mut out = String::new();
    if let Some(a) = axes("machine_max_acceleration", 0, 1.0) {
        let _ = writeln!(out, "M201{a}");
    }
    if let Some(a) = axes("machine_max_speed", 0, factor) {
        let _ = writeln!(out, "M203{a}");
    }
    if let (Some(p), Some(r), Some(t)) = (
        n("machine_max_acceleration_extruding"),
        n("machine_max_acceleration_retracting"),
        n("machine_max_acceleration_travel"),
    ) {
        match flavor {
            GcodeFlavor::RepRapFirmware => {
                let _ = writeln!(out, "M204 P{p:.0} T{t:.0} ; sets acceleration (P, T), mm/sec^2");
            }
            GcodeFlavor::Marlin => {
                let _ = writeln!(out, "M204 P{p:.0} R{r:.0} T{p:.0}");
            }
            _ => {
                let _ = writeln!(
                    out,
                    "M204 P{p:.0} R{r:.0} T{t:.0} ; sets acceleration (P, T) and retract acceleration (R), mm/sec^2"
                );
            }
        }
    }
    if let Some(a) = axes("machine_max_jerk", 2, factor) {
        if flavor == GcodeFlavor::RepRapFirmware {
            let _ = writeln!(out, "M566{a} ; sets the jerk limits, mm/min");
        } else {
            let _ = writeln!(out, "M205{a} ; sets the jerk limits, mm/sec");
        }
    }
    if flavor == GcodeFlavor::Marlin2
        && let Some(j) = n("machine_max_junction_deviation").filter(|j| *j > 0.0)
    {
        let _ = writeln!(out, "M205 J{j:.3}");
    }
    out
}

/// A boolean setting, or `default` when the profile does not carry it.
fn truthy_or(cfg: &PrintConfig, key: &str, default: bool) -> bool {
    if cfg.raw.contains_key(key) {
        truthy(cfg, key)
    } else {
        default
    }
}

// ------------------------------------------------------ progress and totals

/// Hosts join shards into one file, and one shard cannot know the time before
/// it or the filaments of the layers in other shards. Each layer therefore ends
/// with a `;@L` line (its time, its extrusion per slot and the slots its paths
/// print with) and the file ends with a `;@F` line (the constants for the
/// totals). [`finalize`] reads them once the file is whole, writes `M73`
/// progress, the header's filament list and the statistics footer, and removes
/// the marker lines. Left in place they are plain comments.
pub fn layer_marker(time_s: f32, e_units: &[i64], tools: &[u8]) -> String {
    let e: Vec<String> = e_units.iter().map(i64::to_string).collect();
    let t: Vec<String> = tools.iter().map(u8::to_string).collect();
    format!(";@L {time_s:.3} {} {}\n", e.join(","), t.join(","))
}

/// Filament the start or end sequence pushes out, per slot in 1e-5 mm (index 0 is slot 1): a `;@S` line.
/// The writer counts it from the sequence's text ([`SequenceE`]); [`finalize`] adds every `;@S` line to the
/// totals with the layers' `;@L` extrusion and removes it. Nothing when the sequence pushes nothing.
pub fn sequence_marker(e_units: &[i64]) -> String {
    if e_units.iter().all(|&e| e == 0) {
        return String::new();
    }
    let e: Vec<String> = e_units.iter().map(i64::to_string).collect();
    format!(";@S {}\n", e.join(","))
}

/// The tool numbers a sequence may select; higher `T` numbers are printer commands (Bambu Lab's `T1000`,
/// `T255`), not filaments.
const SEQ_SLOTS: usize = 64;

/// Reads the filament a start or end sequence pushes out, from its text. The rule is for those two sequences
/// only; a tool change block inside the layers counts all of its extrusion, conditional or not. The rule:
/// - Every positive E counts, with or without XY motion: purge lines, chute purges and primes all leave the
///   nozzle.
/// - A negative E (a retraction) counts nothing and is owed: the next positive E of that filament first
///   restores it, and only the rest counts. A retraction and its prime therefore count once, and an extra
///   length on the prime counts.
/// - Lines inside firmware conditionals (`M622` to `M623`, which the printer may skip, such as calibration
///   lines) count nothing and owe nothing. A nested `M622` deepens the block, an `M623` without one is
///   ignored.
/// - `M82` and `M83` set absolute or relative E (absolute until told, as firmware starts), `G92` sets the
///   position, and `T<n>` selects the filament. E before any `T` belongs to the filament the print starts with.
#[derive(Debug, Clone)]
pub(crate) struct SequenceE {
    absolute: bool,
    pos: f64,
    depth: u32,
    tool: Option<usize>,
    /// The first filament the text selects, which E before it belongs to.
    first: Option<usize>,
    /// Retracted and not yet restored, mm, per slot; the last entry is for E before any tool select.
    debt: Vec<f64>,
    /// Counted, mm, per slot, with the same last entry.
    mm: Vec<f64>,
}

impl Default for SequenceE {
    fn default() -> Self {
        Self {
            absolute: true,
            pos: 0.0,
            depth: 0,
            tool: None,
            first: None,
            debt: vec![0.0; SEQ_SLOTS + 1],
            mm: vec![0.0; SEQ_SLOTS + 1],
        }
    }
}

/// The number after a command letter (`T12` gives 12), when the word is just the letter and digits.
fn word_number(word: &[u8]) -> Option<usize> {
    let digits = word.get(1..)?;
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(digits).ok()?.parse().ok()
}

impl SequenceE {
    /// A reader that starts in absolute (`M82`) or relative (`M83`) E.
    pub(crate) fn with_mode(absolute: bool) -> Self {
        Self {
            absolute,
            ..Self::default()
        }
    }

    /// Reads every line of `text`.
    pub(crate) fn feed(&mut self, text: &[u8]) {
        for line in text.split(|&b| b == b'\n') {
            self.line(line);
        }
    }

    /// Forgets what was counted so far and closes any open conditional, keeping the position, the
    /// filament and what is owed: the start of a new region.
    pub(crate) fn restart(&mut self) {
        self.mm.iter_mut().for_each(|v| *v = 0.0);
        self.depth = 0;
    }

    /// The filament in the nozzle (0-based), as when the text before selected it.
    pub(crate) fn set_tool(&mut self, slot: usize) {
        self.select(slot);
    }

    fn select(&mut self, slot: usize) {
        if slot >= SEQ_SLOTS {
            return;
        }
        if self.tool.is_none() {
            // What was owed before any tool select is the first filament's.
            let owed = self.debt.get_mut(SEQ_SLOTS).map_or(0.0, std::mem::take);
            if let Some(d) = self.debt.get_mut(slot) {
                *d += owed;
            }
            self.first = Some(slot);
        }
        self.tool = Some(slot);
    }

    fn line(&mut self, line: &[u8]) {
        let code = line.split(|&b| b == b';').next().unwrap_or_default();
        let mut words = code.split(u8::is_ascii_whitespace).filter(|w| !w.is_empty());
        let Some(cmd) = words.next() else { return };
        match cmd {
            b"M82" => self.absolute = true,
            b"M83" => self.absolute = false,
            b"M622" => self.depth += 1,
            b"M623" => self.depth = self.depth.saturating_sub(1),
            b"G92" => {
                let mut any = false;
                for w in words {
                    any = true;
                    if let (Some(b'E'), Some(v)) = (w.first(), parse_f64(w.get(1..))) {
                        self.pos = v;
                    }
                }
                if !any {
                    self.pos = 0.0;
                }
            }
            b"G0" | b"G1" | b"G2" | b"G3" => {
                let Some(v) = words
                    .find(|w| w.first() == Some(&b'E'))
                    .and_then(|w| parse_f64(w.get(1..)))
                else {
                    return;
                };
                let de = if self.absolute {
                    let d = v - self.pos;
                    self.pos = v;
                    d
                } else {
                    v
                };
                if self.depth > 0 || !de.is_finite() {
                    return;
                }
                let i = self.tool.unwrap_or(SEQ_SLOTS);
                let (Some(debt), Some(mm)) = (self.debt.get_mut(i), self.mm.get_mut(i)) else {
                    return;
                };
                if de < 0.0 {
                    *debt -= de;
                } else {
                    let paid = de.min(*debt);
                    *debt -= paid;
                    *mm += de - paid;
                }
            }
            _ if cmd.first() == Some(&b'T') => {
                if let Some(n) = word_number(cmd) {
                    self.select(n);
                }
            }
            _ => {}
        }
    }

    /// What was counted, in 1e-5 mm for `slots` slots. E before any tool select goes to the first filament
    /// the text selected, or to `first` (0-based, the filament the print starts with) when it selected none.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a sequence pushes far less than 2^63 hundred-thousandths of a mm"
    )]
    pub(crate) fn units(&self, slots: usize, first: usize) -> Vec<i64> {
        let mut mm: Vec<f64> = self.mm.iter().take(SEQ_SLOTS).copied().collect();
        if let (Some(v), Some(&before)) = (mm.get_mut(self.first.unwrap_or(first)), self.mm.get(SEQ_SLOTS)) {
            *v += before;
        }
        mm.iter()
            .take(slots.max(1))
            .map(|v| (v * 1e5).round() as i64)
            .collect()
    }
}

fn parse_f64(s: Option<&[u8]>) -> Option<f64> {
    std::str::from_utf8(s?).ok()?.parse().ok()
}

/// The end of a layer's own fan line (`M106 S255 ;@N`): [`finalize`] drops the line when the fan already runs at that
/// speed and removes the mark otherwise. Left in place it is a plain comment.
pub(crate) const FAN_MARK: &[u8] = b" ;@N";

/// `cmd` (a fan command and its line break) marked as a layer's own fan line.
pub(crate) fn layer_fan_line(cmd: &str) -> String {
    format!("{} ;@N\n", cmd.trim_end())
}

/// What a line does to the part fan, for dropping repeated layer fan lines.
enum FanChange {
    /// A part fan command, as it sets the fan: its words one space apart, with no fan index word.
    Set(Vec<u8>),
    /// Another fan's command (an auxiliary or chamber fan): the part fan keeps its speed.
    Other,
    /// A pause: the fans are not known after it.
    Unknown,
    /// A tool change (`T<n>`, or a Bambu Lab printer's `M620 S<n>`): the change G-code works the fans, so until the
    /// next layer fan line every fan's command counts, as it did before the part fan was tracked on its own.
    ToolChange,
}

/// What a line does to the part fan, or None when it does nothing to the fans. The part fan is tracked on its own:
/// a layer fan line is dropped only after the very same part fan command, whatever other fans' lines came between,
/// so a line that is needed is never dropped. `bambu`: on a Bambu Lab printer `M106 P1` is the part fan as well.
fn fan_change(line: &[u8], bambu: bool) -> Option<FanChange> {
    let code = line.split(|&b| b == b';').next().unwrap_or_default();
    let mut words = code.split(u8::is_ascii_whitespace).filter(|w| !w.is_empty());
    let first = words.next()?;
    match first {
        b"M106" | b"M107" | b"M126" | b"M127" => {
            let mut v = first.to_vec();
            for w in words {
                if let Some(index) = w.strip_prefix(b"P") {
                    match index {
                        b"0" => continue,
                        b"1" if bambu && first == b"M106" => continue,
                        _ => return Some(FanChange::Other),
                    }
                }
                v.push(b' ');
                v.extend_from_slice(w);
            }
            Some(FanChange::Set(v))
        }
        b"M600" | b"M601" | b"M0" | b"M1" | b"M25" | b"PAUSE" => Some(FanChange::Unknown),
        b"M620"
            if words
                .next()
                .is_some_and(|w| w.starts_with(b"S") && !w.starts_with(b"S255")) =>
        {
            Some(FanChange::ToolChange)
        }
        t if t
            .strip_prefix(b"T")
            .is_some_and(|n| !n.is_empty() && n.iter().all(u8::is_ascii_digit)) =>
        {
            Some(FanChange::ToolChange)
        }
        _ => None,
    }
}

/// A fan command of any fan as its words one space apart, fan index included.
fn any_fan_text(line: &[u8]) -> Vec<u8> {
    let code = line.split(|&b| b == b';').next().unwrap_or_default();
    let words: Vec<&[u8]> = code
        .split(u8::is_ascii_whitespace)
        .filter(|w| !w.is_empty())
        .collect();
    words.join(&b' ')
}

/// Where the thumbnails go: `;@T` with the sizes the profile asks for. Nothing when it asks for none.
pub fn thumbnail_marker(cfg: &PrintConfig) -> String {
    let (ok, _) = crate::thumbnail::specs(cfg);
    if ok.is_empty() {
        return String::new();
    }
    let list: Vec<String> = ok
        .iter()
        .map(|s| format!("{}x{}/{}", s.width, s.height, s.format.text()))
        .collect();
    format!(";@T {}\n", list.join(","))
}

/// The closing marker: filament constants per slot and whether the printer takes `M73`.
pub fn footer_marker(cfg: &PrintConfig, tools: u8, layer_count: u32, flavor: GcodeFlavor) -> String {
    let slots = 1..=tools.max(1);
    let list = |f: &dyn Fn(u8) -> f64| {
        slots
            .clone()
            .map(|s| format!("{}", f(s)))
            .collect::<Vec<_>>()
            .join(",")
    };
    // Orca's G-code processor writes `M73 P R` whatever the flavor (its normal time machine is always on).
    // Ultimaker's firmware shows its own progress from the header's print time.
    let m73 = !truthy(cfg, "disable_m73") && !flavor.is_ultimaker();
    // Absolute extruder distances on a flavor that never resets the extruder: finalize carries it on.
    let carry = crate::gcode::absolute_e_mode(cfg)
        && matches!(
            flavor,
            GcodeFlavor::Mach3 | GcodeFlavor::MakerWare | GcodeFlavor::Sailfish
        );
    format!(
        ";@F diam={} density={} cost={} layers={layer_count} m73={}{}{}\n",
        list(&|s| cfg.filament_diameter_for(s)),
        list(&|s| cfg.density(s)),
        list(&|s| cfg.cost_per_kg(s)),
        u8::from(m73),
        if carry { " ecarry=1" } else { "" },
        if bambu_printer(cfg, flavor) {
            " blocks=1"
        } else {
            ""
        }
    )
}

/// The settings as `; key = value` lines in key order, the way Orca writes its configuration block
/// (`GCode::append_full_config`, values serialized as `ConfigOption::serialize`): a switch as 1 or 0, a list of
/// numbers joined by commas, a list of points as `XxY` joined by commas, a list of texts joined by semicolons
/// with a text quoted when it holds a space, tab, quote, backslash or line break (`escape_strings_cstyle`),
/// and a single text with its line breaks, quotes and backslashes escaped (`escape_string_cstyle`). Escaping
/// keeps every value on its own comment line. A percent setting (Orca's `coPercent` and `coPercents`) given as
/// a number gets its `%`, as Orca writes it.
pub fn config_lines(cfg: &PrintConfig) -> String {
    const PERCENT_KEYS: &str = include_str!(concat!(env!("OUT_DIR"), "/percent_keys.txt"));
    fn escape(s: &str) -> String {
        let mut o = String::with_capacity(s.len());
        for ch in s.chars() {
            match ch {
                '\r' => o.push_str("\\r"),
                '\n' => o.push_str("\\n"),
                '\\' | '"' => {
                    o.push('\\');
                    o.push(ch);
                }
                c if c.is_control() => o.push(' '),
                c => o.push(c),
            }
        }
        o
    }
    fn scalar(v: &serde_json::Value) -> Option<String> {
        match v {
            serde_json::Value::Bool(b) => Some(if *b { "1" } else { "0" }.to_owned()),
            serde_json::Value::Number(n) => Some(match n.as_f64() {
                Some(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{f:.0}"),
                Some(f) => format!("{f}"),
                None => n.to_string(),
            }),
            _ => None,
        }
    }
    let mut keys: Vec<&String> = cfg.raw.keys().collect();
    keys.sort_unstable();
    let mut out = String::new();
    for k in keys {
        let Some(v) = cfg.raw.get(k) else { continue };
        let value = match v {
            serde_json::Value::String(s) => escape(s),
            serde_json::Value::Array(items) => {
                if items.iter().all(|i| matches!(i, serde_json::Value::String(_))) {
                    let one = items.len() == 1;
                    items
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(|s| {
                            let quote = (one && s.is_empty())
                                || s.chars()
                                    .any(|c| matches!(c, ' ' | '\t' | '\\' | '"' | '\r' | '\n'));
                            if quote {
                                format!("\"{}\"", escape(s))
                            } else {
                                s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(";")
                } else if items
                    .iter()
                    .all(|i| matches!(i, serde_json::Value::Array(p) if p.len() == 2))
                {
                    items
                        .iter()
                        .filter_map(|i| match i {
                            serde_json::Value::Array(p) => {
                                Some(format!("{}x{}", scalar(p.first()?)?, scalar(p.get(1)?)?))
                            }
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join(",")
                } else {
                    items.iter().filter_map(scalar).collect::<Vec<_>>().join(",")
                }
            }
            serde_json::Value::Null | serde_json::Value::Object(_) => continue,
            other => scalar(other).unwrap_or_default(),
        };
        let percent = PERCENT_KEYS.lines().any(|p| p == k.as_str());
        let value = match v {
            serde_json::Value::Number(_) if percent => format!("{value}%"),
            serde_json::Value::Array(items)
                if percent && !items.is_empty() && items.iter().all(serde_json::Value::is_number) =>
            {
                value
                    .split(',')
                    .map(|x| format!("{x}%"))
                    .collect::<Vec<_>>()
                    .join(",")
            }
            _ => value,
        };
        let key: String = k
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        let _ = writeln!(out, "; {key} = {value}");
    }
    out
}

/// Time as slicers print it: `1d 2h 3m 4s`, leaving off the leading zero units.
pub fn format_time(total_s: f64) -> String {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a print lasts far less than 2^63 seconds"
    )]
    let t = total_s.max(0.0).round() as u64;
    let (d, h, m, s) = (t / 86_400, t % 86_400 / 3600, t % 3600 / 60, t % 60);
    if d > 0 {
        format!("{d}d {h}h {m}m {s}s")
    } else if h > 0 {
        format!("{h}h {m}m {s}s")
    } else if m > 0 {
        format!("{m}m {s}s")
    } else {
        format!("{s}s")
    }
}

struct Footer {
    /// Per slot; the last entry repeats for higher slots.
    diameter: Vec<f64>,
    density: Vec<f64>,
    cost: Vec<f64>,
    m73: bool,
    e_carry: bool,
    /// Orca's block markers for a Bambu Lab printer: the file closes its executable block.
    blocks: bool,
}

fn num_list(v: &str) -> Vec<f64> {
    v.split(',').filter_map(|x| x.parse().ok()).collect()
}

fn parse_footer(line: &str) -> Footer {
    let mut f = Footer {
        diameter: Vec::new(),
        density: Vec::new(),
        cost: Vec::new(),
        m73: false,
        e_carry: false,
        blocks: false,
    };
    for kv in line.split_ascii_whitespace().skip(1) {
        match kv.split_once('=') {
            Some(("diam", v)) => {
                f.diameter = num_list(v)
                    .into_iter()
                    .filter(|d| d.is_finite() && *d > 0.0)
                    .collect();
            }
            Some(("density", v)) => f.density = num_list(v),
            Some(("cost", v)) => f.cost = num_list(v),
            Some(("m73", v)) => f.m73 = v == "1",
            Some(("ecarry", v)) => f.e_carry = v == "1",
            Some(("blocks", v)) => f.blocks = v == "1",
            _ => {}
        }
    }
    f
}

impl Footer {
    /// Cross-section of slot index `i`'s filament, mm2.
    fn area(&self, i: usize) -> f64 {
        let d = self
            .diameter
            .get(i)
            .or(self.diameter.last())
            .copied()
            .unwrap_or(1.75);
        std::f64::consts::PI * (d / 2.0).m_powi(2)
    }

    fn density(&self, i: usize) -> f64 {
        self.density
            .get(i)
            .or(self.density.last())
            .copied()
            .unwrap_or(crate::config::DEFAULT_DENSITY)
    }

    fn cost(&self, i: usize) -> f64 {
        self.cost.get(i).or(self.cost.last()).copied().unwrap_or(0.0)
    }
}

/// Writes `M73` progress and the statistics footer from the markers in a whole
/// file and removes them. A file without markers comes back unchanged.
pub fn finalize(gcode: &[u8]) -> Vec<u8> {
    finalize_with(gcode, None)
}

/// [`finalize`] with the image to write as thumbnails, when the profile asks for them.
pub fn finalize_with(gcode: &[u8], thumbnail: Option<&crate::thumbnail::Thumb>) -> Vec<u8> {
    finalize_with_config(gcode, thumbnail, None)
}

/// [`finalize_with`] that also renders the layers whose G-code reads the filament used so far
/// (`extruded_weight_total` and the like, see `weight.rs`), with the profile `cfg` when given.
/// Marks the start G-code carries for `print_time_sec` and `used_filament_length`; the finished file
/// has the print time (seconds) and the filament used (meters) in their place, as in Orca's G-code processor.
pub(crate) const TIME_MARK: &str = "_GP_PRINT_TIME_SEC_PLACEHOLDER";
pub(crate) const LENGTH_MARK: &str = "_GP_USED_FILAMENT_LENGTH_PLACEHOLDER";
/// The header line that becomes Bambu Lab's `; model printing time: ...; total estimated time: ...`
/// (Orca's `Estimated_Printing_Time_Placeholder`); the model time leaves out the time before the first layer.
pub(crate) const ESTIMATE_MARK: &str = ";_GP_ESTIMATED_PRINTING_TIME_PLACEHOLDER";
/// The header line that becomes Bambu Lab's `; filament: 1,2,...`, the slots the plate's paths print with.
/// The shard with the header holds only its own layers, so finalize writes it from every layer's `;@L` line.
pub(crate) const FILAMENT_MARK: &str = ";_SX_USED_FILAMENTS_PLACEHOLDER";

fn replace_mark(line: &[u8], mark: &str, text: &str) -> Option<Vec<u8>> {
    let m = mark.as_bytes();
    let at = line.windows(m.len()).position(|w| w == m)?;
    let mut v = Vec::with_capacity(line.len() + text.len());
    v.extend_from_slice(line.get(..at)?);
    v.extend_from_slice(text.as_bytes());
    v.extend_from_slice(line.get(at + m.len()..)?);
    Some(v)
}

/// `cfg` with the `filament_map` of the file's configuration block (`; filament_map = 2,1`), on a printer
/// with a filament map whose settings do not already carry that map. On a printer whose hotends are its tools (the
/// H3C) the map that tells the filaments apart is the hotend of each, `filament_nozzle_map`.
pub fn map_from_gcode(gcode: &[u8], cfg: &crate::config::PrintConfig) -> Option<crate::config::PrintConfig> {
    if !crate::nozzles::shared(cfg) {
        return None;
    }
    let key = if crate::nozzles::hotend_tools(cfg) {
        "filament_nozzle_map"
    } else {
        "filament_map"
    };
    let prefix = format!("; {key} = ");
    let line = gcode
        .split(|&b| b == b'\n')
        .take_while(|l| !l.starts_with(b";LAYER_CHANGE"))
        .find_map(|l| l.strip_prefix(prefix.as_bytes()))?;
    let map: Vec<serde_json::Value> = String::from_utf8_lossy(line)
        .split(',')
        .filter_map(|t| t.trim().parse::<u32>().ok())
        .map(|v| serde_json::json!(v))
        .collect();
    if map.is_empty() || cfg.raw.get(key) == Some(&serde_json::Value::Array(map.clone())) {
        return None;
    }
    let mut c = cfg.clone();
    c.raw.insert(key.into(), serde_json::Value::Array(map));
    let _ = c.refresh_variants().ok()?;
    Some(c)
}

pub fn finalize_with_config(
    gcode: &[u8],
    thumbnail: Option<&crate::thumbnail::Thumb>,
    cfg: Option<&crate::config::PrintConfig>,
) -> Vec<u8> {
    finalize_timed(gcode, thumbnail, cfg).0
}

/// How a finished file's print time divides: the part before the first layer (heating, homing, leveling, the
/// purge line: the start G-code) and each layer's own seconds, the last one with the end G-code. The two add
/// up to the time the footer states, so a preview that plays these times ends where the estimate does.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Timing {
    pub prepare_s: f64,
    pub layer_s: Vec<f64>,
}

/// [`finalize_with_config`] that also returns the file's [`Timing`] (empty for a file without layer markers).
pub fn finalize_timed(
    gcode: &[u8],
    thumbnail: Option<&crate::thumbnail::Thumb>,
    cfg: Option<&crate::config::PrintConfig>,
) -> (Vec<u8>, Timing) {
    finalize_in_chunks(gcode, thumbnail, cfg, SCAN)
}

/// [`finalize_timed`], looking through `size` bytes at a time for the lines it has to read ([`lines_to_read`]).
fn finalize_in_chunks(
    gcode: &[u8],
    thumbnail: Option<&crate::thumbnail::Thumb>,
    cfg: Option<&crate::config::PrintConfig>,
    size: usize,
) -> (Vec<u8>, Timing) {
    // Orca's preheat before tool changes needs the whole file (it looks back across layers).
    let preheated;
    let gcode = match cfg.filter(|c| crate::preheat::wanted(c)) {
        Some(c) => {
            preheated = crate::preheat::apply(gcode, c);
            preheated.as_slice()
        }
        None => gcode,
    };
    let mut times: Vec<f64> = Vec::new();
    let mut extruded: Vec<i64> = Vec::new();
    let mut per_layer: Vec<Vec<i64>> = Vec::new();
    let mut used = std::collections::BTreeSet::new();
    let mut footer: Option<Footer> = None;
    // The start and end sequences' own extrusion (`;@S`).
    let mut sequence: Vec<i64> = Vec::new();
    let add = |acc: &mut Vec<i64>, i: usize, v: i64| {
        if acc.len() <= i {
            acc.resize(i + 1, 0);
        }
        if let Some(a) = acc.get_mut(i) {
            *a += v;
        }
    };
    for line in gcode.split(|&b| b == b'\n') {
        if let Some(rest) = line.strip_prefix(b";@S ") {
            for (i, e) in String::from_utf8_lossy(rest).trim().split(',').enumerate() {
                let v: i64 = e.parse().unwrap_or(0);
                add(&mut sequence, i, v);
            }
        } else if let Some(rest) = line.strip_prefix(b";@L ") {
            let text = String::from_utf8_lossy(rest);
            let mut it = text.split_ascii_whitespace();
            times.push(it.next().and_then(|t| t.parse().ok()).unwrap_or(0.0));
            per_layer.push(Vec::new());
            for (i, e) in it.next().unwrap_or("").split(',').enumerate() {
                let v: i64 = e.parse().unwrap_or(0);
                if let Some(l) = per_layer.last_mut() {
                    l.push(v);
                }
                if let Some(slot) = extruded.get_mut(i) {
                    *slot += v;
                } else {
                    extruded.push(v);
                }
            }
            used.extend(
                it.next()
                    .unwrap_or("")
                    .split(',')
                    .filter_map(|t| t.parse::<u8>().ok()),
            );
        } else if line.starts_with(b";@F ") && footer.is_none() {
            footer = Some(parse_footer(&String::from_utf8_lossy(line)));
        }
    }
    if times.is_empty() && footer.is_none() {
        return (gcode.to_vec(), Timing::default());
    }
    for (i, &v) in sequence.iter().enumerate() {
        add(&mut extruded, i, v);
    }
    // With the settings at hand, the times come from reading the whole file the way Orca's G-code
    // processor does (`printtime`); the layer markers' own times are the fallback.
    let mut first_layer = times.first().copied().unwrap_or(0.0);
    // Seconds into the print at the end of each line, for progress after every move (Orca's
    // `GCodeProcessor::post_process`), and the time before the first layer (its `prepare_time`).
    let mut line_times: Vec<f64> = Vec::new();
    let mut prepare = 0.0;
    // The filament map the file was written with, from its configuration block, when the settings at hand
    // leave the engine's pick out (the shards of a slice are finished with the request's own settings).
    let mapped = cfg.and_then(|c| map_from_gcode(gcode, c));
    if let Some(c) = mapped.as_ref().or(cfg) {
        let est = crate::printtime::estimate(gcode, c, true);
        if let Some(i) = gcode
            .split(|&b| b == b'\n')
            .position(|l| l.starts_with(b";LAYER_CHANGE"))
        {
            prepare = est.lines.get(i).copied().unwrap_or(0.0);
        }
        line_times = est.lines;
        let n = times.len();
        for (i, t) in times.iter_mut().enumerate() {
            *t = est.segments.get(i).copied().unwrap_or(0.0);
            // What follows the last marker (the end G-code) counts with the last layer.
            if i + 1 == n {
                *t += est.segments.iter().skip(n).sum::<f64>();
            }
        }
        first_layer = est.first_layer;
    }
    let total: f64 = times.iter().sum();
    // The first layer's time as read from the file runs from the top of the file, the start G-code included.
    let timing = Timing {
        prepare_s: prepare.min(times.first().copied().unwrap_or(0.0)),
        layer_s: times
            .iter()
            .enumerate()
            .map(|(i, &t)| if i == 0 { (t - prepare).max(0.0) } else { t })
            .collect(),
    };
    let footer = footer.unwrap_or(Footer {
        diameter: Vec::new(),
        density: Vec::new(),
        cost: Vec::new(),
        m73: false,
        e_carry: false,
        blocks: false,
    });
    let carried;
    let gcode = if footer.e_carry {
        carried = crate::gcode::carry_e(gcode);
        carried.as_slice()
    } else {
        gcode
    };
    // Ultimaker's header: the print time, filament volumes, extent and slice id only the whole file knows.
    let griffin = crate::griffin::has_header(gcode).then(|| {
        let (min, max) = crate::griffin::extent(gcode);
        #[allow(clippy::cast_precision_loss, reason = "extrusion totals stay far below 2^52")]
        crate::griffin::Totals {
            time_s: total,
            volume: extruded
                .iter()
                .enumerate()
                .map(|(i, &e)| e as f64 / 1e5 * footer.area(i))
                .collect(),
            used: used.clone(),
            min,
            max,
            uuid: crate::griffin::uuid(gcode),
        }
    });
    let mut in_head = griffin.is_some();
    let mut out = Vec::with_capacity(gcode.len() + times.len() * 16 + 512);
    let (mut layer, mut done) = (0usize, 0.0f64);
    let mut last = (u32::MAX, u32::MAX);
    // Orca's progress pair: the share done, rounded down, and the minutes left (`time_in_minutes`).
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a percentage and minutes"
    )]
    let progress = |done: f64| -> (u32, u32) {
        (
            ((done / total * 100.0).floor() as u32).min(100),
            ((total - done).max(0.0) + 0.5).div_euclid(60.0) as u32,
        )
    };
    let per_move = footer.m73 && total > 0.0 && !line_times.is_empty();
    // The part fan command in force, from the first layer's own fan line on (the start G-code's are not counted, as Orca's
    // cooling buffer writes the first layer's fan whatever the start did); None while it is not known.
    let mut fan: Option<Vec<u8>> = None;
    let mut fan_known = false;
    // After a tool change, until the next layer fan line: the part fan lines between are the change's own.
    let mut changing = false;
    // The moves in between go out as they are, in one piece.
    let mut copied = 0usize;
    for (li, at) in lines_to_read(gcode, size, |li| {
        line_times.get(li).filter(|_| per_move).map(|&t| progress(t))
    }) {
        out.extend_from_slice(gcode.get(copied..at).unwrap_or(&[]));
        let rest = gcode.get(at..).unwrap_or(&[]);
        let line = rest.split(|&b| b == b'\n').next().unwrap_or(&[]);
        // The piece after the final newline has none of its own.
        let newline = line.len() < rest.len();
        copied = at + line.len() + usize::from(newline);
        if let Some(cmd) = line.strip_suffix(FAN_MARK) {
            let cmd = cmd.trim_ascii_end();
            let now = match fan_change(cmd, footer.blocks) {
                Some(FanChange::Set(v)) => Some(v),
                _ => None,
            };
            if fan_known && now.is_some() && fan == now {
                continue;
            }
            fan_known = true;
            changing = false;
            fan = now;
            out.extend_from_slice(cmd);
            if newline {
                out.push(b'\n');
            }
            continue;
        }
        if fan_known && let Some(change) = fan_change(line, footer.blocks) {
            match change {
                FanChange::Set(_) | FanChange::Other if changing => fan = Some(any_fan_text(line)),
                FanChange::Set(v) => fan = Some(v),
                FanChange::Other => {}
                FanChange::Unknown => fan = None,
                FanChange::ToolChange => changing = true,
            }
        }
        if line.starts_with(b";@L ") || line.starts_with(b";@S ") {
            continue;
        }
        if let Some(t) = griffin.as_ref().filter(|_| in_head) {
            if line.starts_with(b";LAYER_CHANGE") {
                in_head = false;
            } else if line.windows(3).any(|w| w == b";@U")
                || line
                    .windows(crate::griffin::MARK.len())
                    .any(|w| w == crate::griffin::MARK.as_bytes())
            {
                if let Some(v) = crate::griffin::fill(line, t) {
                    out.extend_from_slice(&v);
                    if newline {
                        out.push(b'\n');
                    }
                }
                continue;
            }
        }
        if line == b";@P" {
            // The first progress line, at the top of the executable block.
            if footer.m73 && total > 0.0 {
                let (_, r) = progress(0.0);
                write_line(&mut out, &format!("M73 P0 R{r}"));
                last = (0, r);
            }
            continue;
        }
        if line == FILAMENT_MARK.as_bytes() {
            let list: Vec<String> = used.iter().map(u8::to_string).collect();
            let list = if list.is_empty() {
                "1".to_owned()
            } else {
                list.join(",")
            };
            write_line(&mut out, &format!("; filament: {list}"));
            continue;
        }
        if line == ESTIMATE_MARK.as_bytes() {
            write_line(
                &mut out,
                &format!(
                    "; model printing time: {}; total estimated time: {}",
                    format_time(total - prepare),
                    format_time(total)
                ),
            );
            write_line(
                &mut out,
                &format!(
                    "; estimated first layer printing time (normal mode) = {}",
                    format_time(first_layer)
                ),
            );
            continue;
        }
        if let Some(doc) = line.strip_prefix(crate::weight::MARKER) {
            // Filament used before this layer: the layers counted so far, less the one just opened.
            let before = layer.saturating_sub(1);
            let slots = per_layer.iter().map(Vec::len).max().unwrap_or(0);
            let (mut weight, mut volume) = (vec![0.0; slots], vec![0.0; slots]);
            for l in per_layer.iter().take(before) {
                for (i, &e) in l.iter().enumerate() {
                    #[allow(clippy::cast_precision_loss, reason = "extrusion totals stay far below 2^52")]
                    let v = e as f64 / 1e5 * footer.area(i);
                    if let (Some(w), Some(vol)) = (weight.get_mut(i), volume.get_mut(i)) {
                        *vol += v;
                        *w += v * footer.density(i) * 0.001;
                    }
                }
            }
            let used = crate::weight::Used { weight, volume };
            out.extend_from_slice(
                crate::weight::render(&String::from_utf8_lossy(doc), &used, cfg).as_bytes(),
            );
            continue;
        }
        if let Some(rest) = line.strip_prefix(b";@T ") {
            if let Some(img) = thumbnail {
                let list: Vec<String> = String::from_utf8_lossy(rest)
                    .split(',')
                    .map(str::to_owned)
                    .collect();
                let (specs, _) = crate::thumbnail::parse_specs(&list, "PNG");
                out.extend_from_slice(crate::thumbnail::comment_blocks(&specs, img).as_bytes());
                // COLPIC images open the file, ahead of the header written so far. Their lines end with a bare
                // CR; one LF after the last puts what follows on a line of its own for readers that split on LF.
                let colpic = crate::thumbnail::colpic_blocks(&specs, img);
                if !colpic.is_empty() {
                    let mut head = colpic.into_bytes();
                    head.push(b'\n');
                    head.append(&mut out);
                    out = head;
                }
            }
            continue;
        }
        if line.starts_with(b";@F ") {
            if footer.m73 {
                write_line(&mut out, "M73 P100 R0");
            }
            if footer.blocks {
                write_line(&mut out, "; EXECUTABLE_BLOCK_END");
                write_line(&mut out, "");
            }
            out.extend_from_slice(stats_block(&extruded, &footer, layer, total, first_layer).as_bytes());
            continue;
        }
        if line.starts_with(b";LAYER_CHANGE") {
            if footer.m73 && total > 0.0 && !per_move {
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a percentage and minutes"
                )]
                let (p, r) = (
                    ((done / total * 100.0).floor() as u32).min(99),
                    ((total - done).max(0.0) / 60.0).floor() as u32,
                );
                if (p, r) != last {
                    write_line(&mut out, &format!("M73 P{p} R{r}"));
                    last = (p, r);
                }
            }
            done += times.get(layer).copied().unwrap_or(0.0);
            layer += 1;
        }
        if line.windows(4).any(|w| w == b"_GP_") {
            let mut v = line.to_vec();
            #[allow(clippy::cast_precision_loss, reason = "extrusion totals stay far below 2^52")]
            let used_mm: f64 = extruded.iter().map(|&e| e as f64 / 1e5).sum();
            for (mark, text) in [
                (TIME_MARK, format!("{total:.2}")),
                (LENGTH_MARK, format!("{:.2}", used_mm / 1000.0)),
            ] {
                while let Some(r) = replace_mark(&v, mark, &text) {
                    v = r;
                }
            }
            out.extend_from_slice(&v);
        } else if let Some(tag) = footer.blocks.then(|| bbl_tag(line)).flatten() {
            out.extend_from_slice(&tag);
        } else {
            out.extend_from_slice(line);
        }
        if newline {
            out.push(b'\n');
        }
        // Progress after every move whose pair changed, as Orca's post-processing writes it.
        if per_move
            && is_move(line)
            && let Some(&at) = line_times.get(li)
        {
            let pair = progress(at);
            if pair != last {
                write_line(&mut out, &format!("M73 P{} R{}", pair.0, pair.1));
                last = pair;
            }
        }
    }
    out.extend_from_slice(gcode.get(copied..).unwrap_or(&[]));
    (out, timing)
}

/// Bytes [`lines_to_read`] looks through at a time on one thread.
const SCAN: usize = 512 * 1024;

fn is_move(line: &[u8]) -> bool {
    matches!(line.get(..3), Some(b"G0 " | b"G1 " | b"G2 " | b"G3 "))
}

/// The lines [`finalize_timed`] has to read one by one, as their number and where they start, in order: all of them up
/// to the first layer, and from there on all but the moves it would write as they are. Those carry no mark, and the
/// progress `pair` at their line is the one of the move before. One thread looks through `size` bytes at a time and
/// always gives the first move it meets, so with 0 every line is read.
fn lines_to_read(
    gcode: &[u8],
    size: usize,
    pair: impl Fn(usize) -> Option<(u32, u32)> + Sync + Send,
) -> Vec<(usize, usize)> {
    let mut read = Vec::new();
    let mut at = 0usize;
    for (li, line) in gcode.split(|&b| b == b'\n').enumerate() {
        if line.starts_with(b";LAYER_CHANGE") {
            break;
        }
        read.push((li, at));
        at += line.len() + 1;
    }
    let Some(body) = gcode.get(at..) else {
        return read;
    };
    let chunks = crate::gcode::line_chunks(body, size);
    let newlines = crate::par::map(&chunks, |c| crate::gcode::newlines(c));
    let mut starts = Vec::with_capacity(chunks.len());
    let mut li = read.len();
    for (k, (chunk, n)) in chunks.iter().zip(newlines).enumerate() {
        starts.push((k, li, at));
        li += n;
        at += chunk.len();
    }
    let found = crate::par::map(&starts, |&(k, first, start)| {
        let marks = chunks.get(k).is_some_and(|c| c.windows(4).any(|w| w == b"_GP_"));
        let mut found = Vec::new();
        let mut at = start;
        // The pair of the move before in this chunk; none after a line that may write another.
        let mut before = None;
        for (li, line) in (first..).zip(crate::gcode::chunk_lines(&chunks, k)) {
            let plain = is_move(line)
                && !line.ends_with(FAN_MARK)
                && !(marks && line.windows(4).any(|w| w == b"_GP_"));
            if plain {
                let now = Some(pair(li));
                if now != before {
                    found.push((li, at));
                }
                before = now;
            } else {
                found.push((li, at));
                if line == b";@P" {
                    before = None;
                }
            }
            at += line.len() + 1;
        }
        found
    });
    read.extend(found.into_iter().flatten());
    read
}

/// `gcode_add_line_number` (Orca's `gcode_add_line_number` in GCode/PostProcessor.cpp): every command line
/// gets `N<n> ` in front, counting from 1. Unlike Orca, comment and empty lines are left as they are and not
/// counted, as G-code line numbers go on commands only.
pub fn number_lines(gcode: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(gcode.len() + gcode.len() / 4);
    let mut n: u64 = 0;
    let mut lines = gcode.split(|&b| b == b'\n').peekable();
    while let Some(line) = lines.next() {
        let body = line.trim_ascii_start();
        if !body.is_empty() && !body.starts_with(b";") {
            n += 1;
            out.push(b'N');
            out.extend_from_slice(n.to_string().as_bytes());
            out.push(b' ');
        }
        out.extend_from_slice(line);
        if lines.peek().is_some() {
            out.push(b'\n');
        }
    }
    out
}

/// The print time a finished file's footer states, seconds (`; estimated printing time (normal mode)`).
pub fn footer_time(gcode: &[u8]) -> Option<f64> {
    let key = b"; estimated printing time (normal mode) = ";
    let tail = gcode.get(gcode.len().saturating_sub(4096)..)?;
    let at = tail.windows(key.len()).rposition(|w| w == key)?;
    let text = String::from_utf8_lossy(tail.get(at + key.len()..)?);
    let line = text.lines().next()?;
    let mut t = 0.0;
    for part in line.split_ascii_whitespace() {
        let (n, unit) = part.split_at(part.len().saturating_sub(1));
        let n: f64 = n.parse().ok()?;
        t += n * match unit {
            "d" => 86_400.0,
            "h" => 3600.0,
            "m" => 60.0,
            "s" => 1.0,
            _ => return None,
        };
    }
    Some(t)
}

/// the processor tags orca writes for a bambu lab printer (`GCodeProcessor::Reserved_Tags`) in place of
/// the compatible ones the writer uses, and `; Z_HEIGHT:` from `GCode::change_layer`
fn bbl_tag(line: &[u8]) -> Option<Vec<u8>> {
    const TAGS: [(&[u8], &[u8]); 9] = [
        (b";LAYER_CHANGE", b"; CHANGE_LAYER"),
        (b";Z:", b"; Z_HEIGHT: "),
        (b";HEIGHT:", b"; LAYER_HEIGHT: "),
        (b";TYPE:", b"; FEATURE: "),
        (b";WIDTH:", b"; LINE_WIDTH: "),
        (b";WIPE_START", b"; WIPE_START"),
        (b";WIPE_END", b"; WIPE_END"),
        (b";COLOR_CHANGE", b"; COLOR_CHANGE"),
        (b";PAUSE_PRINT", b"; PAUSE_PRINTING"),
    ];
    if line.first() != Some(&b';') {
        return None;
    }
    // The printer maker's slicer names the first solid layer over sparse infill a bridge.
    if line == b";TYPE:Internal Bridge" {
        return Some(b"; FEATURE: Bridge".to_vec());
    }
    let (from, to) = TAGS.iter().find(|(from, _)| line.starts_with(from))?;
    let mut v = to.to_vec();
    v.extend_from_slice(line.get(from.len()..)?);
    Some(v)
}

fn write_line(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(s.as_bytes());
    out.push(b'\n');
}

fn stats_block(extruded: &[i64], f: &Footer, layers: usize, total: f64, first: f64) -> String {
    let (mut mm, mut cm3, mut grams, mut cost) = (Vec::new(), Vec::new(), Vec::new(), 0.0);
    for (i, &e) in extruded.iter().enumerate() {
        #[allow(clippy::cast_precision_loss, reason = "extrusion totals stay far below 2^52")]
        let len = e as f64 / 1e5;
        // Each filament's own diameter.
        let volume = len * f.area(i) / 1000.0;
        let g = volume * f.density(i);
        cost += g / 1000.0 * f.cost(i);
        mm.push(len);
        cm3.push(volume);
        grams.push(g);
    }
    let join = |v: &[f64]| v.iter().map(|x| format!("{x:.2}")).collect::<Vec<_>>().join(", ");
    let mut s = String::new();
    let _ = writeln!(s, "; filament used [mm] = {}", join(&mm));
    let _ = writeln!(s, "; filament used [cm3] = {}", join(&cm3));
    let _ = writeln!(s, "; filament used [g] = {}", join(&grams));
    let _ = writeln!(s, "; total filament used [g] = {:.2}", grams.iter().sum::<f64>());
    let _ = writeln!(s, "; total filament cost = {cost:.2}");
    let _ = writeln!(s, "; total layers count = {layers}");
    let _ = writeln!(
        s,
        "; estimated printing time (normal mode) = {}",
        format_time(total)
    );
    let _ = writeln!(
        s,
        "; estimated first layer printing time (normal mode) = {}",
        format_time(first)
    );
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a sequence reader counts in `text`, mm per slot, for `slots` slots starting on slot index 0.
    #[allow(clippy::cast_precision_loss, reason = "small test totals")]
    fn sequence_mm(text: &str, slots: usize) -> Vec<f64> {
        let mut s = SequenceE::default();
        s.feed(text.as_bytes());
        s.units(slots, 0).iter().map(|&u| u as f64 / 1e5).collect()
    }

    #[test]
    fn raw_infill_retraction_modes_match_imported_settings() {
        use serde_json::json;
        for (mode, sticky, old, expected) in [
            (json!("Auto"), json!(["None", "Low"]), false, true),
            (json!(["Auto"]), json!(["Low", "High"]), true, false),
            (json!("Auto"), json!("Medium"), true, false),
            (json!("Enabled"), json!("High"), false, true),
            (json!("Disabled"), json!("Low"), true, false),
            (json!("unknown"), json!("Low"), true, true),
            (json!(null), json!("Low"), false, false),
        ] {
            let cfg = PrintConfig::from_json(
                &serde_json::to_vec(&json!({
                    "reduce_infill_retraction_mode": mode,
                    "filament_metal_stickiness": sticky,
                    "reduce_infill_retraction": old,
                }))
                .unwrap(),
            )
            .unwrap();
            assert_eq!(reduce_infill_retraction(&cfg), expected);
            assert_eq!(crate::travel::wants_areas(&cfg), expected);
        }
    }

    #[test]
    fn sequences_count_every_push_outside_firmware_conditionals() {
        // An E-only purge counts as much as a purge line; a comment's E is not a word.
        assert_eq!(
            sequence_mm("M83\nG1 E50 F200\nG1 X10 E5\nG1 X1 ; E7\n", 1),
            [55.0]
        );
        // Nested conditionals: only depth 0 counts; a stray M623 is ignored; M622.1 is not a conditional.
        let text = "M83\nM623\nG1 X1 E1\nM622 J1\nG1 X2 E5\n  M622 J0\n  G1 E3\n  M623\nG1 E4\nM623\n\
                    M622.1 S1\nG1 X3 E2\n";
        assert_eq!(sequence_mm(text, 1), [3.0]);
        // Nothing inside a block is owed either: its retraction is not paid back by the push after it.
        assert_eq!(sequence_mm("M83\nM622 J1\nG1 E-2\nM623\nG1 X1 E2\n", 1), [2.0]);
    }

    #[test]
    fn a_retraction_is_owed_and_its_extra_prime_counts() {
        assert_eq!(sequence_mm("M83\nG1 X1 E5\nG1 E-0.8\nG1 E0.8\n", 1), [5.0]);
        let extra = sequence_mm("M83\nG1 X1 E5\nG1 E-0.8\nG1 E1\n", 1);
        assert!((extra[0] - 5.2).abs() < 1e-9, "{extra:?}");
        // A retraction made before the first tool select is the first filament's.
        assert_eq!(sequence_mm("M83\nG1 E-0.5\nT0\nG1 E10\n", 1), [9.5]);
    }

    #[test]
    fn absolute_and_relative_e_read_the_same() {
        let absolute = "M82\nG92 E0\nG1 X1 E10\nG1 X2 E12\nG1 E11\nG1 X3 E14\nG92 E0\nG1 E5\nG92\nG1 X4 E1\n";
        let relative = "M83\nG1 X1 E10\nG1 X2 E2\nG1 E-1\nG1 X3 E3\nG1 E5\nG1 X4 E1\n";
        assert_eq!(sequence_mm(absolute, 1), [20.0]);
        assert_eq!(sequence_mm(relative, 1), [20.0]);
        // Firmware starts absolute: with no M82 or M83 the first E is a position.
        assert_eq!(sequence_mm("G92 E0\nG1 E50\nG1 X1 E52\n", 1), [52.0]);
    }

    #[test]
    fn sequences_follow_the_tool_select() {
        // E before the first select is the first selected filament's; T1000 and TIMELAPSE are not selects.
        let text = "M83\nG1 E1\nT1\nG1 X1 E2\nT1000\nTIMELAPSE_TAKE_FRAME\nG1 X2 E3\n  T0 ; back\nG1 E4\n";
        assert_eq!(sequence_mm(text, 2), [4.0, 6.0]);
        // No select at all: the filament the print starts with.
        let mut s = SequenceE::default();
        s.feed(b"M83\nG1 X1 E2\n");
        assert_eq!(s.units(3, 2), [0, 0, 200_000]);
        // An end sequence starts after what the last layer left retracted, with the last layer's filament.
        let mut end = SequenceE::with_mode(false);
        end.feed(b";LAYER_CHANGE\nG1 X1 E3\nG1 E-0.8\n;@L 1.000 300000 1\n");
        end.restart();
        end.set_tool(1);
        end.feed(b"G1 E-1\nG1 E2.3\n");
        assert_eq!(end.units(2, 0), [0, 50_000]);
    }

    #[test]
    fn finalize_adds_the_sequences_and_converts_each_filament_with_its_own_diameter() {
        let mut cfg = PrintConfig::default();
        cfg.raw
            .insert("filament_diameter".into(), serde_json::json!([1.75, 2.85]));
        cfg.raw
            .insert("filament_density".into(), serde_json::json!([1.24, 1.24]));
        cfg.filament_density = vec![1.24, 1.24];
        let mut g = String::from("; header\n");
        g += &sequence_marker(&[50_000, 0]);
        g += ";LAYER_CHANGE\n;Z:0.2\nG1 X1 Y1 E1\n";
        g += &layer_marker(10.0, &[100_000, 100_000], &[1, 2]);
        g += &sequence_marker(&[0, 25_000]);
        g += &footer_marker(&cfg, 2, 1, GcodeFlavor::Marlin2);
        let out = String::from_utf8(finalize(g.as_bytes())).unwrap();
        assert!(!out.contains(";@"), "{out}");
        assert!(out.contains("; filament used [mm] = 1.50, 1.25\n"), "{out}");
        let area = |d: f64| std::f64::consts::PI * d * d / 4.0;
        let cm3 = format!(
            "; filament used [cm3] = {:.2}, {:.2}\n",
            1.5 * area(1.75) / 1000.0,
            1.25 * area(2.85) / 1000.0
        );
        assert!(out.contains(&cm3), "{cm3} in {out}");
        // A marker from before per-filament diameters (one number) still reads.
        let old = g.replace("diam=1.75,2.85", "diam=1.75");
        assert!(old.contains("diam=1.75 "), "{old}");
        let out = String::from_utf8(finalize(old.as_bytes())).unwrap();
        assert!(out.contains(&format!(
            "; filament used [cm3] = {:.2}, {:.2}\n",
            1.5 * area(1.75) / 1000.0,
            1.25 * area(1.75) / 1000.0
        )));
    }

    #[test]
    fn time_reads_like_a_slicer_footer() {
        assert_eq!(format_time(709.0), "11m 49s");
        assert_eq!(format_time(1.0), "1s");
        assert_eq!(format_time(3723.0), "1h 2m 3s");
        assert_eq!(format_time(90_061.0), "1d 1h 1m 1s");
    }

    #[test]
    fn finalize_writes_progress_and_totals_and_drops_the_markers() {
        let cfg = PrintConfig::default();
        let mut g = String::from("; header\nG28\n");
        for i in 0..3 {
            let _ = write!(g, ";LAYER_CHANGE\n;Z:{}\nG1 X1 Y1 E1\n", i + 1);
            g += &layer_marker(120.0, &[100_000], &[1]);
        }
        g += "M104 S0\n";
        g += &footer_marker(&cfg, 1, 3, GcodeFlavor::Marlin2);
        let out = String::from_utf8(finalize(g.as_bytes())).unwrap();
        assert!(!out.contains(";@"), "{out}");
        assert!(out.contains("M73 P0 R6\n;LAYER_CHANGE"));
        assert!(out.contains("M73 P33 R4\n") && out.contains("M73 P66 R2\n"));
        assert!(out.contains("M104 S0\nM73 P100 R0\n; filament used [mm] = 3.00\n"));
        assert!(out.contains("; total layers count = 3\n; estimated printing time (normal mode) = 6m 0s\n"));
        assert!(
            out.ends_with("first layer printing time (normal mode) = 2m 0s\n"),
            "{out}"
        );
        assert_eq!(finalize(b"G28\n"), b"G28\n");
    }

    #[test]
    fn the_finished_file_is_the_same_however_much_is_looked_through_at_a_time() {
        let mut body = String::from(
            "; header\n;@P\nG28\nM106 S20\nG1 X5 F3000\n;_GP_ESTIMATED_PRINTING_TIME_PLACEHOLDER\n",
        );
        for i in 0..12 {
            let _ = write!(
                body,
                ";LAYER_CHANGE\n;Z:{i}\nM106 S{} ;@N\n;TYPE:Outer wall\n",
                40 + i / 4
            );
            for k in 0..30 {
                let _ = writeln!(body, "G1 X{} Y{k} E.5 F{}", k * 7 % 50, 600 + 40 * i);
            }
            body += match i % 6 {
                0 => "T1\nM106 S255\nG0 X3 Y3\nM106 S0\n",
                1 => "G1 X9 ;_GP_PRINT_TIME_SEC_PLACEHOLDER\nM117 _GP_USED_FILAMENT_LENGTH_PLACEHOLDER\n",
                2 => "\n;@P\nG2 X9 Y9 I2 J2 E1\r\nG3 X1 Y1 I2 J2 E1\n",
                3 => "M600\nG1 Z4\n\n g1 x4\nG1\n",
                4 => "G4 S70\nM106 P1 S30\nG0 X8 Y8\nG0 X9 Y9 ;@N\nG0 X1 Y1\n",
                _ => "T0\n;WIPE_START\nG1 X2 E-.2\n;WIPE_END\n",
            };
            body += &layer_marker(20.0, &[100_000, 50_000], &[1, 2]);
        }
        body += "M104 S0\n";
        let cfg = PrintConfig::default();
        for flavor in [GcodeFlavor::Marlin2, GcodeFlavor::Klipper] {
            for marks in ["m73=1", "m73=0", "m73=1 blocks=1", "m73=1 ecarry=1"] {
                let text = body.clone() + &footer_marker(&cfg, 2, 12, flavor).replace("m73=1", marks);
                for text in [text.as_str(), text.trim_end()] {
                    for cfg in [None, Some(&cfg)] {
                        let all = finalize_in_chunks(text.as_bytes(), None, cfg, 0);
                        assert!(all.0.len() > 5000);
                        for size in [1, 40, 333, 2000, SCAN] {
                            let some = finalize_in_chunks(text.as_bytes(), None, cfg, size);
                            assert!(some == all, "{flavor:?} {marks} {size}");
                        }
                    }
                }
            }
        }
        // every line is read with 0, and few of the moves otherwise
        let lines = lines_to_read(body.as_bytes(), 0, |_| None).len();
        assert_eq!(lines, body.split('\n').count());
        assert!(lines_to_read(body.as_bytes(), SCAN, |_| None).len() < lines / 2);
    }

    #[test]
    fn m73_on_every_flavor_unless_disabled() {
        let mut cfg = PrintConfig::default();
        assert!(footer_marker(&cfg, 1, 1, GcodeFlavor::Klipper).contains("m73=1"));
        assert!(footer_marker(&cfg, 1, 1, GcodeFlavor::RepRapFirmware).contains("m73=1"));
        cfg.raw.insert("disable_m73".into(), serde_json::json!(true));
        assert!(footer_marker(&cfg, 1, 1, GcodeFlavor::Marlin2).contains("m73=0"));
    }

    #[test]
    fn machine_limits_are_written_only_when_asked_on_marlin() {
        let mut cfg = PrintConfig::default();
        for (k, v) in [
            ("machine_max_acceleration_x", serde_json::json!(["1000", "1000"])),
            ("machine_max_acceleration_y", serde_json::json!(["1000", "1000"])),
            ("machine_max_acceleration_z", serde_json::json!(["500", "200"])),
            ("machine_max_acceleration_e", serde_json::json!(["5000", "5000"])),
            ("machine_max_speed_x", serde_json::json!(["500", "200"])),
            ("machine_max_speed_y", serde_json::json!(["500", "200"])),
            ("machine_max_speed_z", serde_json::json!(["12", "12"])),
            ("machine_max_speed_e", serde_json::json!(["120", "120"])),
            (
                "machine_max_acceleration_extruding",
                serde_json::json!(["10000", "10000"]),
            ),
            (
                "machine_max_acceleration_retracting",
                serde_json::json!(["1500", "1500"]),
            ),
            (
                "machine_max_acceleration_travel",
                serde_json::json!(["10000", "10000"]),
            ),
            ("machine_max_jerk_x", serde_json::json!(["10", "10"])),
            ("machine_max_jerk_y", serde_json::json!(["10", "10"])),
            ("machine_max_jerk_z", serde_json::json!(["0.2", "0.4"])),
            ("machine_max_jerk_e", serde_json::json!(["2.5", "2.5"])),
            ("machine_max_junction_deviation", serde_json::json!(["0.01"])),
        ] {
            cfg.raw.insert(k.into(), v);
        }
        // Orca's `emit_machine_limits_to_gcode` is on by default; off, nothing is written.
        let marlin2 = "M201 X1000 Y1000 Z500 E5000\nM203 X500 Y500 Z12 E120\nM204 P10000 R1500 T10000 ; sets acceleration (P, T) and retract acceleration (R), mm/sec^2\nM205 X10.00 Y10.00 Z0.20 E2.50 ; sets the jerk limits, mm/sec\nM205 J0.010\n";
        assert_eq!(machine_limits_lines(&cfg, GcodeFlavor::Marlin2), marlin2);
        cfg.raw
            .insert("emit_machine_limits_to_gcode".into(), serde_json::json!("0"));
        assert_eq!(machine_limits_lines(&cfg, GcodeFlavor::Marlin2), "");
        cfg.raw
            .insert("emit_machine_limits_to_gcode".into(), serde_json::json!("1"));
        assert_eq!(machine_limits_lines(&cfg, GcodeFlavor::Marlin2), marlin2);
        assert_eq!(machine_limits_lines(&cfg, GcodeFlavor::Klipper), "");
        // Marlin before 2 uses the extruding acceleration for travel and has no junction deviation line.
        assert_eq!(
            machine_limits_lines(&cfg, GcodeFlavor::Marlin),
            "M201 X1000 Y1000 Z500 E5000\nM203 X500 Y500 Z12 E120\nM204 P10000 R1500 T10000\nM205 X10.00 Y10.00 Z0.20 E2.50 ; sets the jerk limits, mm/sec\n"
        );
        // RepRapFirmware counts speeds and jerk per minute.
        assert_eq!(
            machine_limits_lines(&cfg, GcodeFlavor::RepRapFirmware),
            "M201 X1000 Y1000 Z500 E5000\nM203 X30000 Y30000 Z720 E7200\nM204 P10000 T10000 ; sets acceleration (P, T), mm/sec^2\nM566 X600.00 Y600.00 Z12.00 E150.00 ; sets the jerk limits, mm/min\n"
        );
    }

    #[test]
    #[allow(clippy::unreadable_literal, reason = "the values are printf cases")]
    fn fmt_g_matches_printf() {
        for (v, want) in [
            (118.0, "118"),
            (138.6734, "138.673"),
            (160.8516, "160.852"),
            (0.5, "0.5"),
            (83.78521, "83.7852"),
            (-3.25, "-3.25"),
            (1234567.0, "1.23457e+06"),
            (0.000012345, "1.2345e-05"),
            (100000.0, "100000"),
        ] {
            assert_eq!(fmt_g(v), want, "{v}");
        }
    }

    #[test]
    fn hull_of_a_square_with_interior_points() {
        let h = convex_hull(vec![
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 10.0],
            [5.0, 5.0],
            [5.0, 0.0],
        ]);
        assert_eq!(h.len(), 4);
        assert!((area(&h) - 100.0).abs() < 1e-9);
    }

    #[test]
    fn hull_keeps_only_its_corners() {
        let mut pts = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        pts.extend((0..1000).map(|i| [1.0 + f64::from(i % 8), 1.0 + f64::from(i / 125)]));
        let h = convex_hull(pts);
        assert_eq!(h, vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]);
        assert_eq!(h.capacity(), h.len());
    }

    #[test]
    fn a_large_point_set_sorts_as_the_shared_sort_does() {
        // repeated points, 0 and -0 on both axes and both signs, more than the parallel sort takes
        let mut seed = 7u64;
        let mut next = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            seed >> 33
        };
        let pts: Vec<[f64; 2]> = (0..120_000)
            .map(|_| {
                let v = |r: u64| match r % 7 {
                    0 => 0.0,
                    1 => -0.0,
                    _ => (f64::from(u32::try_from(r % 2001).unwrap_or(0)) - 1000.0) / 8.0,
                };
                [v(next()), v(next())]
            })
            .collect();
        let mut want = pts.clone();
        crate::sorting::sort_by(&mut want, |a, b| {
            a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)
        });
        let got = sort_points(pts);
        let bits = |v: &[[f64; 2]]| v.iter().map(|p| p.map(f64::to_bits)).collect::<Vec<_>>();
        assert_eq!(bits(&got), bits(&want));
    }

    fn square(name: &str, x: f64, y: f64) -> ObjectFootprint {
        ObjectFootprint {
            id: name.into(),
            name: name.into(),
            hull: vec![[x, y], [x + 20.0, y], [x + 20.0, y + 20.0], [x, y + 20.0]],
            center: [x + 10.0, y + 10.0],
        }
    }

    #[test]
    fn paths_map_to_their_object_and_brim_to_none() {
        let objs = [square("a b.stl", 0.0, 0.0), square("c.stl", 40.0, 0.0)];
        let mut cfg = PrintConfig::default();
        cfg.raw.insert("exclude_object".into(), serde_json::json!(true));
        let l = Labels::new(&objs, &cfg, GcodeFlavor::Klipper).unwrap();
        let path = |feature: Feature, owner: u16| crate::output::PathInfo {
            tower_wipe: false,
            tower_hop: false,
            slow_span: false,
            start: 0,
            end: 2,
            tool: 1,
            feature,
            speed_mm_s: 50.0,
            width_mm: 0.42,
            flow: 1.0,
            dz: 0.0,
            overhang_fan: false,
            owner,
        };
        assert_eq!(l.owner_of(&path(Feature::OuterWall, 0)), Some(0));
        assert_eq!(l.owner_of(&path(Feature::SparseInfill, 1)), Some(1));
        assert_eq!(l.owner_of(&path(Feature::Brim, 0)), None);
        assert_eq!(
            l.owner_of(&path(Feature::OuterWall, crate::preview::OBJECT_NONE)),
            None
        );
        assert_eq!(l.owner_of(&path(Feature::Support, 0)), Some(0));
        assert_eq!(l.owner_of(&path(Feature::OuterWall, 7)), None);
        let h = l.header();
        assert!(h.starts_with("EXCLUDE_OBJECT_DEFINE NAME=a_b.stl_id_0_copy_0 CENTER=10,10 POLYGON=[[0,0],[20,0],[20,20],[0,20],[0,0]]"), "{h}");
        assert_eq!(
            l.fw_start(1).as_deref(),
            Some("EXCLUDE_OBJECT_START NAME=c.stl_id_1_copy_0\n")
        );
    }

    #[test]
    fn bambu_uses_m624_with_a_base64_mask() {
        let objs = [square("a.stl", 0.0, 0.0), square("b.stl", 40.0, 0.0)];
        let mut cfg = PrintConfig::default();
        let l = Labels::new(&objs, &cfg, GcodeFlavor::Bambu).unwrap();
        assert_eq!(l.header(), "");
        assert_eq!(l.id_list().as_deref(), Some("; model label id: 1,2\n"));
        // Label ids count from 1; the mask has the bit of the object's place in the id list.
        assert_eq!(
            l.fw_start(0).as_deref(),
            Some("; start printing object, unique label id: 1\nM624 AQAAAAAAAAA=\n")
        );
        assert_eq!(
            l.fw_start(1).as_deref(),
            Some("; start printing object, unique label id: 2\nM624 AgAAAAAAAAA=\n")
        );
        assert_eq!(
            l.fw_end(1).as_deref(),
            Some("; stop printing object, unique label id: 2\nM625\n")
        );
        // A Bambu Lab preset says marlin; the printer model decides, and `exclude_object` is not needed.
        cfg.raw
            .insert("printer_model".into(), serde_json::json!("Bambu Lab X1 Carbon"));
        let m = Labels::new(&objs, &cfg, GcodeFlavor::Marlin).unwrap();
        assert_eq!(m.header(), "");
        assert_eq!(
            m.fw_end(0).as_deref(),
            Some("; stop printing object, unique label id: 1\nM625\n")
        );
        assert_eq!(m.comment_start(0), None);
        // The timelapse block of a layer carries the mask of the layer's objects.
        let both: std::collections::BTreeSet<usize> = [0, 1].into_iter().collect();
        assert_eq!(
            m.layer_wrap(4, &both),
            Some((
                "; object ids of layer 5 start: 1,2\nM624 AwAAAAAAAAA=\n".to_owned(),
                "; object ids of this layer5 end: 1,2\nM625\n".to_owned()
            ))
        );
        assert_eq!(m.layer_wrap(4, &std::collections::BTreeSet::new()), None);
        // More objects than the mask holds: no firmware labels.
        let many: Vec<ObjectFootprint> = (0..65).map(|i| square("p", f64::from(i) * 30.0, 0.0)).collect();
        assert!(Labels::new(&many, &cfg, GcodeFlavor::Marlin).is_none());
        // Another printer with marlin gets none unless asked.
        let plain = PrintConfig::default();
        assert!(Labels::new(&objs, &plain, GcodeFlavor::Marlin).is_none());
    }

    #[test]
    fn marlin_uses_m486_and_no_labels_when_off() {
        let objs = [square("a.stl", 0.0, 0.0)];
        let mut cfg = PrintConfig::default();
        assert!(Labels::new(&objs, &cfg, GcodeFlavor::Marlin2).is_none());
        cfg.raw.insert("exclude_object".into(), serde_json::json!("1"));
        let l = Labels::new(&objs, &cfg, GcodeFlavor::Marlin2).unwrap();
        assert_eq!(l.header(), "M486 S0\nM486 Aa.stl_id_0_copy_0\nM486 S-1\n");
        assert_eq!(l.fw_start(0).as_deref(), Some("M486 S0\n"));
        assert_eq!(l.fw_end(0).as_deref(), Some("M486 S-1\n"));
        // RepRapFirmware names the object on the start line.
        let rrf = Labels::new(&objs, &cfg, GcodeFlavor::RepRapFirmware).unwrap();
        assert_eq!(rrf.header(), "M486 S0 A\"a.stl_id_0_copy_0\"\nM486 S-1\n");
        assert_eq!(rrf.fw_start(0).as_deref(), Some("M486 S0\n"));
        assert!(Labels::new(&objs, &cfg, GcodeFlavor::Smoothie).is_none());
    }

    #[test]
    fn a_layer_fan_line_repeating_the_part_fan_is_dropped_past_other_fans() {
        let part = |g: &[u8]| {
            // A layer marker makes the file one to finish.
            String::from_utf8(finalize(&[b";@L 1 0\n", g].concat()))
                .unwrap()
                .lines()
                .filter(|l| l.starts_with("M106 S"))
                .count()
        };
        // An auxiliary or chamber fan line between two equal part fan lines does not make the second one new.
        assert_eq!(
            part(b"M106 S255 ;@N\nG1 X1 E1\nM106 P2 S178\nG1 X2 E1\nM106 S255 ;@N\nG1 X3 E1\n"),
            1
        );
        assert_eq!(
            part(b"M106 S255 ;@N\nM106 P3 S50\nG1 X2 E1\nM106 S255 ;@N\nG1 X3 E1\n"),
            1
        );
        // A part fan change between them, or a pause, keeps the line.
        assert_eq!(
            part(b"M106 S255 ;@N\nM106 S100\nG1 X2 E1\nM106 S255 ;@N\nG1 X3 E1\n"),
            3
        );
        assert_eq!(
            part(b"M106 S255 ;@N\nM600\nG1 X2 E1\nM106 S255 ;@N\nG1 X3 E1\n"),
            2
        );
        // From a tool change to the next layer fan line every fan's command counts, as before: a chamber fan line
        // after the restore keeps the next layer fan line, the restore alone does not.
        let change =
            b"M106 S186 ;@N\nM620 S1A\nM106 P1 S0\nT1\nM106 S186\nM106 P3 S200\nG1 X2 E1\nM106 S186 ;@N\n";
        assert_eq!(part(change), 3);
        assert_eq!(
            part(b"M106 S186 ;@N\nT1\nM106 S186\nG1 X2 E1\nM106 S186 ;@N\nG1 X3 E1\n"),
            2
        );
    }

    #[test]
    fn m106_p1_is_the_part_fan_on_a_bambu_lab_printer_only() {
        let set = |line: &[u8], bambu: bool| match fan_change(line, bambu) {
            Some(FanChange::Set(v)) => Some(String::from_utf8(v).unwrap()),
            _ => None,
        };
        assert_eq!(set(b"M106 P1 S255", true).as_deref(), Some("M106 S255"));
        assert_eq!(set(b"M106 P1 S255", false), None);
        assert_eq!(set(b"M106 P0 S80", false).as_deref(), Some("M106 S80"));
        assert!(matches!(
            fan_change(b"M106 P2 S178", true),
            Some(FanChange::Other)
        ));
        assert!(matches!(fan_change(b"M107 P3", false), Some(FanChange::Other)));
        assert!(matches!(fan_change(b"T1", false), Some(FanChange::ToolChange)));
        assert!(matches!(
            fan_change(b"M620 S1A", true),
            Some(FanChange::ToolChange)
        ));
        assert!(fan_change(b"M620 S255", true).is_none());
        assert!(fan_change(b"TIMELAPSE_TAKE_FRAME", false).is_none());
    }
}
