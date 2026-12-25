// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! Preview extras: for every preview segment, the fan speed, nozzle temperature, G-code line, and
//! whether a retraction, a lift or a seam comes with it. They are read back from the G-code that was
//! written (so they always describe the file) and matched to the toolpaths by position, since
//! the toolpaths are what the preview draws.
//!
//! The extras are appended to the SXPV buffer behind the `extras` flag; see `preview.rs`.

use crate::config::{GcodeFlavor, PrintConfig};
use crate::geom::Point;
use crate::output::{Feature, LayerPaths, SliceOutput};

/// Bits in [`SegExtra::flags`].
pub const FLAG_RETRACT: u8 = 1;
pub const FLAG_LIFT: u8 = 2;
pub const FLAG_SEAM: u8 = 4;
pub const FLAG_PATH_START: u8 = 8;

/// What goes with one preview segment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SegExtra {
    /// Part cooling fan, 0 to 255.
    pub fan: u8,
    pub flags: u8,
    pub temp_c: u16,
    /// G-code line: an offset from the layer's `;LAYER_CHANGE` line until [`finish`] makes it absolute. 0 when
    /// the path's moves were not found in the layer's G-code (offset 0 is the marker itself).
    pub line: u32,
}

/// Extras of one layer: one per segment, and a flag byte per travel.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LayerExtras {
    pub segs: Vec<SegExtra>,
    pub travels: Vec<u8>,
    /// False when the G-code of the layer could not be matched to its paths.
    pub matched: bool,
}

struct Move {
    line: u32,
    end: (f64, f64),
    /// A retraction and a lift came since the previous extruding move.
    retract: bool,
    lift: bool,
    /// Fan speed when the move runs.
    fan: u8,
}

fn word<'a>(words: &[&'a str], letter: char) -> Option<&'a str> {
    words.iter().find_map(|w| w.strip_prefix(letter))
}

/// The speed a line of G-code sets the part fan to, 0 to 255; None when it does not work the part fan.
fn part_fan(line: &str, flavor: GcodeFlavor) -> Option<u8> {
    let text = line.split(';').next().unwrap_or("");
    if !crate::fanlead::part_fan(text, flavor) {
        return None;
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    let speed = match flavor {
        GcodeFlavor::Mach3 | GcodeFlavor::Machinekit => 'P',
        _ => 'S',
    };
    Some(match words.first() {
        Some(&"M107" | &"M127") => 0,
        _ => word(&words, speed)
            .and_then(|v| v.parse::<f64>().ok())
            .map_or(255, |v| {
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a fan value is 0 to 255"
                )]
                {
                    v.clamp(0.0, 255.0).round() as u8
                }
            }),
    })
}

/// [`moves_from`] of a layer that starts with the fan off.
#[cfg(test)]
fn moves(layer: &str, z: f64) -> Vec<Move> {
    moves_from(layer, z, GcodeFlavor::Marlin2, 0, false)
}

/// The extruding moves of a layer in order, each with what happened since the one before. `fan` is the part fan's
/// speed where the layer starts, and `absolute_e` says that it is written with absolute extruder distances (the mode
/// line is in the file's start, not in the layer).
fn moves_from(layer: &str, z: f64, flavor: GcodeFlavor, mut fan: u8, absolute_e: bool) -> Vec<Move> {
    let mut out: Vec<Move> = Vec::new();
    let (mut e_last, mut relative) = (0.0f64, !absolute_e);
    // G91 makes E relative too, whatever the extruder mode.
    let mut all_relative = false;
    let (mut retract, mut lift) = (false, false);
    for (line_no, raw) in layer.lines().enumerate() {
        let text = raw.split(';').next().unwrap_or("").trim();
        if text.is_empty() {
            continue;
        }
        if let Some(v) = part_fan(text, flavor) {
            fan = v;
            continue;
        }
        let words: Vec<&str> = text.split_whitespace().collect();
        let Some(&cmd) = words.first() else { continue };
        let args = words.get(1..).unwrap_or(&[]);
        let line = u32::try_from(line_no).unwrap_or(u32::MAX);
        match cmd {
            "G90" => all_relative = false,
            "G91" => all_relative = true,
            "M82" => relative = false,
            "M83" => relative = true,
            "G92" => {
                if let Some(e) = word(args, 'E').and_then(|v| v.parse().ok()) {
                    e_last = e;
                }
            }
            "G0" | "G1" | "G2" | "G3" => {
                let e = word(args, 'E').and_then(|v| v.parse::<f64>().ok());
                let x = word(args, 'X').and_then(|v| v.parse::<f64>().ok());
                let y = word(args, 'Y').and_then(|v| v.parse::<f64>().ok());
                let de = e.map(|v| if relative || all_relative { v } else { v - e_last });
                e_last += de.unwrap_or(0.0);
                if de.is_some_and(|d| d > 1e-9)
                    && let (Some(x), Some(y)) = (x, y)
                {
                    out.push(Move {
                        line,
                        end: (x, y),
                        retract,
                        lift,
                        fan,
                    });
                    retract = false;
                    lift = false;
                } else {
                    if de.is_some_and(|d| d < -1e-9) {
                        retract = true;
                    }
                    if let Some(zz) = word(args, 'Z').and_then(|v| v.parse::<f64>().ok())
                        && zz > z + 1e-6
                    {
                        lift = true;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Whether the toolpath point `p` is the G-code move end `end`, which the writer moved by the nozzle offset `off`
/// (`griffin::shifted`).
fn near(p: Point, off: Point, end: (f64, f64)) -> bool {
    let (x, y) = (
        f64::from(p.x - off.x) / crate::geom::SCALE,
        f64::from(p.y - off.y) / crate::geom::SCALE,
    );
    (x - end.0).abs() < 0.0025 && (y - end.1).abs() < 0.0025
}

/// Extras for the layers of `out`, read from the G-code text `gcode` of those layers (from the first
/// `;LAYER_CHANGE` on). Layers below `first_emitted` have no G-code (a resume) and get none.
pub fn parse(out: &SliceOutput, base: &PrintConfig, first_emitted: u32, gcode: &str) -> Vec<LayerExtras> {
    // On most flavors a layer's fan line comes before its marker, so each layer starts with the fan as the text before
    // its marker left it.
    let mut fan = 0u8;
    let mut before = "";
    let mut texts = gcode.split(";LAYER_CHANGE").map(|text| {
        let last = before.lines().rev().find_map(|l| part_fan(l, base.gcode_flavor));
        fan = last.unwrap_or(fan);
        before = text;
        (text, fan)
    });
    texts.next();
    // Each layer's text is found in order, then the layers are read in parallel.
    let pairs: Vec<(&LayerPaths, Option<(&str, u8)>)> = out
        .layers
        .iter()
        .map(|l| {
            (
                l,
                if l.index < first_emitted {
                    None
                } else {
                    texts.next()
                },
            )
        })
        .collect();
    crate::par::map(&pairs, |&(l, text)| match text {
        Some((text, fan)) => layer_extras(l, out, base, text, fan),
        None => blank(l),
    })
}

fn blank(l: &LayerPaths) -> LayerExtras {
    let segs: usize = l
        .paths
        .iter()
        .map(|p| (p.end - p.start).saturating_sub(1) as usize)
        .sum();
    LayerExtras {
        segs: vec![SegExtra::default(); segs],
        travels: vec![0; l.paths.len().saturating_sub(1)],
        matched: false,
    }
}

fn layer_extras(l: &LayerPaths, out: &SliceOutput, base: &PrintConfig, text: &str, fan: u8) -> LayerExtras {
    let c = out.config_at(base, l.cfg);
    let found = moves_from(
        text,
        f64::from(l.z),
        base.gcode_flavor,
        fan,
        crate::gcode::absolute_e_mode(c),
    );
    let mut res = LayerExtras::default();
    let mut at = 0usize; // next move to place
    let mut matched_paths = 0usize;
    let layer_slot = crate::griffin::layer_slot(l);
    for (index, path) in l.paths.iter().enumerate() {
        let pts = l.path_points(path);
        let slot = path.tool.max(1);
        let off = crate::griffin::offset(
            c,
            crate::griffin::path_slot(c, c.gcode_flavor, layer_slot, path.tool),
        );
        let list = if l.index == 0 && !c.nozzle_temperature_initial_layer.is_empty() {
            &c.nozzle_temperature_initial_layer
        } else {
            &c.nozzle_temperature
        };
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "temperatures are small"
        )]
        let temp = PrintConfig::per_slot(list, slot, 220.0)
            .round()
            .clamp(0.0, 65535.0) as u16;
        let segs = pts.len().saturating_sub(1);
        // Walk the moves along the path: each one ends on a later point than the one before.
        let mut lines: Vec<Option<u32>> = vec![None; segs];
        let (mut first, mut j) = (None::<usize>, 0usize);
        let mut scan = at;
        while j < segs {
            // The first move of a path may come a few moves later than expected (arcs are not followed).
            let reach = if first.is_none() { 6 } else { 1 };
            let hit = (scan..scan + reach).find_map(|s| {
                let m = found.get(s)?;
                (j + 1..pts.len())
                    .find(|&k| pts.get(k).is_some_and(|p| near(*p, off, m.end)))
                    .map(|k| (s, k))
            });
            let Some((s, k)) = hit else { break };
            let Some(m) = found.get(s) else { break };
            first.get_or_insert(s);
            for slot in lines.get_mut(j..k).unwrap_or(&mut []) {
                *slot = Some(m.line);
            }
            j = k;
            scan = s + 1;
        }
        let closed = crate::gcode::is_loop(pts);
        let wall = matches!(
            path.feature,
            Feature::OuterWall | Feature::InnerWall | Feature::OverhangWall
        );
        let head = first.and_then(|k| found.get(k));
        let mut first_flags = FLAG_PATH_START;
        if head.is_some_and(|m| m.retract) {
            first_flags |= FLAG_RETRACT;
        }
        if head.is_some_and(|m| m.lift) {
            first_flags |= FLAG_LIFT;
        }
        if closed && wall {
            first_flags |= FLAG_SEAM;
        }
        if first.is_some() {
            matched_paths += 1;
            at = scan;
        }
        if index > 0 {
            res.travels.push(first_flags & (FLAG_RETRACT | FLAG_LIFT));
        }
        let fan = head.map_or(0, |m| m.fan);
        let mut last = 0;
        for (i, line) in lines.into_iter().enumerate() {
            last = line.unwrap_or(last);
            res.segs.push(SegExtra {
                fan,
                flags: if i == 0 { first_flags } else { 0 },
                temp_c: temp,
                line: if first.is_some() { last } else { 0 },
            });
        }
    }
    res.matched = matched_paths * 100 >= l.paths.len() * 95;
    if std::env::var("SX_EXTRAS_DEBUG").is_ok() && !res.matched {
        eprintln!(
            "layer {}: matched {matched_paths} of {} paths",
            l.index,
            l.paths.len()
        );
    }
    res
}

/// The comments that start a layer: `;LAYER_CHANGE`, or `; CHANGE_LAYER` in a finished Bambu Lab file
/// (orca's processor tag, written by `firmware::finalize`).
pub const LAYER_MARKS: [&str; 2] = [";LAYER_CHANGE", "; CHANGE_LAYER"];

/// True for a line that starts a layer, in either form.
pub fn is_layer_mark(line: impl AsRef<[u8]>) -> bool {
    let line = line.as_ref();
    LAYER_MARKS.iter().any(|m| line.starts_with(m.as_bytes()))
}

/// The layer marker `gcode` uses: `; CHANGE_LAYER` in a finished Bambu Lab file, `;LAYER_CHANGE` otherwise.
pub fn layer_mark(gcode: &str) -> &'static str {
    if gcode.starts_with(LAYER_MARKS[1]) || gcode.contains("\n; CHANGE_LAYER\n") {
        LAYER_MARKS[1]
    } else {
        LAYER_MARKS[0]
    }
}

/// The 1-based line of every layer marker in `gcode` ([`layer_mark`]), in order.
pub fn layer_lines(gcode: &str) -> Vec<u32> {
    let mark = layer_mark(gcode);
    let bytes = gcode.as_bytes();
    let mut marker_lines: Vec<u32> = Vec::new();
    if gcode.starts_with(mark) {
        marker_lines.push(1);
    }
    // Find the markers at line starts, counting the newlines between them in bulk.
    let (mut line, mut counted) = (1usize, 0usize);
    for (at, _) in gcode.match_indices(&format!("\n{mark}")) {
        #[allow(
            clippy::naive_bytecount,
            reason = "the compiler vectorizes this count; no crate for it"
        )]
        let between = bytes
            .get(counted..at)
            .map_or(0, |b| b.iter().filter(|&&c| c == b'\n').count());
        line += between + 1;
        counted = at + 1;
        marker_lines.push(u32::try_from(line).unwrap_or(u32::MAX));
    }
    marker_lines
}

/// The 1-based lines of the progress lines finalize writes after moves (`M73 P<n> R<n>`, as Orca's G-code
/// processor writes them), in order. Inside a layer they are lines its own G-code did not have, so a line
/// counted from the layer's marker skips them ([`file_line`]).
pub fn progress_lines(gcode: &str) -> Vec<u32> {
    let is_progress = |l: &str| {
        l.strip_prefix("M73 P")
            .and_then(|r| r.split_once(" R"))
            .is_some_and(|(p, r)| {
                !p.is_empty()
                    && !r.is_empty()
                    && p.bytes().all(|c| c.is_ascii_digit())
                    && r.bytes().all(|c| c.is_ascii_digit())
            })
    };
    gcode
        .lines()
        .enumerate()
        .filter(|(_, l)| is_progress(l))
        .filter_map(|(i, _)| u32::try_from(i + 1).ok())
        .collect()
}

/// The finished file's line `rel` lines after the layer marker on line `base`, not counting the progress
/// lines ([`progress_lines`]) in between.
pub fn file_line(base: u32, rel: u32, progress: &[u32]) -> u32 {
    let from = progress.partition_point(|&p| p <= base);
    let rest = progress.get(from..).unwrap_or(&[]);
    let mut line = base.saturating_add(rel);
    loop {
        let skipped = u32::try_from(rest.partition_point(|&p| p <= line)).unwrap_or(u32::MAX);
        let next = base.saturating_add(rel).saturating_add(skipped);
        if next == line {
            return line;
        }
        line = next;
    }
}

/// [`file_line`] for one layer's offsets in turn. Offsets mostly rise, so the place in the progress lines moves on
/// from the last one and starts over only when an offset is lower.
pub(crate) struct FileLines<'a> {
    base: u32,
    rest: &'a [u32],
    skipped: usize,
    last: u32,
}

impl<'a> FileLines<'a> {
    pub(crate) fn new(base: u32, progress: &'a [u32]) -> Self {
        let from = progress.partition_point(|&p| p <= base);
        Self {
            base,
            rest: progress.get(from..).unwrap_or(&[]),
            skipped: 0,
            last: 0,
        }
    }

    pub(crate) fn line(&mut self, rel: u32) -> u32 {
        if rel < self.last {
            self.skipped = 0;
        }
        self.last = rel;
        let own = self.base.saturating_add(rel);
        let after = |skipped: usize| own.saturating_add(u32::try_from(skipped).unwrap_or(u32::MAX));
        while let Some(&p) = self.rest.get(self.skipped)
            && p <= after(self.skipped)
        {
            self.skipped += 1;
        }
        after(self.skipped)
    }
}

/// Line offsets that are not known: the layer's G-code did not match its paths.
pub const LINE_UNKNOWN: u32 = u32::MAX;

/// The extras of some layers as two tables, the lines left as offsets from each layer's `;LAYER_CHANGE`
/// ([`LINE_UNKNOWN`] when the layer did not match, or the segment's path was not found in it). A shard sliced on its own cannot know where its layers
/// land in the finished file; the stitch makes the lines absolute (`preview::stitch_lines`).
pub fn relative(layers: &[(u32, LayerExtras)]) -> (Vec<SegExtra>, Vec<u8>) {
    let mut segs = Vec::new();
    let mut travels = Vec::new();
    for (_, extras) in layers {
        segs.extend(extras.segs.iter().map(|s| SegExtra {
            line: if extras.matched && s.line != 0 {
                s.line
            } else {
                LINE_UNKNOWN
            },
            ..*s
        }));
        travels.extend_from_slice(&extras.travels);
    }
    (segs, travels)
}

/// The extras of the whole file as two tables, the lines made absolute. `gcode` is the final text and
/// `first_emitted` the index of the first layer that has G-code (0, or the resume layer). The tables are sized up
/// front and each layer's extras are freed once copied.
pub fn finish(layers: Vec<(u32, LayerExtras)>, first_emitted: u32, gcode: &str) -> (Vec<SegExtra>, Vec<u8>) {
    let (marker_lines, progress) = crate::par::join(|| layer_lines(gcode), || progress_lines(gcode));
    let mut segs = Vec::with_capacity(layers.iter().map(|l| l.1.segs.len()).sum());
    let mut travels = Vec::with_capacity(layers.iter().map(|l| l.1.travels.len()).sum());
    for (index, extras) in layers {
        let mut lines = index
            .checked_sub(first_emitted)
            .and_then(|k| marker_lines.get(k as usize))
            .map(|&base| FileLines::new(base, &progress));
        segs.extend(extras.segs.into_iter().map(|mut s| {
            s.line = match &mut lines {
                // Offset 0 is the marker, never a move: the path was not found.
                Some(l) if extras.matched && s.line != 0 => l.line(s.line),
                _ => 0,
            };
            s
        }));
        travels.extend_from_slice(&extras.travels);
    }
    (segs, travels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_carry_retract_lift_fan_and_their_line() {
        let layer = "\n;Z:0.2\nM106 S128\nG1 X1 Y1 E.5\nG1 X2 Y1 E.5\nG1 E-.8 F1800\nG1 Z.6\nG0 X9 Y9\nG1 Z.2\nG1 E.8\nM106 S255\nG1 X10 Y9 E.5\n";
        let m = moves(layer, 0.2);
        assert_eq!(m.len(), 3);
        assert!(!m[0].retract && !m[1].retract && m[2].retract && m[2].lift);
        assert_eq!((m[0].fan, m[2].fan), (128, 255));
        // Line offsets count from the marker line, which is line 0.
        assert_eq!(m[0].line, 3);
    }

    /// A path whose moves were not found in a matched layer has no line, in the finished tables and in a
    /// shard's: offset 0 is the layer's marker, never a move.
    #[test]
    fn a_path_not_found_in_its_layer_has_no_line() {
        let g = "G28\n;LAYER_CHANGE\nG1 X1 E1\nG1 X2 E1\n";
        let seg = |line| SegExtra {
            line,
            ..SegExtra::default()
        };
        let layer = LayerExtras {
            segs: vec![seg(1), seg(2), seg(0)],
            travels: vec![0],
            matched: true,
        };
        let (rel, _) = relative(&[(0, layer.clone())]);
        let rel: Vec<u32> = rel.iter().map(|s| s.line).collect();
        assert_eq!(rel, [1, 2, LINE_UNKNOWN]);
        let (segs, _) = finish(vec![(0, layer)], 0, g);
        let lines: Vec<u32> = segs.iter().map(|s| s.line).collect();
        assert_eq!(lines, [3, 4, 0]);
    }

    #[test]
    fn lines_from_a_marker_skip_the_progress_lines() {
        let g = ";LAYER_CHANGE\nG1 X1 E1\nM73 P1 R5\nG1 X2 E1\nG1 X3 E1\nM73 P2 R4\nG1 X4 E1\n";
        let p = progress_lines(g);
        assert_eq!(p, vec![3, 6]);
        // The layer's own lines 1 to 4 after the marker on line 1.
        let lines: Vec<u32> = (1..=4).map(|r| file_line(1, r, &p)).collect();
        assert_eq!(lines, vec![2, 4, 5, 7]);
        assert_eq!(file_line(1, 2, &[]), 3);
    }

    #[test]
    fn lines_read_in_turn_are_the_lines_looked_up_one_by_one() {
        // a small generator of its own, so the cases are the same in every run
        let mut seed = 7u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n
        };
        for gap in [1, 2, 5, 40] {
            let mut at = 0;
            let progress: Vec<u32> = (0..200)
                .map(|_| {
                    at += 1 + next(gap);
                    at
                })
                .collect();
            for base in [0, 1, 17, 150, 9000] {
                let mut lines = FileLines::new(base, &progress);
                let mut rel = 0;
                for _ in 0..400 {
                    // mostly rising, sometimes the same again, sometimes back
                    rel = if next(9) == 0 {
                        next(rel + 1)
                    } else {
                        rel + next(4)
                    };
                    assert_eq!(lines.line(rel), file_line(base, rel, &progress), "{base} {rel}");
                }
            }
        }
    }

    #[test]
    fn absolute_extrusion_counts_decreases_as_retractions() {
        let layer = "\nM82\nG1 X1 Y1 E1\nG1 X2 Y1 E2\nG1 E1.2\nG0 X5 Y5\nG1 E2\nG1 X6 Y5 E2.5\n";
        let m = moves(layer, 0.2);
        assert_eq!(m.len(), 3);
        assert!(m[2].retract);
    }

    #[test]
    fn the_auxiliary_fan_is_not_the_part_fan() {
        let m = moves(
            "\nM106 S255\nM106 P2 S178\nG1 X1 Y1 E.5\nM106 P1 S51\nG1 X2 Y1 E.5\n",
            0.2,
        );
        assert_eq!((m[0].fan, m[1].fan), (255, 51));
    }
}
