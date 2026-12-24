// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! A layer's time as Orca's cooling buffer measures it on the layer's G-code
//! (`CoolingBuffer::parse_layer_gcode`), which decides the cooling slowdown and the fan.
//!
//! Each `G0` to `G3` move takes its length (XYZ, an arc along the arc, or the extruder's travel when only E
//! moves) over its feed rate, with no acceleration, and each `G4` its wait. Moves before the layer's first
//! extrusion do not count: the layer change and the travel to the first path belong to no layer.
//! Everything after it does, the travels, retractions, wipes and custom G-code inside the layer (a timelapse
//! shot on a bed slinger) included.

use crate::fm::Fm as _;

/// [`layer_time_from`] of a layer that moves to its start.
#[cfg(test)]
pub(crate) fn layer_time(text: &[u8]) -> f64 {
    layer_time_from(text, None, None)
}

/// [`written_time`] of a layer with relative extruder distances.
#[cfg(test)]
pub(crate) fn layer_time_from(text: &[u8], start: Option<[f64; 3]>, begin: Option<usize>) -> f64 {
    written_time(text, false, start, begin)
}

/// Seconds the cooling buffer gives the layer whose G-code is `text`, written with absolute extruder distances when
/// `absolute_e` (the mode line is in the file's start, not in the layer). `start` (X, Y and Z, mm) is where the
/// writer has the nozzle when the layer begins, when it knows: a layer that goes on from where the layer below
/// ended (a spiral vase layer, or a loop that starts on the last one's end) writes no move to its start, and
/// without it the first extrusion of such a layer would run from the origin. The time counts from the first
/// extrusion, or from byte `begin` of `text` when that comes first (a tool change ahead of the first extrusion: the
/// change, its purge and the travel after it are part of the layer).
pub(crate) fn written_time(
    text: &[u8],
    absolute_e: bool,
    start: Option<[f64; 3]>,
    begin: Option<usize>,
) -> f64 {
    let mut at = [0.0f64; 4];
    if let Some([x, y, z]) = start {
        at = [x, y, z, 0.0];
    }
    let mut feed = 0.0;
    let mut relative = false;
    let mut relative_e = !absolute_e;
    let mut started = false;
    let mut t = 0.0;
    let mut offset = 0usize;
    for line in text.split(|&b| b == b'\n') {
        if begin.is_some_and(|b| offset >= b) {
            started = true;
        }
        offset += line.len() + 1;
        let line = line.split(|&b| b == b';').next().unwrap_or(&[]);
        let Ok(line) = std::str::from_utf8(line) else {
            continue;
        };
        let mut words = line.split_ascii_whitespace();
        let value = |w: &str| w.get(1..).and_then(|v| v.parse::<f64>().ok());
        let cmd = words.next();
        match cmd {
            Some("G90") => relative = false,
            Some("G91") => relative = true,
            Some("M82") => relative_e = false,
            Some("M83") => relative_e = true,
            Some("G92") => {
                for w in words {
                    if let (Some("E" | "e"), Some(v)) = (w.get(..1), value(w)) {
                        at[3] = v;
                    }
                }
            }
            Some("G4") if started => {
                for w in words {
                    match (w.get(..1), value(w)) {
                        (Some("S" | "s"), Some(v)) => t += v,
                        (Some("P" | "p"), Some(v)) => t += v / 1000.0,
                        _ => {}
                    }
                }
            }
            Some(g @ ("G0" | "G1" | "G2" | "G3")) => {
                let mut to = at;
                // G91 makes E relative too, whatever the extruder mode.
                let e_distance = relative_e || relative;
                if e_distance {
                    to[3] = 0.0;
                }
                let (mut i, mut j) = (0.0, 0.0);
                let mut xy = false;
                for w in words {
                    let Some(v) = value(w) else { continue };
                    let axis = match w.get(..1) {
                        Some("X" | "x") => 0,
                        Some("Y" | "y") => 1,
                        Some("Z" | "z") => 2,
                        Some("E" | "e") => 3,
                        Some("F" | "f") => {
                            if v > 0.0 {
                                feed = v / 60.0;
                            }
                            continue;
                        }
                        Some("I" | "i") => {
                            i = v;
                            continue;
                        }
                        Some("J" | "j") => {
                            j = v;
                            continue;
                        }
                        _ => continue,
                    };
                    xy |= axis < 2;
                    // E is a distance in relative mode and a position otherwise; X, Y and Z follow G90 and G91.
                    let shift = if axis < 3 && relative {
                        at.get(axis).copied().unwrap_or(0.0)
                    } else {
                        0.0
                    };
                    if let Some(slot) = to.get_mut(axis) {
                        *slot = shift + v;
                    }
                }
                let de = if e_distance { to[3] } else { to[3] - at[3] };
                let dz = to[2] - at[2];
                let dxy = if g == "G2" || g == "G3" {
                    arc_length([at[0], at[1]], [to[0], to[1]], [at[0] + i, at[1] + j], g == "G3")
                } else {
                    (to[0] - at[0]).m_hypot(to[1] - at[1])
                };
                if !started && de > 0.0 && xy && dxy > 0.0 {
                    started = true;
                }
                let len = dxy.m_hypot(dz);
                let len = if len > 0.0 { len } else { de.abs() };
                if started && feed > 0.0 {
                    t += len / feed;
                }
                if e_distance {
                    to[3] = at[3] + de;
                }
                at = to;
            }
            _ => {}
        }
    }
    t
}

/// Whether the layer whose G-code is `text` moves in X or Y before its first extrusion, so the time of that
/// extrusion does not depend on where the layer is taken to start.
pub(crate) fn moves_before_first_extrusion(text: &[u8]) -> bool {
    let mut relative_e = true;
    let mut e_at = 0.0;
    for line in text.split(|&b| b == b'\n') {
        let line = line.split(|&b| b == b';').next().unwrap_or(&[]);
        let Ok(line) = std::str::from_utf8(line) else {
            continue;
        };
        let mut words = line.split_ascii_whitespace();
        let value = |w: &str| w.get(1..).and_then(|v| v.parse::<f64>().ok());
        match words.next() {
            Some("M82") => relative_e = false,
            Some("M83") => relative_e = true,
            Some("G92") => {
                for w in words {
                    if let (Some("E" | "e"), Some(v)) = (w.get(..1), value(w)) {
                        e_at = v;
                    }
                }
            }
            Some("G0" | "G1" | "G2" | "G3") => {
                let (mut xy, mut e) = (false, None);
                for w in words {
                    match w.get(..1) {
                        Some("X" | "Y" | "x" | "y") => xy = true,
                        Some("E" | "e") => e = value(w),
                        _ => {}
                    }
                }
                let extrudes = match e {
                    Some(v) if relative_e => v > 0.0,
                    Some(v) => v > e_at,
                    None => false,
                };
                if let Some(v) = e
                    && !relative_e
                {
                    e_at = v;
                }
                if xy {
                    return !extrudes;
                }
            }
            _ => {}
        }
    }
    true
}

/// The length of the arc from `a` to `b` around `c`, counterclockwise when `ccw`; a full circle when they
/// meet.
fn arc_length(a: [f64; 2], b: [f64; 2], c: [f64; 2], ccw: bool) -> f64 {
    let r = (a[0] - c[0]).m_hypot(a[1] - c[1]);
    let start = (a[1] - c[1]).m_atan2(a[0] - c[0]);
    let end = (b[1] - c[1]).m_atan2(b[0] - c[0]);
    let tau = std::f64::consts::TAU;
    let mut sweep = if ccw { end - start } else { start - end };
    sweep = sweep.rem_euclid(tau);
    if sweep < 1e-9 {
        sweep = tau;
    }
    r * sweep
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_from_the_first_extrusion() {
        // The layer change, the travel and the unretract before the first extrusion do not count.
        let g = "G1 Z0.4 F600\nG0 X10 Y0 F6000\nG1 E0.8 F1800\nG1 F600\nG1 X20 Y0 E0.5\n\
                 G1 E-0.8 F1800\nG0 X20 Y30 F6000\nG4 P500\nG2 X20 Y50 I0 J10 F600 E1\n";
        let t = layer_time(g.as_bytes());
        let half_circle = std::f64::consts::PI * 10.0;
        let want = 10.0 / 10.0 + 0.8 / 30.0 + 30.0 / 100.0 + 0.5 + half_circle / 10.0;
        assert!((t - want).abs() < 1e-9, "{t} {want}");
    }

    #[test]
    fn absolute_distances_take_the_time_relative_ones_do() {
        let g = "G0 X10 Y0 F6000\nG1 X20 Y0 E5 F600\nG1 E-0.8 F1800\nG91\nG1 Z0.4 E0.2\nG90\nG0 X20 Y30 F6000\n\
                 G1 E0.6 F1800\nG1 X30 Y30 E5 F600\n";
        let a = "G92 E0\nG0 X10 Y0 F6000\nG1 X20 Y0 E5 F600\nG1 E4.2 F1800\nG91\nG1 Z0.4 E0.2\nG90\n\
                 G0 X20 Y30 F6000\nG1 E5 F1800\nG1 X30 Y30 E10 F600\n";
        let (relative, absolute) = (
            written_time(g.as_bytes(), false, None, None),
            written_time(a.as_bytes(), true, None, None),
        );
        assert!((relative - absolute).abs() < 1e-9, "{relative} {absolute}");
    }

    #[test]
    fn indented_lines_and_millisecond_waits_count() {
        // Orca's cooling timer skips indented G-code lines (the A1's clog detect block inside a layer) and reads a
        // `G4 P` wait as no time (spec-cooling.md section 2a). The printer runs both, so they count here: an intended
        // difference (on the A1 calibration cube's layer 3 we write S247 where Orca writes S252).
        let g = "G1 X10 Y0 E1 F600\n    G0 X10 Y20 F1200\n        G4 P500\nG4 S1\n";
        let t = layer_time(g.as_bytes());
        let want = 10.0 / 10.0 + 20.0 / 20.0 + 0.5 + 1.0;
        assert!((t - want).abs() < 1e-9, "{t} {want}");
    }

    #[test]
    fn a_tool_change_ahead_of_the_first_extrusion_counts_from_its_start() {
        // A layer that opens with a tool change: a purge with no X or Y, a travel, then the first extrusion.
        let change = "M620 S1A\nT1\nG1 E20 F600\nG0 X10 Y0 F6000\n";
        let g = format!("{change}G1 X20 Y0 E1 F600\n");
        // From the first extrusion only: the 10 mm line at 10 mm/s.
        assert!((layer_time(g.as_bytes()) - 1.0).abs() < 1e-9);
        // From the change: the 20 mm purge at 10 mm/s and the 10 mm travel at 100 mm/s as well.
        let t = layer_time_from(g.as_bytes(), None, Some(0));
        assert!((t - (2.0 + 0.1 + 1.0)).abs() < 1e-9, "{t}");
        // A change after the first extrusion is counted either way.
        let mid = format!("G0 X10 Y0 F6000\nG1 X20 Y0 E1 F600\n{change}");
        let at = mid.find("M620").unwrap();
        assert!((layer_time_from(mid.as_bytes(), None, Some(at)) - layer_time(mid.as_bytes())).abs() < 1e-9);
    }

    #[test]
    fn a_layer_that_starts_without_a_move_counts_from_its_start() {
        // A spiral vase layer: the nozzle is at the end of the layer below, and the G-code goes straight on.
        let g = "G1 Z0.6 F600\nG1 F1200\nG1 X20 Y10 Z0.7 E0.5\nG1 X20 Y20 Z0.8 E0.5\n";
        let t = layer_time_from(g.as_bytes(), Some([10.0, 10.0, 0.6]), None);
        let want = 2.0 * (10.0_f64 * 10.0 + 0.1 * 0.1).sqrt() / 20.0;
        assert!((t - want).abs() < 1e-9, "{t} {want}");
        // The same as a layer that travels there first.
        let travelled = format!("G0 X10 Y10 F6000\n{g}");
        assert!((layer_time(travelled.as_bytes()) - want).abs() < 1e-9);
        // Without the start the first extrusion runs from the origin: 22.4 mm where it is 10.
        assert!(layer_time(g.as_bytes()) > want + 0.5);
        assert!((layer_time_from(g.as_bytes(), None, None) - layer_time(g.as_bytes())).abs() < f64::EPSILON);
    }

    #[test]
    fn a_layer_with_no_extrusion_takes_no_time() {
        assert!(layer_time(b"G1 Z1 F600\nG0 X100 F6000\nG4 S2\n").abs() < f64::EPSILON);
    }

    #[test]
    fn tells_a_layer_that_extrudes_before_it_moves() {
        let nl = |s: &str| s.replace('|', "\n");
        // The retract, the layer change and the unretract are not moves to the start.
        let g = nl("G1 E-0.8 F1800|G1 Z0.6 F30000|G1 E0.8 F1800|G1 F12000|G1 X100.21 Y139.79 E1.241|");
        assert!(!moves_before_first_extrusion(g.as_bytes()));
        let g = nl("G1 E-0.8 F1800|G1 Z0.6|G0 X100 Y140 F30000|G1 E0.8|G1 X100.21 Y139.79 E1.241|");
        assert!(moves_before_first_extrusion(g.as_bytes()));
        // With absolute extrusion, a move whose E does not go past the last one is no extrusion.
        let g = nl("M82|G92 E0|G1 E-0.8|G1 X100 Y140 E-0.8 F30000|G1 E0|G1 X101 Y140 E0.05|");
        assert!(moves_before_first_extrusion(g.as_bytes()));
        let g = nl("M82|G92 E5|G1 X101 Y140 E5.05|");
        assert!(!moves_before_first_extrusion(g.as_bytes()));
    }
}
