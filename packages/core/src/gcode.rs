// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! Stage 7: G-code. Absolute XYZ, relative extrusion (`M83`), so layer chunks
//! concatenate without rewriting E. Layers are formatted in parallel and
//! written in order. Numbers are printed from integers (thousandths of a mm
//! for XYZ, 1e-5 mm for E), so output is the same on every platform.

use crate::config::{GcodeFlavor, PrintConfig};
use crate::error::Result;
use crate::fm::Fm as _;
use crate::geom::Point;
use crate::output::{Feature, LayerPaths, SliceOutput};
use crate::par;
use crate::par::Init as _;
use crate::template;
use i_overlay::i_float::int::point::IntPoint;
use std::io::Write;

/// Totals for the emitted G-code.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct GcodeStats {
    /// Estimated print time, seconds.
    pub time_s: f64,
    /// Filament length per slot (index 0 is slot 1), mm.
    pub filament_mm: Vec<f64>,
    pub filament_g: Vec<f64>,
    pub cost: f64,
    pub tool_changes: u32,
    pub bytes: u64,
    pub layers: u32,
    /// The travels written into a keep-out zone, in layer order, for the collision check.
    #[serde(skip)]
    pub(crate) zone_travels: Vec<crate::collide::plate::WrittenTravel>,
}

/// Cross-section of a bead: a rectangle with semicircular sides (Orca's model).
pub fn bead_area(width: f64, height: f64) -> f64 {
    (width - height) * height + std::f64::consts::PI * (height / 2.0) * (height / 2.0)
}

/// What the `;WIDTH:` and `;HEIGHT:` comments of a path state on a printer other than a Bambu Lab one, where they
/// describe its bead as it prints rather than its width at the layer height. A round bridge strand (`thick_bridges`
/// over air, `thick_internal_bridges` over infill) is as tall as it is wide. A flat strand over air at a
/// `bridge_flow` above 1 is the taller bead of the same area an overhang wall states
/// (`overhang::raised_wall_label`). Other paths, and a strand whose flow is not the one its settings give (a wave
/// overhang ring), state their own width and the layer height.
#[derive(Debug, Clone, Copy)]
struct BeadLabels {
    /// Round strands over air.
    round_bridges: bool,
    /// Round strands over infill, and the `internal_bridge_flow` their flow carries on top.
    round_internal: Option<f64>,
    /// The `bridge_flow` above 1 of flat strands over air.
    raised: Option<f64>,
    /// Support on layers of its own height (`independent_support_layer_height`): a support or support interface
    /// path printed with a part layer of another thickness carries the flow of its own layer's bead, and states that
    /// layer's thickness as its height.
    own_support: bool,
}

impl BeadLabels {
    fn of(c: &PrintConfig) -> Self {
        let other = !crate::firmware::bambu_printer(c, c.gcode_flavor);
        let internal_flow = c.raw_number("internal_bridge_flow", 1.0).max(0.0);
        Self {
            round_bridges: other && c.thick_bridges,
            round_internal: (other
                && internal_flow > 0.0
                && crate::tower::flag_or(c, "thick_internal_bridges", true))
            .then_some(internal_flow),
            raised: (other && !c.thick_bridges && c.bridge_flow > 1.0).then_some(c.bridge_flow),
            own_support: other && c.independent_support_layer_height(),
        }
    }

    /// The width and height, mm, a path of `feature` `w` wide at `flow` states at layer height `h`, when they are
    /// not its own width and the layer height.
    fn stated(self, feature: Feature, w: f64, flow: f64, h: f64) -> Option<(f64, f64)> {
        let round = |f: f64| same_flow(f, std::f64::consts::PI * w * w / 4.0 / bead_area(w, h));
        match feature {
            Feature::Bridge if self.round_bridges => round(flow).then_some((w, w)),
            Feature::Bridge => self
                .raised
                .filter(|f| same_flow(flow, *f))
                .and_then(|_| self.flat_bridge(w, h)),
            Feature::InternalBridge => self.round_internal.filter(|fi| round(flow / fi)).map(|_| (w, w)),
            Feature::Support | Feature::SupportInterface if self.own_support && !same_flow(flow, 1.0) => {
                Some((w, support_height(w, h, flow)))
            }
            _ => None,
        }
    }

    /// The width and height a flat strand over air `w` wide states at layer height `h`, when it is raised.
    fn flat_bridge(self, w: f64, h: f64) -> Option<(f64, f64)> {
        self.raised
            .map(|f| crate::overhang::raised_wall_label(w, h, crate::output::RaisedWall::Flow(f)))
    }
}

/// The thickness, mm, of the support layer a bead `w` wide printed at layer height `h` with `flow` belongs to: the
/// height whose bead has `flow` times the area at `h`, as the support flow is worked out (`session::bead_ratio`).
fn support_height(w: f64, h: f64, flow: f64) -> f64 {
    let k = 1.0 - std::f64::consts::FRAC_PI_4;
    let area = |t: f64| (w - t * k).max(w * 0.5) * t;
    let want = flow * area(h);
    // Where the bead is wide enough to keep its rounded sides: w t - k t^2 = want.
    let disc = w * w - 4.0 * k * want;
    if disc >= 0.0 {
        let t = (w - disc.sqrt()) / (2.0 * k);
        if t * k <= w * 0.5 {
            return t;
        }
    }
    want / (w * 0.5)
}

/// Two flow ratios equal to within what a path's single-precision flow keeps.
fn same_flow(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-4 * b.abs().max(1.0)
}

/// One layer's G-code and what the file's totals need from it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LayerChunk {
    bytes: Vec<u8>,
    /// Seconds the layer's tool changes take beyond its moves.
    change_time_s: f64,
    /// Extrusion per slot in 1e-5 mm, index 0 is slot 1.
    e_units: Vec<i64>,
    tool_changes: u32,
    /// A custom G-code template that failed to render.
    error: Option<String>,
    /// Where the writer has the nozzle when the layer starts (X, Y and Z, mm, as written), when it knows.
    start: Option<[f64; 3]>,
    /// Where in `bytes` the layer's first tool change starts, if it has one.
    change_at: Option<usize>,
    /// The travels written into a keep-out zone ([`note_zone_travel`]).
    zone_travels: Vec<crate::collide::plate::WrittenTravel>,
}

fn custom(
    base: &PrintConfig,
    key: &str,
    ctx: Option<&template::Context<'_>>,
    error: &mut Option<String>,
) -> String {
    let Some(ctx) = ctx else { return String::new() };
    match crate::customgcode::render(base, ctx, key) {
        Ok(t) => t.unwrap_or_default(),
        Err(e) => {
            error.get_or_insert(e);
            String::new()
        }
    }
}

fn custom_error(reason: String) -> crate::error::Error {
    if let Some(blocked) = reason.strip_prefix("safety: ") {
        return crate::error::Error::Blocked(blocked.to_owned());
    }
    crate::error::Error::Config {
        key: "custom_gcode",
        reason,
    }
}

/// G-code the person asked for at the start of a layer (a pause, a color
/// change, or their own commands), from the layer slider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerGcode {
    /// The layer it is written at the start of, 0-based.
    pub layer: u32,
    /// `pause` (the profile's pause G-code), `color_change` (the same pause, so the
    /// filament is swapped by hand) or `custom` (the text in `gcode`).
    pub kind: String,
    pub gcode: Option<String>,
}

/// How to write the G-code, beyond the print settings.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EmitOptions {
    /// Pauses, color changes and custom G-code at layers.
    pub layer_gcode: Vec<LayerGcode>,
    /// Resume a print: the plate was sliced whole, and only layers from this
    /// one (0-based) are written, after a resume start sequence (heat, home X
    /// and Y but not Z, no purge line) instead of the normal start.
    pub resume_from_layer: Option<u32>,
    /// With a resume: write `G92 Z` to declare the nozzle height after homing X and Y.
    pub resume_z_mm: Option<f64>,
}

/// Writes G-code for `out`. The header is written when `out` covers layer 0
/// and the footer when it covers the last layer, so shard outputs concatenate
/// into the same bytes as a full run.
pub fn emit_gcode(
    out: &SliceOutput,
    config: &PrintConfig,
    flavor: GcodeFlavor,
    w: &mut impl Write,
) -> Result<GcodeStats> {
    emit_gcode_with(out, config, flavor, &EmitOptions::default(), w)
}

/// [`emit_gcode`] with [`EmitOptions`]. With `resume_from_layer`, the start
/// sequence is written by the output that contains that layer, layers below
/// it write nothing, and the stats count only what is written.
pub fn emit_gcode_with(
    out: &SliceOutput,
    config: &PrintConfig,
    flavor: GcodeFlavor,
    opts: &EmitOptions,
    w: &mut impl Write,
) -> Result<GcodeStats> {
    // The filament map the slice was planned with goes into the settings the G-code is written from
    // (the change G-code reads `filament_map`, the configuration block lists it).
    let mut mapped = out.filament_map.as_ref().map(|m| m.apply(config));
    if mapped.is_none() && !config.variant_sources.is_empty() {
        mapped = Some(config.clone());
    }
    if let Some(c) = mapped.as_mut() {
        let _ = c.refresh_variants()?;
    }
    let config = mapped.as_ref().unwrap_or(config);
    // Nothing leaves the engine that reaches off the bed, into an excluded area or over the height.
    let found = crate::preflight::check_toolpaths(out, config);
    if crate::preflight::blocks(&found) {
        return Err(crate::error::Error::Blocked(crate::preflight::blocking_text(
            &found,
        )));
    }
    // A dual-head printer the start G-code puts in duplication or mirror mode prints a copy of every move with its
    // second head, and the copy has to stay on the bed as well.
    if let Some(mode) = crate::customgcode::render(
        config,
        &crate::customgcode::context(config, out),
        "machine_start_gcode",
    )
    .ok()
    .flatten()
    .and_then(|start| crate::preflight::copy_mode(&start, config))
    {
        let found = crate::preflight::check_copy(out, config, mode);
        if crate::preflight::blocks(&found) {
            return Err(crate::error::Error::Blocked(crate::preflight::blocking_text(
                &found,
            )));
        }
    }
    let mut stats = GcodeStats::default();
    let tools = usize::from(out.tool_count.max(1));
    let mut e_total = vec![0i64; tools];
    let resume = opts.resume_from_layer.unwrap_or(0);
    let layers: Vec<&LayerPaths> = out.layers.iter().filter(|l| l.index >= resume).collect();
    // The start sequence's own extrusion (purge lines and chute purges outside firmware conditionals) counts
    // in the totals: read from its text, written as a `;@S` line for finalize.
    let first_slot = usize::from(crate::customgcode::first_filaments(config, out).0);
    let start = if resume == 0 {
        if out.has_first_layer() {
            Some(header(out, config, flavor).map_err(custom_error)?)
        } else {
            None
        }
    } else if let Some(first) = layers.first().filter(|l| l.index == resume) {
        Some(resume_header(out, config, flavor, first, opts.resume_z_mm)?)
    } else {
        None
    };
    if let Some(h) = start {
        let mut seq = crate::firmware::SequenceE::default();
        seq.feed(&h);
        let units = seq.units(tools, first_slot);
        let marker = crate::firmware::sequence_marker(&units);
        for (acc, e) in e_total.iter_mut().zip(&units) {
            *acc += e;
        }
        stats.bytes += (h.len() + marker.len()) as u64;
        w.write_all(&h)?;
        w.write_all(marker.as_bytes())?;
    }
    let shared = Shared::new(out, config);
    // A layer settling already wrote is read where it is, not copied: the file's bytes are held once.
    let chunks = par::map(&layers, |l| {
        let resume_first = l.index == resume && resume > 0;
        if let Some(w) = l.written.as_deref()
            && !resume_first
            && flavor == config.gcode_flavor
            && !opts.layer_gcode.iter().any(|g| g.layer == l.index)
        {
            return std::borrow::Cow::Borrowed(w);
        }
        std::borrow::Cow::Owned(emit_layer(
            l,
            out,
            config,
            flavor,
            resume_first,
            &opts.layer_gcode,
            &shared,
        ))
    });
    for (c, l) in chunks.iter().zip(&layers) {
        if let Some(e) = &c.error {
            return Err(custom_error(e.clone()));
        }
        w.write_all(&c.bytes)?;
        stats.bytes += c.bytes.len() as u64;
        stats.tool_changes += c.tool_changes;
        stats.zone_travels.extend(c.zone_travels.iter().cloned());
        for (acc, e) in e_total.iter_mut().zip(&c.e_units) {
            *acc += e;
        }
        stats.time_s += f64::from(l.time_s) + c.change_time_s;
    }
    if out.has_last_layer() {
        let f = footer(out, config, flavor).map_err(custom_error)?;
        // The end sequence's own extrusion, after what the last layer left retracted.
        let mut seq = crate::firmware::SequenceE::with_mode(absolute_e_mode(config));
        if let Some(last) = chunks.last() {
            seq.feed(&last.bytes);
        }
        seq.restart();
        let last_slot = out
            .layers
            .iter()
            .rev()
            .find_map(|l| l.paths.last())
            .map_or(first_slot, |p| usize::from(p.tool.max(1) - 1));
        seq.set_tool(last_slot);
        seq.feed(&f);
        let units = seq.units(tools, last_slot);
        let marker = crate::firmware::sequence_marker(&units);
        for (acc, e) in e_total.iter_mut().zip(&units) {
            *acc += e;
        }
        stats.bytes += (f.len() + marker.len()) as u64;
        w.write_all(marker.as_bytes())?;
        w.write_all(&f)?;
    }
    #[allow(clippy::cast_precision_loss, reason = "extrusion totals stay far below 2^52")]
    {
        stats.filament_mm = e_total.iter().map(|&e| e as f64 / 1e5).collect();
    }
    for (i, mm) in stats.filament_mm.iter().enumerate() {
        #[allow(clippy::cast_possible_truncation, reason = "slot index is small")]
        let slot = (i + 1) as u8;
        // mm of filament x the slot's own cross-section in mm2 = mm3; / 1000 = cm3; x g/cm3 = g.
        let grams = mm * config.filament_area(slot) / 1000.0 * config.density(slot);
        stats.filament_g.push(grams);
        stats.cost += grams / 1000.0 * config.cost_per_kg(slot);
    }
    #[allow(clippy::cast_possible_truncation, reason = "layer counts fit in u32")]
    {
        stats.layers = layers.len() as u32;
    }
    Ok(stats)
}

fn header(out: &SliceOutput, base: &PrintConfig, flavor: GcodeFlavor) -> Result<Vec<u8>, String> {
    let mut b = Vec::with_capacity(2048);
    // Ultimaker's header comes first of all: the printer reads it before anything else.
    if flavor.is_ultimaker() {
        let (trains, bed) = ultimaker_trains(out, base);
        b.extend_from_slice(crate::griffin::header(base, flavor, &trains, bed).as_bytes());
    }
    // `file_start_gcode`: the very top of the file, before the header (Orca's `GCode::_do_export`).
    if crate::customgcode::text(base, "file_start_gcode").is_some_and(|t| !t.trim().is_empty())
        && let Some(t) =
            crate::customgcode::render(base, &crate::customgcode::context(base, out), "file_start_gcode")?
    {
        push_lines(&mut b, &t);
    }
    let lc = out.layers.first().map_or(base, |l| out.config_at(base, l.cfg));
    let temp = first_layer_temp(lc, 1);
    let first_slots = out
        .layers
        .first()
        .filter(|l| l.index == 0)
        .map(layer_slots)
        .unwrap_or_default();
    let initial_key = if lc.hot_plate_temp_initial_layer > 0.0 {
        "hot_plate_temp_initial_layer"
    } else {
        "hot_plate_temp"
    };
    let bed = bed_for(lc, initial_key, &first_slots, first_layer_bed(lc));
    if crate::firmware::bambu_printer(base, flavor) {
        bambu_blocks(&mut b, out, base, flavor, (temp, bed));
    } else {
        plain_header(&mut b, out, base, flavor);
    }
    let labels = crate::firmware::Labels::new(&out.objects, base, flavor);
    b.extend_from_slice(crate::firmware::thumbnail_marker(base).as_bytes());
    if crate::firmware::bambu_printer(base, flavor) {
        b.extend_from_slice(b"; EXECUTABLE_BLOCK_START\n");
    }
    // Where finalize writes the first progress line (Orca's `First_Line_M73_Placeholder`).
    b.extend_from_slice(b";@P\n");
    b.extend_from_slice(crate::firmware::machine_limits_lines(base, flavor).as_bytes());
    if let Some(labels) = labels {
        b.extend_from_slice(labels.header().as_bytes());
    }
    let mut ctx = crate::customgcode::context(base, out);
    ctx.set_num("layer_num", 0.0);
    ctx.set_num("layer_z", out.layers.first().map_or(0.0, |l| f64::from(l.z)));
    start_body(&mut b, out, base, flavor, &ctx, (lc, temp, bed))?;
    Ok(b)
}

/// The header block, the configuration block and the extrusion widths Orca writes for a Bambu Lab printer
/// (`GCode::_do_export`: `HEADER_BLOCK_START` to `CONFIG_BLOCK_END`; the firmware and Bambu Studio's
/// G-code parser read these). The estimated time line is a placeholder finalize fills.
fn bambu_blocks(
    b: &mut Vec<u8>,
    out: &SliceOutput,
    base: &PrintConfig,
    flavor: GcodeFlavor,
    first: (f64, f64),
) {
    let (temp, bed) = first;
    let c = base;
    b.extend_from_slice(b"; HEADER_BLOCK_START\n");
    let _ = writeln!(b, "; generated by SlicerX sx-core {}", env!("CARGO_PKG_VERSION"));
    write_notes(b, c);
    let _ = writeln!(b, "{}", crate::firmware::ESTIMATE_MARK);
    let _ = writeln!(b, "; total layer number: {}", out.layer_count);
    let labels = crate::firmware::Labels::new(&out.objects, base, flavor);
    if let Some(ids) = labels.as_ref().and_then(crate::firmware::Labels::id_list) {
        b.extend_from_slice(ids.as_bytes());
    }
    let tools = 1..=out.tool_count.max(1);
    let list = |f: &dyn Fn(u8) -> f64| {
        tools
            .clone()
            .map(|s| format!("{}", f(s)))
            .collect::<Vec<_>>()
            .join(",")
    };
    let _ = writeln!(b, "; filament_density: {}", list(&|s| c.density(s)));
    let _ = writeln!(
        b,
        "; filament_diameter: {}",
        list(&|s| c.filament_diameter_for(s))
    );
    let _ = writeln!(b, "; max_z_height: {:.2}", out.plate_top_z);
    // The slots of every layer's paths, which finalize reads from the layer markers.
    let _ = writeln!(b, "{}", crate::firmware::FILAMENT_MARK);
    b.extend_from_slice(b"; HEADER_BLOCK_END\n\n; CONFIG_BLOCK_START\n");
    b.extend_from_slice(crate::firmware::config_lines(c).as_bytes());
    let _ = writeln!(b, "; first_layer_bed_temperature = {}", bed.round());
    let _ = writeln!(b, "; first_layer_temperature = {}", temp.round());
    b.extend_from_slice(b"; CONFIG_BLOCK_END\n\n");
    // line widths before the executable block, as `_do_export` lists them
    let _ = writeln!(
        b,
        "; external perimeters extrusion width = {:.2}mm",
        c.outer_wall_width()
    );
    let _ = writeln!(b, "; perimeters extrusion width = {:.2}mm", c.inner_wall_width());
    let _ = writeln!(b, "; infill extrusion width = {:.2}mm", c.sparse_infill_width());
    let _ = writeln!(
        b,
        "; solid infill extrusion width = {:.2}mm",
        c.solid_infill_width()
    );
    let _ = writeln!(b, "; top infill extrusion width = {:.2}mm", c.top_surface_width());
    if c.enable_support || c.raw_number("raft_layers", 0.0) > 0.0 {
        let _ = writeln!(
            b,
            "; support material extrusion width = {:.2}mm",
            c.support_width()
        );
    }
    if let Some(w) = c
        .feature_widths
        .initial_layer
        .filter(|_| c.raw_number("initial_layer_line_width", 0.0) > 0.0)
    {
        let _ = writeln!(b, "; first layer extrusion width = {w:.2}mm");
    }
    b.push(b'\n');
}

/// The header for every other printer: the generator, the person's notes and the main settings.
fn plain_header(b: &mut Vec<u8>, out: &SliceOutput, base: &PrintConfig, flavor: GcodeFlavor) {
    let c = base;
    let _ = writeln!(b, "; generated by SlicerX sx-core {}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(b, "; flavor: {flavor:?}");
    write_notes(b, c);
    let _ = writeln!(b, "; layer_height = {}", c.layer_height);
    let _ = writeln!(
        b,
        "; initial_layer_print_height = {}",
        c.initial_layer_print_height
    );
    let _ = writeln!(b, "; wall_loops = {}", c.wall_loops);
    let _ = writeln!(b, "; top_shell_layers = {}", c.top_shell_layers);
    let _ = writeln!(b, "; bottom_shell_layers = {}", c.bottom_shell_layers);
    let _ = writeln!(b, "; sparse_infill_density = {}%", c.sparse_infill_density);
    let _ = writeln!(b, "; line_width = {}", c.line_width);
    let _ = writeln!(b, "; brim_width = {}", c.brim_width);
    let _ = writeln!(b, "; total layer number: {}", out.layer_count);
    let labels = crate::firmware::Labels::new(&out.objects, base, flavor);
    if let Some(ids) = labels.as_ref().and_then(crate::firmware::Labels::id_list) {
        b.extend_from_slice(ids.as_bytes());
    }
}

/// `notes`: the person's own notes, as comments in the header. A stray carriage return or other control
/// character becomes a space, so no note can end its comment early and reach the printer as a command.
fn write_notes(b: &mut Vec<u8>, c: &PrintConfig) {
    if let Some(serde_json::Value::String(notes)) = c.raw.get("notes") {
        for line in notes.split('\n') {
            let line: String = line
                .chars()
                .map(|ch| if ch.is_control() { ' ' } else { ch })
                .collect();
            if !line.trim().is_empty() {
                let _ = writeln!(b, "; notes: {}", line.trim_end());
            }
        }
    }
}

/// The extruders an Ultimaker header and start list, the one that prints first first, with the temperature
/// each starts at (the first layer's for that one, standby for the rest), and the first layer's bed.
fn ultimaker_trains(out: &SliceOutput, base: &PrintConfig) -> (Vec<crate::griffin::Train>, f64) {
    let lc = out.layers.first().map_or(base, |l| out.config_at(base, l.cfg));
    let first = ultimaker_first_slot(out);
    let mut trains = vec![crate::griffin::Train {
        slot: first,
        initial: first_layer_temp(lc, first),
    }];
    for slot in (1..=out.tool_count.max(1)).filter(|&s| s != first) {
        trains.push(crate::griffin::Train {
            slot,
            initial: crate::griffin::standby(lc, slot, print_temp(lc, slot, 0)),
        });
    }
    let first_slots = out
        .layers
        .first()
        .filter(|l| l.index == 0)
        .map(layer_slots)
        .unwrap_or_default();
    let initial_key = if lc.hot_plate_temp_initial_layer > 0.0 {
        "hot_plate_temp_initial_layer"
    } else {
        "hot_plate_temp"
    };
    (
        trains,
        bed_for(lc, initial_key, &first_slots, first_layer_bed(lc)),
    )
}

/// The slot (1-based) of the first path the print makes.
fn ultimaker_first_slot(out: &SliceOutput) -> u8 {
    out.layers
        .iter()
        .find_map(|l| l.paths.first())
        .map_or(1, |p| p.tool.max(1))
}

/// The start of the print: the profile's start G-code (or a plain heat, home and wait), the filament's start
/// G-code, the extruder mode and pressure advance. `first` is the first layer's settings, nozzle and bed
/// temperatures.
fn start_body(
    b: &mut Vec<u8>,
    out: &SliceOutput,
    base: &PrintConfig,
    flavor: GcodeFlavor,
    ctx: &template::Context<'_>,
    first: (&PrintConfig, f64, f64),
) -> Result<(), String> {
    let (lc, temp, bed) = first;
    if flavor.is_ultimaker() {
        // Cura's start for the S series: the firmware heats, primes and wipes; nothing homes here.
        let (trains, _) = ultimaker_trains(out, lc);
        let own = crate::customgcode::render(base, ctx, "machine_start_gcode")?.unwrap_or_default();
        let first = trains.first().map_or(1, |t| t.slot);
        let mut tctx = ctx.clone();
        for k in ["current_extruder", "next_extruder"] {
            tctx.set_num(k, f64::from(first - 1));
        }
        let tool = crate::customgcode::render(base, &tctx, "extruder_start_gcode")?.unwrap_or_default();
        let mut text = crate::griffin::start(&trains, &own, &tool, bed, absolute_e_mode(base));
        // Then to the first core's switching position, where Cura starts the first layer from.
        if let Some([x, y]) = crate::griffin::point(
            lc,
            "toolchange_park_position",
            trains.first().map_or(1, |t| t.slot),
        ) {
            use std::fmt::Write as _;
            let _ = writeln!(
                text,
                "G0 F{} X{} Y{}",
                feed(initial_layer_travel_speed(lc)),
                crate::firmware::fmt_g(x),
                crate::firmware::fmt_g(y)
            );
        }
        b.extend_from_slice(text.as_bytes());
        return Ok(());
    }
    // orca turns the part and auxiliary fans off before the start when the first layers run without a fan
    let (first_id, _) = crate::customgcode::first_filaments(base, out);
    if crate::tower::flag(base, "auxiliary_fan")
        && crate::tower::per_slot_raw(base, "close_fan_the_first_x_layers", first_id + 1, 1.0) > 0.0
    {
        b.extend_from_slice(fan_cmd(flavor, 0).as_bytes());
        b.extend_from_slice(b"M106 P2 S0\n");
    }
    if let Some(start) = crate::customgcode::render(base, ctx, "machine_start_gcode")? {
        // The profile's own start: heat, home, purge. Temperatures are set up front
        // only when it does not do that itself.
        if !sets_temperature(&start) {
            let _ = writeln!(b, "M140 S{}", bed.round());
            temperature_line(b, flavor, temp.round(), false, None, "");
        }
        // Orca's Klipper profiles write the layer count in their own start G-code; do not repeat it.
        if flavor == GcodeFlavor::Klipper && !start.contains("SET_PRINT_STATS_INFO") {
            let _ = writeln!(b, "SET_PRINT_STATS_INFO TOTAL_LAYER={}", out.layer_count);
        }
        // the role tag orca writes ahead of the start g-code
        b.extend_from_slice(b";TYPE:Custom\n");
        b.extend_from_slice(start.as_bytes());
        if !start.ends_with('\n') {
            b.push(b'\n');
        }
        // the filament start of the first filament that is not support (orca's `initial_non_support_extruder_id`)
        let (first_id, solid_id) = crate::customgcode::first_filaments(base, out);
        let mut fctx = ctx.clone();
        fctx.extruder = usize::from(solid_id);
        if let Some(f) = crate::customgcode::render_slot(base, &fctx, "filament_start_gcode", solid_id + 1)? {
            b.extend_from_slice(f.as_bytes());
            if !f.ends_with('\n') {
                b.push(b'\n');
            }
        }
        // bambu firmware reads the first filament from this mark
        if crate::firmware::bambu_printer(base, flavor) {
            let _ = writeln!(b, ";VT{first_id}");
        }
        b.extend_from_slice(&e_mode_line(base, flavor));
    } else {
        let _ = writeln!(b, "M140 S{}", bed.round());
        temperature_line(b, flavor, temp.round(), false, None, "");
        if flavor == GcodeFlavor::Klipper {
            let _ = writeln!(b, "SET_PRINT_STATS_INFO TOTAL_LAYER={}", out.layer_count);
        }
        b.extend_from_slice(b"G28\n");
        let _ = writeln!(b, "M190 S{}", bed.round());
        temperature_line(b, flavor, temp.round(), true, None, "");
        b.extend_from_slice(&e_mode_line(base, flavor));
        b.extend_from_slice(fan_cmd(flavor, 0).as_bytes());
    }
    for slot in 1..=out.tool_count.max(1) {
        let pa = lc.pressure_advance_for(slot);
        if pa > 0.0 {
            pressure_advance(b, flavor, slot, pa);
        }
    }
    // orca opens the spaghetti detector before the first layer, whatever the detector setting
    if crate::firmware::bambu_printer(base, flavor) {
        b.extend_from_slice(b"M981 S1 P20000 ;open spaghetti detector\n");
    }
    Ok(())
}

/// True when a template sets nozzle or bed temperature itself.
fn sets_temperature(t: &str) -> bool {
    ["M104", "M109", "M140", "M190"].iter().any(|c| t.contains(c))
}

/// Nozzle temperature of the first layer for a slot: its own setting, or the usual one.
fn first_layer_temp(c: &PrintConfig, slot: u8) -> f64 {
    let list = if c.nozzle_temperature_initial_layer.is_empty() {
        &c.nozzle_temperature
    } else {
        &c.nozzle_temperature_initial_layer
    };
    PrintConfig::per_slot(list, slot, 220.0)
}

fn first_layer_bed(c: &PrintConfig) -> f64 {
    if c.hot_plate_temp_initial_layer > 0.0 {
        c.hot_plate_temp_initial_layer
    } else {
        c.hot_plate_temp
    }
}

/// Part cooling fan for a layer, 0 to 255 (Orca's `CoolingBuffer::apply_layer_cooldown`). Layers faster
/// than `slow_down_layer_time` run at the maximum, those up to `fan_cooling_layer_time` between the two
/// in whole percents, and slower ones stop the fan unless `reduce_fan_stop_start_freq` (per filament)
/// keeps it at the minimum.
///
/// One difference from Orca, on purpose: its slowdown stretches a short layer to 1.001 times
/// `slow_down_layer_time`, which is then not under that time, so a layer slowed all the way gets the maximum less
/// one percent. A layer at or under the slowdown's target is a short layer and gets the maximum here.
fn layer_fan(c: &PrintConfig, index: u32, time_s: f32, slot: u8) -> i64 {
    if index < c.close_fan_the_first_x_layers {
        return 0;
    }
    let t = f64::from(time_s);
    let (lo, hi) = (c.slow_down_layer_time, c.fan_cooling_layer_time);
    // The slowdown's own target (paths.rs, `slow_down`), with room for the time's float rounding.
    let slowed = c.slow_down_for_layer_cooling && t <= lo * 1.001 + 1e-4;
    let pct = if t < lo || slowed {
        c.fan_max_speed
    } else if t < hi {
        // orca floors the blend as is, so equal ends can lose a percent to rounding noise; we don't
        let r = (t - lo) / (hi - lo);
        (r * c.fan_min_speed + (1.0 - r) * c.fan_max_speed + 1e-9).floor()
    } else if crate::tower::slot_flag(c, "reduce_fan_stop_start_freq", slot) {
        c.fan_min_speed
    } else {
        0.0
    };
    let pct = fan_ramp(c, index).map_or(pct, |f| (pct * f + 0.5).floor());
    fan_pwm(c, pct)
}

/// The auxiliary fan of a layer for a slot, 0 to 255, on a printer with one (`auxiliary_fan`): off for the first
/// `close_fan_the_first_x_layers`, then `additional_cooling_fan_speed` (Orca's `change_extruder_set_fan` and
/// `GCodeWriter::set_additional_fan`).
fn aux_fan(c: &PrintConfig, index: u32, slot: u8) -> Option<i64> {
    if !crate::tower::flag(c, "auxiliary_fan") {
        return None;
    }
    let closed = crate::tower::per_slot_raw(c, "close_fan_the_first_x_layers", slot, 1.0);
    let pct = if f64::from(index) >= closed {
        crate::tower::per_slot_raw(c, "additional_cooling_fan_speed", slot, 0.0).trunc()
    } else {
        0.0
    };
    #[allow(clippy::cast_possible_truncation, reason = "a percentage of 255")]
    Some((255.0 * pct / 100.0) as i64)
}

/// A fan percentage as Orca's `GCodeWriter::set_fan` writes it: whole percents, a nonzero speed raised to
/// `part_cooling_fan_min_pwm`, then 255.5 per hundred cut to an integer.
fn fan_pwm(c: &PrintConfig, pct: f64) -> i64 {
    let mut p = pct.clamp(0.0, 100.0).trunc();
    let least = c.raw_number("part_cooling_fan_min_pwm", 0.0).clamp(0.0, 100.0);
    if p > 0.0 && p < least {
        p = least;
    }
    #[allow(clippy::cast_possible_truncation, reason = "a percentage of 255")]
    {
        (255.5 * p / 100.0) as i64
    }
}

/// `full_fan_speed_layer`: from `close_fan_the_first_x_layers` the fan speeds (the layer's and the overhang
/// fan's) climb to full by that layer, 1-based (Orca's `CoolingBuffer::apply_layer_cooldown`); the share of
/// full speed on layer `index`, or None outside the climb.
fn fan_ramp(c: &PrintConfig, index: u32) -> Option<f64> {
    let full = c.raw_number("full_fan_speed_layer", 0.0);
    let close = f64::from(c.close_fan_the_first_x_layers);
    let at = f64::from(index);
    (at >= close && at + 1.0 < full).then(|| (at + 1.0 - close) / (full - close))
}

/// `bed_temperature_formula` `by_highest_temp`: the bed takes the highest bed temperature of the filaments the
/// layer prints (`key` a per-filament list), as Orca's `get_highest_bed_temperature` does; otherwise, or
/// without such a list, `fallback`.
fn bed_for(c: &PrintConfig, key: &str, slots: &[u8], fallback: f64) -> f64 {
    let highest = matches!(c.raw.get("bed_temperature_formula"), Some(serde_json::Value::String(f)) if f == "by_highest_temp");
    let list: Vec<f64> = match c.raw.get(key) {
        Some(serde_json::Value::Array(a)) => a
            .iter()
            .filter_map(|v| {
                v.as_f64()
                    .or_else(|| v.as_str().and_then(|t| t.trim().parse().ok()))
            })
            .collect(),
        _ => Vec::new(),
    };
    if !highest || list.is_empty() || slots.is_empty() {
        return fallback;
    }
    slots
        .iter()
        .map(|&s| PrintConfig::per_slot(&list, s, fallback))
        .fold(f64::MIN, f64::max)
}

/// `overhang_fan_threshold` at 0%: the overhang fan runs on every outer wall.
fn overhang_fan_on_walls(c: &PrintConfig) -> bool {
    let v = match c.raw.get("overhang_fan_threshold") {
        Some(serde_json::Value::Array(a)) => a.first(),
        other => other,
    };
    matches!(v, Some(serde_json::Value::String(t)) if t.trim() == "0%")
}

/// The filament slots a layer prints, in order of first use.
fn layer_slots(l: &LayerPaths) -> Vec<u8> {
    let mut v: Vec<u8> = Vec::new();
    for p in &l.paths {
        let t = p.tool.max(1);
        if !v.contains(&t) {
            v.push(t);
        }
    }
    v
}

/// How far a resumed print lifts the nozzle before homing X and Y, mm.
const RESUME_LIFT_MM: f64 = 5.0;

/// One nozzle temperature line the way `GCodeWriter::set_temperature` writes it: `M104` (or `M109` to wait, `G10`
/// on `RepRapFirmware`), `S` (`P` on Mach3 and Machinekit), then the tool as ` T` (` P` on `RepRapFirmware`), and an
/// `M116` after a wait on Teacup and `RepRapFirmware`; `MakerWare` and `Sailfish` cannot wait. `suffix` ends the line.
fn temperature_line(
    b: &mut Vec<u8>,
    flavor: GcodeFlavor,
    temp: f64,
    wait: bool,
    tool: Option<u8>,
    suffix: &str,
) {
    if wait && matches!(flavor, GcodeFlavor::MakerWare | GcodeFlavor::Sailfish) {
        return;
    }
    let code = if wait && !matches!(flavor, GcodeFlavor::Teacup | GcodeFlavor::RepRapFirmware) {
        "M109"
    } else if flavor == GcodeFlavor::RepRapFirmware {
        "G10"
    } else {
        "M104"
    };
    let letter = if matches!(flavor, GcodeFlavor::Mach3 | GcodeFlavor::Machinekit) {
        'P'
    } else {
        'S'
    };
    if flavor.is_ultimaker() {
        // CuraEngine's order: the tool before the temperature.
        b.extend_from_slice(code.as_bytes());
        if let Some(t) = tool {
            let _ = write!(b, " T{t}");
        }
        let _ = writeln!(b, " S{temp}{suffix}");
        return;
    }
    let mut line = format!("{code} {letter}{temp}");
    if let Some(t) = tool {
        line.push_str(if flavor == GcodeFlavor::RepRapFirmware {
            " P"
        } else {
            " T"
        });
        line.push_str(&t.to_string());
    }
    line.push_str(suffix);
    line.push('\n');
    b.extend_from_slice(line.as_bytes());
    if wait && matches!(flavor, GcodeFlavor::Teacup | GcodeFlavor::RepRapFirmware) {
        b.extend_from_slice(b"M116 ; wait for temperature to be reached\n");
    }
}

/// Sets the temperature of a tool that is not the active one (no wait).
fn resume_tool_temp(b: &mut Vec<u8>, flavor: GcodeFlavor, slot: u8, temp: f64) {
    let t = temp.round();
    if flavor == GcodeFlavor::Klipper {
        // Klipper calls the first extruder `extruder`, the next one `extruder1`.
        let n = if slot > 1 {
            (slot - 1).to_string()
        } else {
            String::new()
        };
        let _ = writeln!(b, "SET_HEATER_TEMPERATURE HEATER=extruder{n} TARGET={t}");
    } else {
        temperature_line(b, flavor, t, false, Some(slot - 1), "");
    }
}

/// Ooze prevention (`ooze_prevention`, not with a single extruder for several filaments): idle
/// tools wait at a standby temperature (`idle_temperature`, else the print temperature plus
/// `standby_temperature_delta`) and come back to temperature after a tool change (Orca's
/// `OozePrevention`).
fn ooze_prevention(c: &PrintConfig) -> bool {
    crate::tower::flag(c, "ooze_prevention")
        && !crate::tower::flag_or(c, "single_extruder_multi_material", true)
}

/// One nozzle that several filaments share, on a printer that is not a Bambu Lab one: a tool change sets the nozzle
/// to the new filament's temperature itself (a `G4 S0` and a plain `M104` before the change).
fn shared_nozzle_temps(c: &PrintConfig, flavor: GcodeFlavor) -> bool {
    crate::tower::flag_or(c, "single_extruder_multi_material", true)
        && crate::nozzles::extruders(c) <= 1
        && !crate::tower::type1(c)
        && !crate::firmware::bambu_printer(c, flavor)
}

/// The one temperature in `temps`, or None when they differ (or there are none).
fn single_temp(temps: &[i64]) -> Option<i64> {
    let (&first, rest) = temps.split_first()?;
    rest.iter().all(|&t| t == first).then_some(first)
}

/// The temperature `slot` prints at on layer `index`.
fn print_temp(c: &PrintConfig, slot: u8, index: u32) -> f64 {
    let usual = PrintConfig::per_slot(&c.nozzle_temperature, slot, 220.0);
    if index == 0 || usual <= 0.0 {
        first_layer_temp(c, slot)
    } else {
        usual
    }
}

/// `M104`/`M109` for one tool, as Orca's writer (`temperature_line`).
fn tool_temp(b: &mut Vec<u8>, flavor: GcodeFlavor, slot: u8, temp: f64, wait: bool, comment: &str) {
    temperature_line(
        b,
        flavor,
        temp.round(),
        wait,
        Some(slot.max(1) - 1),
        &format!(" ;{comment}"),
    );
}

/// One `M104` for tool `tool` (zero-based) as Orca's `GCodeWriter::set_temperature` writes it with a comment:
/// `M104 S220 T1 ; comment` (`G10 S220 P1` on `RepRapFirmware`).
pub(crate) fn orca_temperature_line(
    b: &mut Vec<u8>,
    flavor: GcodeFlavor,
    tool: usize,
    temp: f64,
    comment: &str,
) {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a nozzle temperature"
    )]
    let t = temp.max(0.0) as u32;
    #[allow(clippy::cast_possible_truncation, reason = "a tool index is small")]
    temperature_line(
        b,
        flavor,
        f64::from(t),
        false,
        Some(tool as u8),
        &format!(" ; {comment}"),
    );
}

/// The standby temperature of `slot` on layer `index`, when ooze prevention sets one.
fn standby_temp(c: &PrintConfig, slot: u8, index: u32) -> Option<f64> {
    let idle = crate::tower::per_slot_raw(c, "idle_temperature", slot, 0.0);
    if idle > 0.0 {
        return Some(idle);
    }
    let delta = c.raw_number("standby_temperature_delta", -5.0);
    (delta != 0.0).then(|| print_temp(c, slot, index) + delta)
}

/// The tool change command (`toolchange_prefix`): `MakerWare` and Sailfish name it differently.
fn toolchange_prefix(flavor: GcodeFlavor) -> &'static str {
    match flavor {
        GcodeFlavor::MakerWare => "M135 T",
        GcodeFlavor::Sailfish => "M108 T",
        _ => "T",
    }
}

/// True when custom G-code selects tool `next` itself (Orca's `custom_gcode_changes_tool`): the last
/// `prefix` that starts a line (after blanks) is followed by `next`.
pub(crate) fn changes_tool(text: &str, prefix: &str, next: i64) -> bool {
    let mut ok = false;
    for line in text.lines() {
        let Some(rest) = line.trim_start().strip_prefix(prefix) else {
            continue;
        };
        let digits: String = rest
            .trim_start()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        if let Ok(n) = digits.parse::<i64>() {
            ok = n == next;
        }
    }
    ok
}

/// The seconds a printer spends on each filament change beyond its moves, kept across the print the
/// way Orca's G-code processor keeps them (2.4.2 `GCodeProcessor::process_T`, Bambu Studio
/// `process_filament_change`): which filament sits in each extruder (`filament_map`, 1-based
/// extruder per filament), so that a change to another filament on the same extruder costs an
/// unload and a load, a change to another extruder costs the switch (`machine_tool_change_time`,
/// or Bambu's name for it, `machine_switch_extruder_time`), plus a load when that extruder is
/// empty or an unload and a load when it last held a different filament. As in Orca, the first
/// unload of the print is free (`extruder_unloaded`). On a printer whose hotends are its tools (the H3C,
/// [`crate::nozzles::hotend_tools`]) each hotend stands for an extruder, from `filament_nozzle_map`, and a
/// swap takes [`crate::nozzles::hotend_change_time`].
#[derive(Clone, Debug)]
pub(crate) struct ChangeClock {
    map: Vec<usize>,
    extruder: Option<usize>,
    filament_of: Vec<Option<usize>>,
    /// No map on a printer with one tool per filament: filament `n` is tool `n`, also when the settings list one
    /// nozzle for every tool.
    per_filament: bool,
    /// The map's entries are hotends (`filament_nozzle_map`), on a printer whose hotends are its tools.
    by_hotend: bool,
    unloaded: bool,
    switch: f64,
    load: f64,
    unload: f64,
}

impl ChangeClock {
    pub(crate) fn new(c: &PrintConfig) -> Self {
        let num = |v: &serde_json::Value| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|t| t.trim().parse().ok()))
        };
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "extruder numbers are small"
        )]
        let map: Vec<usize> = if crate::nozzles::hotend_tools(c) {
            match c.raw.get("filament_nozzle_map") {
                Some(serde_json::Value::Array(a)) => a
                    .iter()
                    .filter_map(num)
                    .map(|v| v.round().max(0.0) as usize)
                    .collect(),
                _ => Vec::new(),
            }
        } else {
            match c.raw.get("filament_map") {
                Some(serde_json::Value::Array(a)) => a
                    .iter()
                    .filter_map(num)
                    .map(|v| (v.round().max(1.0) as usize) - 1)
                    .collect(),
                _ => Vec::new(),
            }
        };
        Self::with_map(c, map)
    }

    /// The clock for a candidate filament map: the extruder (0-based) of each filament, or its hotend on a printer
    /// whose hotends are its tools.
    pub(crate) fn with_map(c: &PrintConfig, map: Vec<usize>) -> Self {
        let by_hotend = crate::nozzles::hotend_tools(c);
        let nozzles = if by_hotend {
            crate::nozzles::hotends(c)
        } else {
            match c.raw.get("nozzle_diameter") {
                Some(serde_json::Value::Array(a)) => a.len(),
                _ => 1,
            }
        };
        let switch = if by_hotend {
            crate::nozzles::hotend_change_time(c)
        } else {
            match c.raw.get("machine_tool_change_time") {
                Some(_) => c.raw_number("machine_tool_change_time", 0.0),
                None => c.raw_number("machine_switch_extruder_time", 0.0),
            }
        };
        Self {
            by_hotend,
            per_filament: map.is_empty() && crate::nozzles::tool_per_filament(c),
            map,
            extruder: None,
            filament_of: vec![None; nozzles.max(1)],
            unloaded: true,
            switch: switch.max(0.0),
            load: c.raw_number("machine_load_filament_time", 0.0).max(0.0),
            unload: c.raw_number("machine_unload_filament_time", 0.0).max(0.0),
        }
    }

    /// The state mid print: `tool` (1-based) active, and with a filament map the filament each nozzle
    /// holds (`held`, 1-based, 0 for none).
    pub(crate) fn seed(&mut self, tool: u8, held: &[u8], map: Option<&crate::nozzles::Map>) {
        let f = usize::from(tool.max(1) - 1);
        if let Some(map) = map {
            for &h in held.iter().filter(|&&h| h != 0) {
                let e = if self.by_hotend {
                    map.nozzle_of(h)
                } else {
                    map.extruder_of(h)
                }
                .min(self.filament_of.len().saturating_sub(1));
                if let Some(s) = self.filament_of.get_mut(e) {
                    *s = Some(usize::from(h - 1));
                }
            }
        }
        let e = self.extruder_of(f);
        self.hold(e);
        if let Some(s) = self.filament_of.get_mut(e) {
            *s = Some(f);
        }
        self.extruder = Some(e);
        self.unloaded = false;
    }

    /// Room for tool `e` (0-based) in the state, on a printer with one tool per filament.
    fn hold(&mut self, e: usize) {
        if self.filament_of.len() <= e {
            self.filament_of.resize(e + 1, None);
        }
    }

    /// The extruder (0-based) that prints filament `f` (0-based): its `filament_map` entry, else
    /// one extruder per filament on a tool changer, else the one nozzle.
    fn extruder_of(&self, f: usize) -> usize {
        if self.per_filament {
            return f;
        }
        let n = self.filament_of.len();
        self.map
            .get(f)
            .copied()
            .unwrap_or(if n > 1 { f } else { 0 })
            .min(n - 1)
    }

    /// Seconds the firmware spends switching to filament `next` (0-based), and the new state.
    pub(crate) fn change(&mut self, next: usize) -> f64 {
        let e = self.extruder_of(next);
        self.hold(e);
        let prev = self.extruder;
        let held = prev.and_then(|p| self.filament_of.get(p).copied().flatten());
        if held == Some(next) {
            return 0.0;
        }
        let mut t = 0.0;
        let mut load = |clock: &mut Self, unload_first: bool| {
            if unload_first && !clock.unloaded {
                t += clock.unload;
            }
            clock.unloaded = false;
            t += clock.load;
            if let Some(s) = clock.filament_of.get_mut(e) {
                *s = Some(next);
            }
        };
        match prev {
            Some(p) if p == e => load(self, true),
            None => {
                self.extruder = Some(e);
                load(self, false);
            }
            Some(_) => {
                self.extruder = Some(e);
                match self.filament_of.get(e).copied().flatten() {
                    None => load(self, false),
                    Some(f) if f != next => load(self, true),
                    Some(_) => {}
                }
                t += self.switch;
            }
        }
        t
    }
}

/// The fixed seconds of every counted change of every layer, in print order, from one
/// [`ChangeClock`] run over the whole print: `[layer index][change number in the layer]`. A change
/// is counted where the layer writer counts one (the path's tool differs from the tool in the
/// nozzle, which the layer's first path sets without a change when nothing is loaded yet).
fn change_times(out: &SliceOutput, c: &PrintConfig) -> Vec<Vec<f64>> {
    let mut clock = ChangeClock::new(c);
    // An output that starts mid print (a shard) starts with what the nozzles hold there, so its changes
    // cost what they cost in the whole print.
    if let Some(first) = out.layers.first().filter(|l| l.start_tool != 0) {
        clock.seed(first.start_tool, &first.held_before, out.filament_map.as_ref());
    }
    let mut tool = 0u8;
    out.layers
        .iter()
        .map(|l| {
            if l.start_tool != 0 {
                tool = l.start_tool;
            }
            let mut v = Vec::new();
            for p in &l.paths {
                if p.tool != tool {
                    if tool != 0 {
                        v.push(clock.change(usize::from(p.tool.max(1) - 1)));
                    } else {
                        clock.change(usize::from(p.tool.max(1) - 1));
                    }
                    tool = p.tool;
                }
            }
            v
        })
        .collect()
}

/// Seconds a tool change takes beyond the print moves: `fixed` from the [`ChangeClock`] (when the
/// prepass has an entry for this change, else the stateless rule: unload and load on one nozzle,
/// the switch time on more), plus the moves and dwells of the change G-code written for it
/// (`text`). `start` is where the nozzle is (X, Y) and `z` its height.
fn tool_change_time(
    c: &PrintConfig,
    fixed: Option<f64>,
    text: &[u8],
    start: Option<[f64; 2]>,
    z: f64,
) -> f64 {
    let fixed = fixed.unwrap_or_else(|| {
        let mut clock = ChangeClock::new(c);
        if clock.filament_of.len() > 1 || clock.per_filament {
            clock.switch
        } else {
            clock.change(0);
            clock.unloaded = false;
            clock.change(1)
        }
    });
    fixed.max(0.0) + gcode_text_time(c, text, start, z)
}

/// Seconds to run a piece of G-code: its G0/G1/G2/G3 moves through the motion model (straight
/// lines for arcs), and its `G4` dwells. Positions start at `start`, absolute unless `G91`.
fn gcode_text_time(c: &PrintConfig, text: &[u8], start: Option<[f64; 2]>, z: f64) -> f64 {
    let text = String::from_utf8_lossy(text);
    let lim = crate::motion::Limits::from_config(c);
    let accel = crate::motion::travel_accel(c);
    let r_accel = crate::motion::retract_accel(c);
    let mut pos = [start.map_or(0.0, |p| p[0]), start.map_or(0.0, |p| p[1]), z];
    let (mut relative, mut feed) = (false, c.travel_speed.max(1.0));
    let mut moves: Vec<crate::motion::Move> = Vec::new();
    let mut dwell = 0.0;
    let run = |moves: &mut Vec<crate::motion::Move>| -> f64 {
        if moves.is_empty() {
            return 0.0;
        }
        let t = match &lim {
            Some(l) => crate::motion::time(moves, l),
            None => moves
                .iter()
                .map(|m| {
                    let d = m.d.iter().map(|v| v * v).sum::<f64>().sqrt();
                    d / m.feed.max(0.1)
                })
                .sum(),
        };
        moves.clear();
        t
    };
    for line in text.lines() {
        let code = line.split(';').next().unwrap_or("").trim();
        let mut words = code.split_ascii_whitespace();
        let Some(cmd) = words.next() else { continue };
        let arg = |w: &str, k: char| w.strip_prefix(k).and_then(|v| v.parse::<f64>().ok());
        match cmd {
            "G90" => relative = false,
            "G91" => relative = true,
            "G4" | "M400" => {
                // Orca's processor waits `S` seconds plus `P` milliseconds on both.
                dwell += run(&mut moves);
                for w in words {
                    if let Some(v) = arg(w, 'S') {
                        dwell += v;
                    } else if let Some(v) = arg(w, 'P') {
                        dwell += v / 1000.0;
                    }
                }
            }
            "G0" | "G1" | "G2" | "G3" => {
                let mut d = [0.0f64; 4];
                for w in words {
                    for (i, k) in ['X', 'Y', 'Z'].iter().enumerate() {
                        if let (Some(v), Some(p)) = (arg(w, *k), pos.get_mut(i)) {
                            let to = if relative { *p + v } else { v };
                            if let Some(slot) = d.get_mut(i) {
                                *slot = to - *p;
                            }
                            *p = to;
                        }
                    }
                    if let Some(v) = arg(w, 'E') {
                        d[3] = v;
                    }
                    if let Some(v) = arg(w, 'F') {
                        feed = (v / 60.0).max(0.1);
                    }
                }
                if d.iter().any(|v| v.abs() > 1e-9) {
                    let e_only = d[0].abs() + d[1].abs() + d[2].abs() < 1e-9;
                    moves.push(crate::motion::Move {
                        d,
                        feed,
                        accel: if e_only { r_accel } else { accel },
                        jerk_xy: 0.0,
                    });
                }
            }
            _ => {}
        }
    }
    dwell + run(&mut moves)
}

/// The start of a resumed print. The plate was sliced whole, so walls and
/// infill line up with what is already on the bed. Heats, homes X and Y, and
/// does not home Z or draw a purge line. Z is left as the printer has it: the
/// first layer chunk moves to an absolute Z, so the printer must know its Z
/// (motors still on, or set by the host) before this starts.
fn resume_header(
    out: &SliceOutput,
    base: &PrintConfig,
    flavor: GcodeFlavor,
    first: &LayerPaths,
    declare_z: Option<f64>,
) -> Result<Vec<u8>, crate::error::Error> {
    let mut b = Vec::with_capacity(512);
    let lc = out.config_at(base, first.cfg);
    // The tool that is active when the resumed layer starts (0 means the first).
    let active = first.start_tool.max(1);
    let temp = PrintConfig::per_slot(&lc.nozzle_temperature, active, 220.0);
    let bed = lc.hot_plate_temp;
    let bottom = f64::from(first.z) - f64::from(first.height);
    let _ = writeln!(b, "; generated by SlicerX sx-core {}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(b, "; flavor: {flavor:?}");
    let _ = writeln!(
        b,
        "; resume from layer {} of {} (0-based {}), print surface at Z{:.3}",
        first.index + 1,
        out.layer_count,
        first.index,
        bottom
    );
    let _ = writeln!(b, "; total layer number: {}", out.layer_count);
    let _ = writeln!(b, "M140 S{}", bed.round());
    // Klipper stops at a heater the printer does not have, so filaments that share one nozzle get none of their own
    // there. With a nozzle each, a layer that starts on a later tool names it: the printer is still on the first one.
    let klipper = flavor == GcodeFlavor::Klipper;
    let one_heater = klipper
        && crate::tower::flag_or(base, "single_extruder_multi_material", true)
        && crate::nozzles::extruders(base) <= 1;
    let heated = (klipper && !one_heater && active > 1).then(|| active - 1);
    temperature_line(&mut b, flavor, temp.round(), false, heated, "");
    // Every other tool the plate uses heats to its own temperature too.
    let prints = plate_prints(out);
    for slot in 1..=out.tool_count.max(1) {
        if slot != active && !one_heater && prints_slot(&prints, slot) {
            resume_tool_temp(
                &mut b,
                flavor,
                slot,
                PrintConfig::per_slot(&lc.nozzle_temperature, slot, 220.0),
            );
        }
    }
    if flavor == GcodeFlavor::Klipper {
        let _ = writeln!(b, "SET_PRINT_STATS_INFO TOTAL_LAYER={}", out.layer_count);
    }
    // Homing X and Y with the nozzle low drags it through the failed part, so lift
    // first, by a relative move that needs the printer to know its Z. A declared Z
    // is set before the lift, since the nozzle really is at that height.
    let mut headroom = RESUME_LIFT_MM;
    if let Some(z) = declare_z {
        let _ = writeln!(
            b,
            "; Z is declared, not homed: the nozzle must be at Z{z:.3} by hand before this starts"
        );
        if flavor == GcodeFlavor::Klipper {
            let _ = writeln!(b, "SET_KINEMATIC_POSITION Z={z:.3}");
        } else {
            let _ = writeln!(b, "G92 Z{z:.3}");
        }
        headroom = headroom.min((base.printable_height - z).max(0.0));
    }
    if headroom > 0.0 {
        let _ = writeln!(
            b,
            "; lift before homing X and Y\nG91\nG1 Z{headroom:.1} F600\nG90"
        );
    }
    // The profile's own start, made safe for a resume, when it has one that can be
    // (a firmware macro cannot): it homes X and Y and heats, as the built-in lines do.
    let mut ctx = crate::customgcode::context(base, out);
    ctx.set_num("layer_num", f64::from(first.index));
    ctx.set_num("layer_z", f64::from(first.z));
    if let Some(start) = crate::customgcode::resume_start(base, &ctx, bottom).map_err(custom_error)? {
        {
            b.extend_from_slice(b"; profile start G-code, without homing Z, probing or purging\n");
            push_lines(&mut b, &start);
            if !sets_temperature(&start) {
                let _ = writeln!(b, "M190 S{}", bed.round());
                temperature_line(&mut b, flavor, temp.round(), true, heated, "");
            }
        }
    } else {
        {
            b.extend_from_slice(b"G28 X Y\n");
            let _ = writeln!(b, "M190 S{}", bed.round());
            temperature_line(&mut b, flavor, temp.round(), true, heated, "");
        }
    }
    b.extend_from_slice(&e_mode_line(base, flavor));
    b.extend_from_slice(fan_cmd(flavor, 0).as_bytes());
    for slot in 1..=out.tool_count.max(1) {
        let pa = lc.pressure_advance_for(slot);
        if pa > 0.0 {
            pressure_advance(&mut b, flavor, slot, pa);
        }
    }
    Ok(b)
}

/// Sets pressure advance for a 1-based slot in the flavor's own command.
fn pressure_advance(b: &mut Vec<u8>, flavor: GcodeFlavor, slot: u8, value: f64) {
    let scaled = e_units(value);
    match flavor {
        GcodeFlavor::Klipper => {
            b.extend_from_slice(b"SET_PRESSURE_ADVANCE ADVANCE=");
            put_fixed(b, scaled, 5);
            if slot > 1 {
                b.extend_from_slice(b" EXTRUDER=extruder");
                put_int(b, i64::from(slot - 1));
            }
        }
        GcodeFlavor::RepRapFirmware => {
            b.extend_from_slice(b"M572 D");
            put_int(b, i64::from(slot - 1));
            b.extend_from_slice(b" S");
            put_fixed(b, scaled, 5);
        }
        GcodeFlavor::Repetier => {
            // Repetier's M233: X is the quadratic term, Y the linear; both take the value.
            b.extend_from_slice(b"M233 X");
            put_fixed(b, scaled, 5);
            b.extend_from_slice(b" Y");
            put_fixed(b, scaled, 5);
        }
        _ => {
            b.extend_from_slice(b"M900 K");
            put_fixed(b, scaled, 5);
            if slot > 1 {
                b.extend_from_slice(b" T");
                put_int(b, i64::from(slot - 1));
            }
        }
    }
    b.push(b'\n');
}

/// The end sequence followed by the marker that [`crate::firmware::finalize`] turns into
/// the statistics footer.
fn footer(out: &SliceOutput, c: &PrintConfig, flavor: GcodeFlavor) -> Result<Vec<u8>, String> {
    let mut b = footer_body(out, c, flavor)?;
    b.extend_from_slice(
        crate::firmware::footer_marker(c, out.tool_count, out.layer_count, flavor).as_bytes(),
    );
    Ok(b)
}

/// The print's closing retraction: Orca wipes along the last path while it retracts, when the filament wipes.
/// `off` is the nozzle offset the last layer's moves were written less. `accel` gives the wipe's acceleration line.
fn closing_retract(
    b: &mut Vec<u8>,
    style: Retraction,
    (rc, c): (&PrintConfig, &PrintConfig),
    (last, off): (&LayerPaths, Point),
    accel: &mut dyn FnMut() -> String,
) {
    let tail = last.wipe_tail();
    if rc.retraction_length > 0.0
        && rc.wipe
        && !style.firmware
        && let Some(&at) = tail.points.last()
    {
        let speed = if tail.speed_mm_s > 0.0 {
            feed(f64::from(tail.speed_mm_s))
        } else {
            -1
        };
        retract_wiping(
            b,
            style,
            (rc, c),
            (at, &tail.points, tail.forward),
            (e_units(rc.retraction_length), feed(rc.retraction_speed)),
            speed,
            off,
            accel,
        );
    } else if rc.retraction_length > 0.0 {
        b.extend_from_slice(b"G1 E-");
        put_fixed(b, e_units(rc.retraction_length), 5);
        b.extend_from_slice(b" F");
        put_int(b, feed(rc.retraction_speed));
        b.push(b'\n');
    }
}

fn footer_body(out: &SliceOutput, c: &PrintConfig, flavor: GcodeFlavor) -> Result<Vec<u8>, String> {
    let mut b = Vec::with_capacity(256);
    let top = out.layers.last().map_or(0.0, |l| f64::from(l.z));
    let park = (top + 10.0).min(c.printable_height.max(top));
    b.extend_from_slice(b"; end\n");
    if absolute_e_mode(c) {
        // The layers are absolute from their own reset; so is the closing retract.
        b.extend_from_slice(e_reset_line(flavor));
    }
    // The last filament's own retraction, when it overrides the printer's.
    let last_tool = out
        .layers
        .iter()
        .rev()
        .find_map(|l| l.paths.last())
        .map_or(1, |p| p.tool.max(1));
    let rc = c.for_filament(last_tool);
    let style = Retraction::of(c, flavor);
    // When the last layer ends with its timelapse block, it made the closing retraction before the block (the
    // head is parked off the part now).
    let done = out
        .layers
        .last()
        .is_some_and(|l| crate::timelapse::ends_print_with_block(c, flavor, l, out.prime_tower.is_some()));
    if !done && let Some(l) = out.layers.last() {
        // The wipe goes out with the offset the last layer's moves ended on.
        let lc = out.config_at(c, l.cfg);
        let off = crate::griffin::end_offset(lc, flavor, l);
        // The last layer's wipe, against what its last path left in effect.
        let slot = lc.for_slot(last_tool);
        let mut accel = || {
            if !crate::motion::accel_enabled(lc) {
                return String::new();
            }
            let mut motion = crate::motion::Motion::new(&slot, flavor, l.local == 0);
            let mut state = crate::motion::Written {
                accel: l.paths.last().map_or(0, |p| motion.print_accel(p.feature)),
                ..Default::default()
            };
            motion.wipe_lines(&mut state)
        };
        closing_retract(&mut b, style, (&rc, c), (l, off), &mut accel);
    }
    let mut ctx = crate::customgcode::context(c, out);
    ctx.set_num("layer_num", f64::from(out.layer_count.saturating_sub(1)));
    ctx.set_num("layer_z", top);
    // the end reads the filament in the nozzle
    ctx.set_num("current_extruder", f64::from(last_tool - 1));
    ctx.extruder = usize::from(last_tool - 1);
    if flavor.is_ultimaker() {
        // Cura's end: the firmware parks the head and cools the nozzles itself.
        let end = crate::customgcode::render(c, &ctx, "machine_end_gcode")?.unwrap_or_default();
        b.extend_from_slice(crate::griffin::end(&end, absolute_e_mode(c)).as_bytes());
        postamble(&mut b, c, flavor);
        return Ok(b);
    }
    if let Some(end) = crate::customgcode::render(c, &ctx, "machine_end_gcode")? {
        // Orca turns the part fan off before the profile's end G-code.
        b.extend_from_slice(fan_cmd(flavor, 0).as_bytes());
        if crate::tower::flag(c, "auxiliary_fan") {
            b.extend_from_slice(b"M106 P2 S0\n");
        }
        // bambu firmware takes m981 s0 as the last layer done, whatever the detector setting
        if crate::firmware::bambu_printer(c, flavor) {
            b.extend_from_slice(b"M981 S0 P20000 ; close spaghetti detector\n");
        }
        b.extend_from_slice(b";TYPE:Custom\n");
        // the end runs the filament end of the filament in the nozzle on a shared nozzle, else of each filament the
        // plate prints with: one it never printed has nothing to end
        let ends: Vec<u8> = if crate::tower::flag(c, "single_extruder_multi_material") {
            vec![last_tool]
        } else {
            let prints = plate_prints(out);
            (1..=out.tool_count.max(1))
                .filter(|&slot| prints_slot(&prints, slot))
                .collect()
        };
        for slot in ends {
            let mut fctx = ctx.clone();
            fctx.set_num("filament_extruder_id", f64::from(slot - 1));
            fctx.extruder = usize::from(slot - 1);
            if let Some(f) = crate::customgcode::render_slot(c, &fctx, "filament_end_gcode", slot)? {
                b.extend_from_slice(f.as_bytes());
                if !f.ends_with('\n') {
                    b.push(b'\n');
                }
            }
        }
        b.extend_from_slice(end.as_bytes());
        if !end.ends_with('\n') {
            b.push(b'\n');
        }
        postamble(&mut b, c, flavor);
        return Ok(b);
    }
    b.extend_from_slice(b"G1 Z");
    #[allow(clippy::cast_possible_truncation, reason = "z in thousandths fits in i64")]
    put_fixed(&mut b, (park * 1000.0).round() as i64, 3);
    b.extend_from_slice(b" F600\n");
    temperature_line(&mut b, flavor, 0.0, false, None, "");
    b.extend_from_slice(b"M140 S0\n");
    b.extend_from_slice(match flavor {
        GcodeFlavor::MakerWare | GcodeFlavor::Sailfish => b"M127\n".as_slice(),
        _ => b"M107\n".as_slice(),
    });
    b.extend_from_slice(b"M84\n");
    postamble(&mut b, c, flavor);
    Ok(b)
}

/// What Orca writes after the end G-code: the 100 percent progress line of `MakerWare` and `Sailfish`
/// (`GCodeWriter::update_progress`) and Machinekit's end of program (`GCodeWriter::postamble`).
fn postamble(b: &mut Vec<u8>, c: &PrintConfig, flavor: GcodeFlavor) {
    if progress_flavor(c, flavor) {
        b.extend_from_slice(b"M73 P100\n");
    }
    if flavor == GcodeFlavor::Machinekit {
        b.extend_from_slice(b"M2 ; end of program\n");
    }
}

/// `GCode::change_layer`'s progress line: `M73 P`, the layer's index over the layer count, rounded, below 100.
fn layer_progress(b: &mut Vec<u8>, c: &PrintConfig, flavor: GcodeFlavor, index: u32, count: u32) {
    if progress_flavor(c, flavor) && count > 0 {
        let pct = ((100.0 * f64::from(index) / f64::from(count)) + 0.5)
            .floor()
            .min(99.0);
        let _ = writeln!(b, "M73 P{pct}");
    }
}

/// The last filament a block of G-code selects: its last line that is `T` and a number under 255
/// (Bambu's `T255` and `T1000` select none), zero-based.
fn last_filament(text: &str) -> Option<u8> {
    text.lines()
        .rev()
        .filter_map(|l| l.trim().strip_prefix('T')?.trim().parse::<u32>().ok())
        .find(|n| *n < 255)
        .and_then(|n| u8::try_from(n).ok())
}

/// `MakerWare` and `Sailfish` get a progress percentage at each layer change unless `disable_m73` is on.
fn progress_flavor(c: &PrintConfig, flavor: GcodeFlavor) -> bool {
    matches!(flavor, GcodeFlavor::MakerWare | GcodeFlavor::Sailfish)
        && !crate::firmware::truthy(c, "disable_m73")
}

#[allow(clippy::cast_possible_truncation, reason = "feedrates are small")]
fn feed(mm_s: f64) -> i64 {
    (mm_s * 60.0).round() as i64
}

#[allow(clippy::cast_possible_truncation, reason = "extrusion per move is small")]
fn e_units(mm: f64) -> i64 {
    (mm * 1e5).round() as i64
}

#[allow(clippy::cast_precision_loss, reason = "retraction units are small")]
fn e_mm(units: i64) -> f64 {
    units as f64 / 1e5
}

/// What every layer of one file reads the same: the template context of the file's settings, and each
/// config's filament views (`PrintConfig::for_filament`, a copy of the whole config when the filament has
/// retraction settings of its own). Each is worked out the first time a layer asks for it.
struct Shared<'c> {
    out: &'c SliceOutput,
    base: &'c PrintConfig,
    /// `customgcode::context` of the base settings.
    ctx: std::sync::OnceLock<template::Context<'c>>,
    /// `customgcode::context` per config index (`LayerPaths::cfg`), for the extrusion role hooks.
    role_ctx: Vec<std::sync::OnceLock<template::Context<'c>>>,
    /// Per config index and 1-based slot.
    filaments: Vec<Vec<std::sync::OnceLock<std::borrow::Cow<'c, PrintConfig>>>>,
    /// The fixed seconds of each layer's tool changes in order (`change_times`).
    change_fixed: Vec<Vec<f64>>,
    /// On a printer whose hotends are its tools ([`crate::nozzles::hotend_tools`]): per filament (0-based), the
    /// layer index and path index of the last path it prints, or none when it prints nothing. Empty on other printers.
    last_use: Vec<Option<(u32, usize)>>,
    /// Per filament (0-based), whether any path of the plate prints with it ([`plate_prints`]).
    prints: Vec<bool>,
    /// Whether the plate's first layer is in the nozzle wrap check corner
    /// ([`crate::customgcode::in_head_wrap_detect_zone`]), worked out once.
    wrap_corner: std::sync::OnceLock<bool>,
}

impl<'c> Shared<'c> {
    fn new(out: &'c SliceOutput, base: &'c PrintConfig) -> Self {
        let slots = usize::from(out.tool_count.max(1));
        let configs = out.configs.len() + 1;
        Self {
            out,
            base,
            ctx: std::sync::OnceLock::new(),
            role_ctx: (0..configs).map(|_| std::sync::OnceLock::new()).collect(),
            filaments: (0..configs)
                .map(|_| (0..slots).map(|_| std::sync::OnceLock::new()).collect())
                .collect(),
            change_fixed: if out.tool_count > 1 {
                change_times(out, base)
            } else {
                Vec::new()
            },
            last_use: if crate::nozzles::hotend_tools(base) {
                last_use(out, slots)
            } else {
                Vec::new()
            },
            prints: plate_prints(out),
            wrap_corner: std::sync::OnceLock::new(),
        }
    }

    /// Whether the plate's first layer is in the nozzle wrap check corner, as the templates read it.
    fn in_wrap_corner(&self) -> bool {
        *self
            .wrap_corner
            .once(|| crate::customgcode::in_head_wrap_detect_zone(self.base, self.out))
    }

    /// A copy of `customgcode::context(base, out)`.
    fn context(&self) -> template::Context<'c> {
        self.ctx
            .once(|| crate::customgcode::context(self.base, self.out))
            .clone()
    }

    /// A copy of `customgcode::context(out.config_at(base, cfg), out)`.
    fn role_context(&self, cfg: u16) -> template::Context<'c> {
        let c = self.out.config_at(self.base, cfg);
        let work = || crate::customgcode::context(c, self.out);
        if let Some(cell) = self.role_ctx.get(usize::from(cfg)) {
            cell.once(work).clone()
        } else {
            work()
        }
    }

    /// `out.config_at(base, cfg).for_filament(slot)`.
    fn filament(&self, cfg: u16, slot: u8) -> std::borrow::Cow<'_, PrintConfig> {
        let c = self.out.config_at(self.base, cfg);
        let cell = self
            .filaments
            .get(usize::from(cfg))
            .and_then(|v| v.get(usize::from(slot.max(1) - 1)));
        if let Some(cell) = cell {
            std::borrow::Cow::Borrowed(&**cell.once(|| c.for_filament(slot)))
        } else {
            c.for_filament(slot)
        }
    }
}

/// Orca slows a layer down and sets its fan from the layer's G-code as written
/// (`CoolingBuffer::parse_layer_gcode`, `calculate_layer_slowdown`, `apply_layer_cooldown`): its travels, the
/// retractions it really makes, wipes, and custom G-code inside the layer (a timelapse shot on a bed slinger)
/// all count, where the paths' model of a layer only estimates them. Each layer short enough for the slowdown
/// or the fan to respond is written once and timed the way the cooling buffer times it; the slowdown is then
/// worked out again from the layer's speeds before it, with the time the written layer spends beyond the
/// model, which the fan reads too. That time does not depend on the paths' speeds. The G-code and the
/// preview both use the settled layers.
///
/// A support-only layer slows down together with the object layer printed right after it, one cooling unit
/// (`settle_units`). `beside` holds the layers just below and just above a range when they were sliced for it,
/// so a range that starts or ends inside such a pair settles its own layer from both.
pub(crate) fn settle_cooling(
    out: &mut SliceOutput,
    config: &PrintConfig,
    beside: (Option<&SliceOutput>, Option<&SliceOutput>),
) {
    type Settled = (Option<LayerPaths>, f32, Option<LayerChunk>);
    let flavor = config.gcode_flavor;
    let settled: Vec<Option<Settled>> = {
        let shared = Shared::new(out, config);
        let view: &SliceOutput = out;
        let mut settled = par::map(&view.layers, |l| {
            if l.paths.is_empty() {
                return None;
            }
            let c = view.config_at(config, l.cfg);
            let fc = shared.filament(l.cfg, crate::paths::first_slot(l));
            let planned = crate::paths::cooling_time(l, &fc);
            if planned > 2.0 * c.slow_down_layer_time.max(c.fan_cooling_layer_time) + 30.0 {
                return None;
            }
            let chunk = emit_layer(l, view, config, flavor, false, &[], &shared);
            if chunk.error.is_some() {
                return None;
            }
            // A layer that goes on from where the layer below ended (a spiral layer, or a loop that starts on
            // the last one's end) writes no move to its start: the cooling time counts its first extrusion
            // from where the writer has the nozzle.
            let start = chunk.start;
            debug_assert!(
                start.is_some() || crate::cooling::moves_before_first_extrusion(&chunk.bytes),
                "layer {} extrudes before any move to its start, so its cooling time counts from the origin",
                l.index
            );
            // A tool change before the layer's first extrusion counts as well, from where it starts.
            let beyond =
                crate::cooling::written_time(&chunk.bytes, absolute_e_mode(c), start, chunk.change_at)
                    - planned;
            let relaid = crate::paths::recool(l, c, &fc, beyond);
            #[allow(clippy::cast_possible_truncation, reason = "layer times are small")]
            let (planned, beyond) = (planned as f32, beyond as f32);
            // The layer as written stands when neither its speeds nor its fan change.
            let slot = crate::paths::first_slot(l);
            let same = relaid.is_none()
                && layer_fan(c, l.local, planned, slot) == layer_fan(c, l.local, planned + beyond, slot);
            // Kept for the writer, a chunk gives back the room reserved for it, so the written layers wait for
            // the writer at their own size.
            Some((
                relaid,
                beyond,
                same.then(|| {
                    let mut chunk = chunk;
                    chunk.bytes.shrink_to_fit();
                    chunk
                }),
            ))
        });
        settle_units(view, config, beside, &mut settled, &shared);
        settled
    };
    for (l, s) in out.layers.iter_mut().zip(settled) {
        if let Some((relaid, beyond, chunk)) = s {
            if let Some(m) = relaid {
                *l = m;
            }
            l.cooling_extra_s = beyond;
            l.written = chunk.map(std::sync::Arc::new);
        }
    }
}

/// A layer of [`settle_cooling`] as it settled on its own: its new paths (None when they stay), the seconds
/// the written layer takes beyond the paths' model, and its G-code when nothing changed.
type SettledLayer = (Option<LayerPaths>, f32, Option<LayerChunk>);

/// One layer of a cooling unit: the output that holds it, the layer, and its index in the range being settled
/// (None for a layer beside the range).
type UnitLayer<'a> = (&'a SliceOutput, &'a LayerPaths, Option<usize>);

/// Whether `support` and `object`, printed one after the other, form one cooling unit: a support-only layer
/// between two object layers (an independent support layer height; never a raft layer) and the object layer
/// right after it, slowed with the same settings.
fn cooling_unit(config: &PrintConfig, support: &UnitLayer<'_>, object: &UnitLayer<'_>) -> bool {
    let (sc, oc) = (
        support.0.config_at(config, support.1.cfg),
        object.0.config_at(config, object.1.cfg),
    );
    let outer = crate::paths::keeps_outer_wall;
    crate::paths::support_only(support.1)
        && !object.1.paths.is_empty()
        && !crate::paths::support_only(object.1)
        && object.1.local == support.1.local + 1
        && support.1.local >= crate::raft::layers_asked(sc)
        && sc.slow_down_for_layer_cooling
        && oc.slow_down_for_layer_cooling
        && sc
            .slow_down_layer_time
            .total_cmp(&oc.slow_down_layer_time)
            .is_eq()
        && sc.slow_down_min_speed.total_cmp(&oc.slow_down_min_speed).is_eq()
        && outer(sc) == outer(oc)
}

/// What a layer of a cooling unit takes as written beyond the paths' model of it.
#[derive(Clone, Copy)]
enum Beyond {
    /// Too long for the slowdown or the fan to respond: never slowed, and it stays as it is.
    Long,
    /// The seconds beyond the model.
    Secs(f64),
}

/// [`Beyond`] for a layer, as [`settle_cooling`] works it out; None when the layer cannot be written.
fn written_beyond(l: &LayerPaths, view: &SliceOutput, config: &PrintConfig) -> Option<Beyond> {
    let c = view.config_at(config, l.cfg);
    let fc = c.for_filament(crate::paths::first_slot(l));
    let planned = crate::paths::cooling_time(l, &fc);
    if planned > 2.0 * c.slow_down_layer_time.max(c.fan_cooling_layer_time) + 30.0 {
        return Some(Beyond::Long);
    }
    let shared = Shared::new(view, config);
    let chunk = emit_layer(l, view, config, config.gcode_flavor, false, &[], &shared);
    if chunk.error.is_some() {
        return None;
    }
    Some(Beyond::Secs(
        crate::cooling::written_time(&chunk.bytes, absolute_e_mode(c), chunk.start, chunk.change_at)
            - planned,
    ))
}

/// Settles each cooling unit of a support-only layer and the object layer after it (`cooling_unit`) together:
/// one slowdown over both from their speeds before it, with their summed time held to the target once
/// (`paths::recool_unit`). `settled` holds what each layer of the range settled to on its own; a unit's layers
/// in the range take the unit's result instead. The layers in `beside` are only read.
/// The filament view of a cooling unit's layer `u` with its settings `c`: a layer of the range reads the view the
/// range shares; a layer beside it makes its own.
fn unit_filament<'a>(
    shared: &'a Shared<'_>,
    u: &UnitLayer<'_>,
    c: &'a PrintConfig,
) -> std::borrow::Cow<'a, PrintConfig> {
    match u.2 {
        Some(_) => shared.filament(u.1.cfg, crate::paths::first_slot(u.1)),
        None => c.for_filament(crate::paths::first_slot(u.1)),
    }
}

fn settle_units(
    out: &SliceOutput,
    config: &PrintConfig,
    beside: (Option<&SliceOutput>, Option<&SliceOutput>),
    settled: &mut [Option<SettledLayer>],
    shared: &Shared<'_>,
) {
    let below = beside.0.and_then(|b| b.layers.last().map(|l| (b, l, None)));
    let above = beside.1.and_then(|a| a.layers.first().map(|l| (a, l, None)));
    let layers: Vec<UnitLayer<'_>> = below
        .into_iter()
        .chain(out.layers.iter().enumerate().map(|(i, l)| (out, l, Some(i))))
        .chain(above)
        .collect();
    let units: Vec<[UnitLayer<'_>; 2]> = layers
        .windows(2)
        .filter_map(|w| match w {
            [s, o] if cooling_unit(config, s, o) => Some([*s, *o]),
            _ => None,
        })
        .collect();
    if units.is_empty() {
        return;
    }
    // Per unit layer: what it takes beyond the model, or None when its unit is left as its layers settled alone.
    let beyond = |u: &UnitLayer<'_>| -> Option<Beyond> {
        match u.2.map(|i| settled.get(i).and_then(Option::as_ref)) {
            Some(Some(s)) => Some(Beyond::Secs(f64::from(s.1))),
            Some(None) => {
                let c = u.0.config_at(config, u.1.cfg);
                let fc = shared.filament(u.1.cfg, crate::paths::first_slot(u.1));
                let long = crate::paths::cooling_time(u.1, &fc)
                    > 2.0 * c.slow_down_layer_time.max(c.fan_cooling_layer_time) + 30.0;
                long.then_some(Beyond::Long)
            }
            None => written_beyond(u.1, u.0, config),
        }
    };
    // What each unit's layers settle to instead of what they settled to alone (None: keep that).
    let results: Vec<Option<[Option<SettledLayer>; 2]>> = crate::par::map(&units, |unit| {
        let [s, o] = unit;
        let (bs, bo) = (beyond(s)?, beyond(o)?);
        let (sc, oc) = (s.0.config_at(config, s.1.cfg), o.0.config_at(config, o.1.cfg));
        let (sf, of) = (unit_filament(shared, s, sc), unit_filament(shared, o, oc));
        let secs = |b: Beyond| match b {
            Beyond::Long => 0.0,
            Beyond::Secs(t) => t,
        };
        let extra = secs(bs) + secs(bo);
        let relaid = crate::paths::recool_unit((s.1, sc, &sf), (o.1, oc, &of), oc, extra);
        let mut k = 0;
        Some([(s, bs), (o, bo)].map(|(u, b)| {
            let mine = relaid.as_ref().and_then(|r| r.get(k));
            k += 1;
            // A layer too long to respond was never slowed and stays as it is.
            let Beyond::Secs(b) = b else { return None };
            #[allow(clippy::cast_possible_truncation, reason = "layer times are small")]
            let b = b as f32;
            let kept =
                u.2.and_then(|i| settled.get(i))
                    .is_some_and(|own| own.as_ref().is_some_and(|own| own.0.is_none()));
            match mine {
                Some(m) => Some((Some(m.clone()), b, None)),
                // Unchanged: as it settled on its own when that left its speeds, else back at them.
                None if kept => None,
                None => Some((None, b, None)),
            }
        }))
    });
    for (unit, r) in units.iter().zip(results) {
        let Some(r) = r else { continue };
        for (u, s) in unit.iter().zip(r) {
            if let (Some(i), Some(s)) = (u.2, s)
                && let Some(slot) = settled.get_mut(i)
            {
                *slot = Some(s);
            }
        }
    }
}

/// Per filament (0-based, one per slot), whether any path of the plate prints with it. A filament the plate never
/// uses gets no temperature of its own: its hotend stays where the start G-code left it.
pub(crate) fn plate_prints(out: &SliceOutput) -> Vec<bool> {
    let mut prints = vec![false; usize::from(out.tool_count.max(1))];
    for p in out.layers.iter().flat_map(|l| &l.paths) {
        if let Some(slot) = prints.get_mut(usize::from(p.tool.max(1) - 1)) {
            *slot = true;
        }
    }
    prints
}

/// Whether a 1-based slot prints on the plate. With one filament it always does.
fn prints_slot(prints: &[bool], slot: u8) -> bool {
    prints.len() <= 1 || prints.get(usize::from(slot.max(1) - 1)).copied().unwrap_or(true)
}

/// Per filament (0-based, `slots` of them), the layer index and path index of the last path it prints.
fn last_use(out: &SliceOutput, slots: usize) -> Vec<Option<(u32, usize)>> {
    let mut last = vec![None; slots];
    for l in &out.layers {
        for (pi, p) in l.paths.iter().enumerate() {
            if let Some(slot) = last.get_mut(usize::from(p.tool.max(1) - 1)) {
                let here = (l.index, pi);
                if slot.is_none_or(|s: (u32, usize)| s < here) {
                    *slot = Some(here);
                }
            }
        }
    }
    last
}

fn emit_layer(
    l: &LayerPaths,
    out: &SliceOutput,
    base: &PrintConfig,
    flavor: GcodeFlavor,
    resume_first: bool,
    layer_gcode: &[LayerGcode],
    shared: &Shared<'_>,
) -> LayerChunk {
    let tools = usize::from(out.tool_count.max(1));
    let c = out.config_at(base, l.cfg);
    let ultimaker = flavor.is_ultimaker();
    // The nozzle offset the moves are written with, on the Ultimaker S series, Bambu Lab printers and the Elegoo
    // Neptune 4 family: every generated move goes out as its plate position less the active tool's
    // `extruder_offset` (a Bambu Lab P1 or X1 writes Y 2 mm short of the plate). Zero for every other printer. The
    // layer's writer holds it and passes it to every move it writes. Custom G-code text is written as is.
    let first_slot = crate::griffin::layer_slot(l);
    let mut off = crate::griffin::offset(
        c,
        if crate::griffin::applies_offset(c, flavor) {
            first_slot
        } else {
            0
        },
    );
    // The layer that starts a resumed print follows the start sequence, which already set its values.
    let prev = if resume_first {
        c
    } else {
        out.config_at(base, l.prev_cfg)
    };
    let mut chunk = LayerChunk {
        bytes: Vec::with_capacity(l.points.len() * 28 + 256),
        e_units: vec![0; tools],
        change_time_s: 0.0,
        tool_changes: 0,
        error: None,
        start: None,
        change_at: None,
        zone_travels: Vec::new(),
    };
    // Custom G-code of this layer, rendered only when the profile or the request has some.
    let wants_templates = [
        "before_layer_change_gcode",
        "layer_change_gcode",
        "change_filament_gcode",
        "extruder_start_gcode",
        "time_lapse_gcode",
        "wrapping_detection_gcode",
        "printing_by_object_gcode",
    ]
    .iter()
    .any(|k| crate::customgcode::text(base, k).is_some())
        || layer_gcode.iter().any(|g| g.layer == l.index)
        // A single nozzle's change on its tower ends and starts the filaments.
        || (!l.tower_changes.is_empty()
            && ["filament_start_gcode", "filament_end_gcode"].iter().any(|k| match base.raw.get(*k) {
                Some(serde_json::Value::Array(a)) => {
                    a.iter().any(|v| v.as_str().is_some_and(|t| !t.trim().is_empty()))
                }
                Some(serde_json::Value::String(t)) => !t.trim().is_empty(),
                _ => false,
            }));
    let mut ctx = wants_templates.then(|| shared.context());
    if let Some(ctx) = ctx.as_mut() {
        ctx.set_num("layer_num", f64::from(l.index));
        ctx.set_num("layer_z", f64::from(l.z));
        // orca's m_max_layer_z: by object, a later object's layers stay under the earlier tops
        ctx.set_num("max_layer_z", f64::from(l.z.max(l.below_top)));
    }
    let mut error: Option<String> = None;
    // Timelapse and wrapping detection G-code (timelapse.rs).
    let lapse = crate::timelapse::timelapse_spot(base, flavor, l, out.prime_tower.is_some());
    let lapse_body = match lapse {
        Some(_) => custom(base, "time_lapse_gcode", ctx.as_ref(), &mut error),
        None => String::new(),
    };
    // A layer whose G-code reads the filament used so far cannot be rendered on its own: it writes a
    // `;@D` line that finalize renders once the layers before it are known (weight.rs). Rendered here
    // with nothing used yet, the G-code is still checked.
    let templates: Vec<&str> = ["before_layer_change_gcode", "layer_change_gcode"]
        .iter()
        .map(|k| crate::customgcode::text(base, k).unwrap_or(""))
        .collect();
    let deferred = ctx.is_some() && templates.iter().any(|t| crate::weight::wanted(t));
    let before = custom(base, "before_layer_change_gcode", ctx.as_ref(), &mut error);
    let b = &mut chunk.bytes;
    let mut zone_travels: Vec<crate::collide::plate::WrittenTravel> = Vec::new();
    let objects = u32::try_from(out.objects.len()).unwrap_or(u32::MAX);
    let h = f64::from(l.height);
    // Each filament's own cross-section: E for a path is its bead's volume over the filament it prints with.
    let fil_areas: Vec<f64> = (1..=tools)
        .map(|s| c.filament_area(u8::try_from(s).unwrap_or(u8::MAX)))
        .collect();
    let fil_area = |slot: u8| {
        fil_areas
            .get(usize::from(slot.max(1) - 1))
            .copied()
            .unwrap_or_else(|| c.filament_area(slot))
    };
    // The retraction settings of the filament in the nozzle: a filament's own `filament_` values replace the
    // printer's (Orca's `compute_filament_override_value`), so they change with each tool change.
    let mut rc = shared.filament(l.cfg, l.start_tool.max(1));
    let mut retract = e_units(rc.retraction_length);
    let mut retract_feed = feed(rc.retraction_speed);
    // Orca's `GCodeWriter::travel_to_xy` and `_travel_to_z`: the first layer travels at
    // `initial_layer_travel_speed` (by object, each object's first layer does), and Z moves at `travel_speed_z` unless
    // that is 0, then at the travel speed.
    let first_layer_travel = if l.local == 0 {
        initial_layer_travel_speed(c)
    } else {
        c.travel_speed
    };
    let travel_feed = feed(first_layer_travel);
    let z_feed = match c.raw_number("travel_speed_z", 0.0) {
        v if v > 0.0 => feed(v),
        _ => travel_feed,
    };
    #[allow(clippy::cast_possible_truncation, reason = "z in thousandths fits in i64")]
    let z_top = (f64::from(l.z) * 1000.0).round() as i64;
    // A spiral vase layer starts at the height of the layer below and climbs along its loop.
    let spiral = l.spiral;
    #[allow(
        clippy::cast_possible_truncation,
        reason = "layer height in thousandths is small"
    )]
    let z = if spiral {
        z_top - (h * 1000.0).round() as i64
    } else {
        z_top
    };

    // The fan reads the layer time of the cooling buffer's model, as Orca's `apply_layer_cooldown` does; the
    // cooling buffer writes it ahead of the layer's g-code, before the layer change.
    #[allow(clippy::cast_possible_truncation, reason = "layer times are small")]
    let layer_time = crate::paths::cooling_time(l, &shared.filament(l.cfg, crate::paths::first_slot(l)))
        as f32
        + l.cooling_extra_s;
    let mut layer_fan_value = layer_fan(c, l.local, layer_time, crate::paths::first_slot(l));
    let mut fan_now = layer_fan_value;
    // `pre_start_fan_time`: raises inside the layer are marked and moved earlier once the layer is written
    // (fanlead.rs). With no lead on any filament nothing is marked, and the layer is written as before.
    let lead_on = crate::fanlead::any_lead(c, out.tool_count);
    // cura writes the fan after the layer change on an ultimaker. Elsewhere the layer's fan goes before the layer
    // change, marked: finalize drops it when the fan already runs at that speed, as Orca's cooling buffer writes a fan
    // only when it changes. One layer cannot know the fan of the layer before it in another shard.
    if !ultimaker {
        b.extend_from_slice(crate::firmware::layer_fan_line(&fan_cmd(flavor, fan_now)).as_bytes());
    }
    // the auxiliary fan, written when it changes from the layer below (orca's cooling buffer)
    if let Some(v) = aux_fan(c, l.local, l.start_tool.max(1))
        && (l.local == 0 || aux_fan(c, l.local - 1, l.start_tool.max(1)) != Some(v))
    {
        let _ = writeln!(b, "M106 P2 S{v}");
    }
    b.extend_from_slice(b";LAYER_CHANGE\n;Z:");
    put_fixed(b, z_top, 3);
    b.extend_from_slice(b"\n;HEIGHT:");
    #[allow(
        clippy::cast_possible_truncation,
        reason = "layer height in thousandths is small"
    )]
    put_fixed(b, (h * 1000.0).round() as i64, 3);
    b.push(b'\n');
    // As OrcaSlicer orders them: both custom G-codes of a layer change follow the layer
    // markers and come before the lift and the move to the new Z.
    let after = custom(base, "layer_change_gcode", ctx.as_ref(), &mut error);
    let own_stats = !templates.iter().any(|t| t.contains("SET_PRINT_STATS_INFO"))
        && !before.contains("SET_PRINT_STATS_INFO")
        && !after.contains("SET_PRINT_STATS_INFO");
    // `retract_when_changing_layer` (on unless the profile turns it off).
    let layer_retract = !rc.raw.contains_key("retract_when_changing_layer")
        || crate::firmware::truthy(&rc, "retract_when_changing_layer");
    let style = Retraction::of(c, flavor);
    // A solid base layer of a spiral vase whose wall starts next to where the layer below ended goes on from there
    // like the spiral above it: no retraction or lift at the layer change, only the move to the new height, and a
    // timelapse block that leaves the nozzle in place goes in without a retraction around it.
    let vase_base = !spiral && crate::spiral::enabled(c);
    let in_place_lapse = |text: &str| !crate::timelapse::moves_head(text) && !crate::timelapse::moves_z(text);
    let vase_step = vase_base
        && in_place_lapse(&lapse_body)
        && crate::timelapse::wrapping_spot(base, l).is_none()
        && !layer_gcode.iter().any(|g| g.layer == l.index)
        && l.enter_from
            .zip(l.paths.first().and_then(|p| l.path_points(p).first()))
            .is_some_and(|(at, first)| at.dist_mm(*first) <= rc.retraction_minimum_travel);
    let retracts = style.active(retract) && !l.paths.is_empty() && layer_retract && !spiral && !vase_step;
    // Where the layer below left the nozzle: the end of its last path as written, moved a little into the part
    // when a wipe on loops left a closed outer wall there.
    let below_spiral = spiral && !l.spiral_start;
    let entry = l.enter_from.map(|at| {
        let tail = &l.below_wipe;
        let wiped_in = !below_spiral
            && crate::firmware::truthy(prev, "wipe_on_loops")
            && tail.outer_loop
            && tail.points.len() > 3
            && tail.points.last() == Some(&at);
        if wiped_in {
            inward_wipe_point(&tail.points, at).unwrap_or(at)
        } else {
            at
        }
    });
    // The height the nozzle is at when the layer starts (thousandths): the layer below's, when it is known.
    #[allow(clippy::cast_possible_truncation, reason = "z in thousandths fits in i64")]
    let z_below = if l.below_wipe.z_mm > 0.0 {
        (f64::from(l.below_wipe.z_mm) * 1000.0).round() as i64
    } else {
        z
    };
    // orca's change_layer retract wipes along the layer below's last path when wipe is on
    let tail = &l.below_wipe;
    let mut layer_wiped: Option<Wiped> = None;
    let accel_on = crate::motion::accel_enabled(c);
    // The wipe belongs to the layer below: it runs at that layer's acceleration, with its settings and filament.
    let below_cfg = prev.for_slot(l.start_tool.max(1));
    let below_first = l.local == 1;
    // What the layer below left in effect (0: not known): its last path's acceleration, unless custom G-code that
    // may set one of its own came after that path (a timelapse block that ends the layer, or this layer change's
    // G-code before the retraction).
    let before_sets = crate::motion::sets_accel(&before)
        || (deferred && templates.iter().any(|t| crate::motion::sets_accel(t)));
    // This layer's block stands for the one below: the same template, a layer earlier.
    let block_sets = crate::timelapse::moves_head(&lapse_body) || crate::motion::sets_accel(&lapse_body);
    let below_accel = match tail.feature {
        Some(f) if accel_on && !before_sets => {
            let ends_with_block = block_sets
                && crate::timelapse::may_end_with_block(base, flavor, f, out.prime_tower.is_some());
            if ends_with_block {
                0
            } else {
                crate::motion::Motion::new(&below_cfg, flavor, below_first).print_accel(f)
            }
        }
        _ => 0,
    };
    // The acceleration the layer change's wipe left in effect, when it wiped.
    let mut wipe_state: Option<crate::motion::Written> = None;
    let mut layer_change_retract = |b: &mut Vec<u8>| {
        if !retracts {
            return;
        }
        let speed = if tail.speed_mm_s > 0.0 {
            feed(f64::from(tail.speed_mm_s))
        } else {
            -1
        };
        match entry {
            Some(at) => {
                layer_wiped = retract_wiping(
                    b,
                    style,
                    (&rc, c),
                    (at, &tail.points, tail.forward),
                    (retract, retract_feed),
                    speed,
                    off,
                    &mut || {
                        if !accel_on {
                            return String::new();
                        }
                        let mut state = crate::motion::Written {
                            accel: below_accel,
                            ..Default::default()
                        };
                        let lines = crate::motion::Motion::new(&below_cfg, flavor, below_first)
                            .wipe_lines(&mut state);
                        wipe_state = Some(crate::motion::Written {
                            accel: state.accel,
                            ..Default::default()
                        });
                        lines
                    },
                );
            }
            None => retract_move(b, style, -retract, retract_feed),
        }
    };
    if let (true, Some(ctx)) = (deferred, ctx.as_ref()) {
        layer_progress(b, base, flavor, l.index, out.layer_count);
        b.extend_from_slice(
            crate::weight::marker(
                ctx,
                templates.first().copied().unwrap_or(""),
                templates.get(1).copied().unwrap_or(""),
            )
            .as_bytes(),
        );
        // Both custom G-codes render later in one marker, so the retraction follows them.
        layer_change_retract(b);
        if lapse == Some(crate::timelapse::Spot::LayerChange) {
            push_lines(b, &lapse_body);
        }
    } else {
        push_lines(b, &before);
        layer_progress(b, base, flavor, l.index, out.layer_count);
        // Orca's `GCode::change_layer` retracts here, between the two custom G-codes.
        layer_change_retract(b);
        if lapse == Some(crate::timelapse::Spot::LayerChange) {
            push_lines(b, &lapse_body);
        }
        push_lines(b, &after);
    }
    // orca's mark for the layer's fan after the layer change g-code (`GCode::change_layer`)
    if !ultimaker {
        b.extend_from_slice(b";_SET_FAN_SPEED_CHANGING_LAYER\n");
    }
    if flavor == GcodeFlavor::Klipper && own_stats {
        b.extend_from_slice(b"SET_PRINT_STATS_INFO CURRENT_LAYER=");
        put_int(b, i64::from(l.index) + 1);
        b.push(b'\n');
    }
    // The nozzle temperatures the layer's start sets, in order.
    let mut start_temps: Vec<i64> = Vec::new();
    // On a printer whose hotends are its tools, a temperature at the start of a layer goes to a filament's hotend in the
    // form the printer's own start G-code uses (`M104 I<filament> S<temperature>`), and only to a filament that still
    // prints from this layer on: one whose hotend was turned off after its last use stays off.
    let hotend_temp = |b: &mut Vec<u8>, slot: u8, t: i64| -> bool {
        if shared.last_use.is_empty() {
            return false;
        }
        let still = shared
            .last_use
            .get(usize::from(slot.max(1) - 1))
            .copied()
            .flatten()
            .is_some_and(|last| last.0 >= l.index);
        if still {
            let _ = writeln!(b, "M104 I{} S{t}", slot.max(1) - 1);
        }
        true
    };
    // One nozzle that the filaments share takes one plain temperature for the filament in it, not one per filament.
    let one_nozzle = out.tool_count > 1 && shared_nozzle_temps(c, flavor) && !resume_first;
    // Settings a height range changes, written when they differ from the layer below.
    for slot in 1..=out.tool_count.max(1) {
        #[allow(clippy::cast_possible_truncation, reason = "temperatures are small")]
        let (t, t_prev) = (
            PrintConfig::per_slot(&c.nozzle_temperature, slot, 220.0).round() as i64,
            PrintConfig::per_slot(&prev.nozzle_temperature, slot, 220.0).round() as i64,
        );
        #[allow(clippy::cast_precision_loss, reason = "temperatures are small")]
        if t != t_prev && !one_nozzle && prints_slot(&shared.prints, slot) {
            start_temps.push(t);
            if !hotend_temp(b, slot, t) {
                temperature_line(
                    b,
                    flavor,
                    t as f64,
                    false,
                    (out.tool_count > 1).then(|| slot - 1),
                    "",
                );
            }
        }
        let pa = c.pressure_advance_for(slot);
        if e_units(pa) != e_units(prev.pressure_advance_for(slot)) {
            pressure_advance(b, flavor, slot, pa);
        }
    }
    // Back to the usual temperatures once the first layer is down.
    if l.index == 1 && !resume_first {
        for slot in 1..=out.tool_count.max(1) {
            // With ooze prevention only the active tool changes; the others stay at standby.
            if ooze_prevention(c) && out.tool_count > 1 && slot != l.start_tool.max(1) {
                continue;
            }
            // A filament the plate never prints with is not heated.
            if !prints_slot(&shared.prints, slot) {
                continue;
            }
            #[allow(clippy::cast_possible_truncation, reason = "temperatures are small")]
            let (first, usual) = (
                first_layer_temp(c, slot).round() as i64,
                PrintConfig::per_slot(&c.nozzle_temperature, slot, 220.0).round() as i64,
            );
            #[allow(clippy::cast_precision_loss, reason = "temperatures are small")]
            if first != usual && !one_nozzle {
                start_temps.push(usual);
                if !hotend_temp(b, slot, usual) {
                    temperature_line(
                        b,
                        flavor,
                        usual as f64,
                        false,
                        (out.tool_count > 1).then(|| slot - 1),
                        "",
                    );
                }
            }
        }
        let slots = layer_slots(l);
        let initial_key = if c.hot_plate_temp_initial_layer > 0.0 {
            "hot_plate_temp_initial_layer"
        } else {
            "hot_plate_temp"
        };
        let (first_bed, bed) = (
            bed_for(c, initial_key, &slots, first_layer_bed(c)),
            bed_for(c, "hot_plate_temp", &slots, c.hot_plate_temp),
        );
        #[allow(clippy::cast_possible_truncation, reason = "temperatures are small")]
        if first_bed.round() as i64 != bed.round() as i64 {
            b.extend_from_slice(b"M140 S");
            put_int(b, bed.round() as i64);
            b.push(b'\n');
        }
    }
    // The filament in a shared nozzle at the layer's start prints at its temperature for this layer: written when
    // that differs from the one it printed the layer below at.
    if one_nozzle && l.index > 0 {
        let loaded = if l.start_tool == 0 {
            crate::paths::first_slot(l)
        } else {
            l.start_tool
        };
        #[allow(clippy::cast_possible_truncation, reason = "temperatures are small")]
        let (want, had) = (
            print_temp(c, loaded, l.index).round() as i64,
            print_temp(prev, loaded, l.index - 1).round() as i64,
        );
        if want != had {
            start_temps.push(want);
            #[allow(clippy::cast_precision_loss, reason = "temperatures are small")]
            temperature_line(b, flavor, want as f64, false, None, "");
        }
    }
    // Marlin firmware with junction deviation: the first layer sets it (`GCodeWriter::set_junction_deviation`),
    // never above the machine's own limit.
    if l.index == 0
        && flavor == GcodeFlavor::Marlin2
        && let (Some(jd), Some(max)) = (
            crate::motion::raw_f(c, "default_junction_deviation").filter(|v| *v > 0.0),
            crate::motion::raw_f(c, "machine_max_junction_deviation").filter(|v| *v > 0.0),
        )
    {
        b.extend_from_slice(format!("M205 J{:.3}\n", jd.min(max)).as_bytes());
    }
    if ultimaker {
        b.extend_from_slice(fan_cmd(flavor, fan_now).as_bytes());
    }
    let (mut hop, mut lift_ok, mut restart, mut deretract_feed) = lift_and_restart(&rc, f64::from(l.z));
    // Every chunk ends unretracted; an empty layer only moves Z.
    let mut retracted = retracts;
    // How far the nozzle is retracted, for the unretract (a tool change in between can change the length).
    let mut retracted_by = retract;
    // The first layer of a later object (print by object): clear everything printed so far,
    // travel to the start over it, then come down.
    let mut start_at: Option<Point> = None;
    if l.lift_z > 0.0
        && let Some(&first_pt) = l.paths.first().and_then(|p| l.path_points(p).first())
    {
        #[allow(clippy::cast_possible_truncation, reason = "z in thousandths fits in i64")]
        let lift = (f64::from(l.lift_z) * 1000.0).round() as i64;
        b.extend_from_slice(b"G1 Z");
        put_fixed(b, lift, 3);
        b.extend_from_slice(b" F");
        put_int(b, z_feed);
        b.push(b'\n');
        b.extend_from_slice(b"G0");
        put_xy(b, off, first_pt);
        b.extend_from_slice(b" F");
        put_int(b, travel_feed);
        b.push(b'\n');
        start_at = Some(first_pt);
        // `printing_by_object_gcode`, over the next object before coming down (Orca's `_do_export`), with
        // `current_object_idx` the object's place in the plate list.
        if crate::customgcode::text(base, "printing_by_object_gcode").is_some_and(|t| !t.trim().is_empty()) {
            // The object the layer's paths belong to (`owners.rs`).
            let k = l
                .paths
                .iter()
                .map(|p| p.owner)
                .find(|&o| o != crate::preview::OBJECT_NONE)
                .map_or(0, usize::from);
            if let Some(ctx) = ctx.as_mut() {
                #[allow(clippy::cast_precision_loss, reason = "object counts are small")]
                ctx.set_num("current_object_idx", k as f64);
            }
            push_lines(
                b,
                &custom(base, "printing_by_object_gcode", ctx.as_ref(), &mut error),
            );
        }
    }
    // Orca's change_layer lifts with the layer change retraction (a lazy lift, `GCode::retract`): the layer's
    // first travel makes it and the nozzle comes down on the new layer after that travel, or a block at the
    // start of the layer lifts at once before it (`insert_timelapse_gcode` on a Bambu Lab printer). Without a
    // lift the nozzle moves straight to the new height.
    // `retract_lift_enforce` reads the role of the last extrusion other than gap fill, from the layer before on.
    let mut last_fill: Option<Feature> = (lift_enforce(&rc) != LiftEnforce::All)
        .then(|| {
            let at = out.layers.iter().position(|x| std::ptr::eq(x, l))?;
            out.layers
                .get(at.checked_sub(1)?)?
                .paths
                .iter()
                .rev()
                .map(|p| p.feature)
                .find(|f| *f != Feature::GapFill)
        })
        .flatten();
    let custom_here = layer_gcode
        .iter()
        .any(|g| g.layer == l.index && g.kind == "custom");
    // A ramp lift climbs from the old layer at every layer change, whether or not it retracts and whatever the lift
    // limits say; it is left to the layer's first travel, which also lifts the print's first travel straight up.
    let mut pending_lift = if ramp_kind(&rc) {
        (hop > 0 && !l.paths.is_empty() && !spiral && !vase_step && l.lift_z <= 0.0 && !custom_here)
            .then_some(Lift::Ramp)
    } else {
        (retracts && lift_ok && lift_allowed(&rc, l.local == 0, last_fill) && l.lift_z <= 0.0 && !custom_here)
            .then(|| Lift::of_layer_change(&rc))
    };
    // A lift made before custom G-code that the next travel keeps and comes down from.
    let mut pending_drop = false;
    if pending_lift.is_none() {
        b.extend_from_slice(b"G1 Z");
        put_fixed(b, z, 3);
        b.extend_from_slice(b" F");
        put_int(b, z_feed);
        b.push(b'\n');
    }
    for g in layer_gcode.iter().filter(|g| g.layer == l.index) {
        let text = match (g.kind.as_str(), g.gcode.as_deref()) {
            ("custom", Some(t)) => ctx
                .as_ref()
                .map(|c| crate::customgcode::render_text(t, c, "custom G-code"))
                .transpose()
                .unwrap_or_else(|e| {
                    error.get_or_insert(e);
                    None
                })
                .unwrap_or_default(),
            // A color change stops the print with the printer's pause for a filament swap by hand. It leaves the
            // layer's lift as it is, as a pause does: the print resumes where it stopped.
            ("pause" | "color_change", _) => match crate::customgcode::text(base, "machine_pause_gcode") {
                Some(_) => custom(base, "machine_pause_gcode", ctx.as_ref(), &mut error),
                None => "M601".to_owned(),
            },
            _ => String::new(),
        };
        push_lines(b, &text);
    }

    let mut tool: u8 = if l.start_tool == 0 { u8::MAX } else { l.start_tool };
    // A shared nozzle: the temperature it was last set to, None when that is not one known value (the layer's start
    // set different ones). Without a line of the layer's own it is the loaded filament's, which the start or the
    // last change set.
    let nozzle_temps = out.tool_count > 1 && shared_nozzle_temps(c, flavor);
    #[allow(clippy::cast_possible_truncation, reason = "temperatures are small")]
    let mut nozzle_temp: Option<i64> = if !nozzle_temps {
        None
    } else if !start_temps.is_empty() {
        single_temp(&start_temps)
    } else if resume_first {
        // The resumed start heats the nozzle temperature of every filament the plate prints with.
        let all: Vec<i64> = (1..=out.tool_count)
            .filter(|&slot| prints_slot(&shared.prints, slot))
            .map(|slot| print_temp(c, slot, l.index).round() as i64)
            .collect();
        single_temp(&all)
    } else {
        let loaded = if l.start_tool == 0 {
            crate::paths::first_slot(l)
        } else {
            l.start_tool
        };
        Some(print_temp(c, loaded, l.index).round() as i64)
    };
    // The filament the start G-code leaves loaded (its last `T` under 255, Orca's
    // `GCodeProcessor::get_gcode_last_filament`): the first layer starts on it without a tool
    // command of its own, as Orca's `set_extruder` after the start G-code writes none.
    let start_loaded: Option<u8> = if ultimaker && l.index == 0 && l.start_tool == 0 {
        // Ultimaker's start selects the first core itself.
        Some(first_slot.max(1) - 1)
    } else {
        (l.index == 0 && l.start_tool == 0 && out.tool_count > 1)
            .then(|| {
                let mut c = shared.context();
                c.set_num("layer_num", 0.0);
                c.set_num("layer_z", f64::from(l.z));
                crate::customgcode::render(base, &c, "machine_start_gcode")
                    .ok()
                    .flatten()
            })
            .flatten()
            .and_then(|s| last_filament(&s))
    };
    // Ultimaker: the print cores that have printed before (the start primes the first one), as the plan
    // knows them, so an output that starts mid print knows them too.
    let tool_bit = |t: u8| 1u64 << u32::from(t.max(1) - 1).min(63);
    let mut primed_mask = l.tools_before | if l.index == 0 { tool_bit(first_slot) } else { 0 };
    // With a filament map: what each nozzle holds, so a change flushes only what its nozzle holds.
    let mut held: Vec<u8> = l.held_before.clone();
    let mut change_time = 0.0f64;
    let mut change_i = 0usize;
    let mut first_path = true;
    // A tool change happened and its wipe on the tower has not started yet (`prime_tower_skip_points`).
    let mut wipe_due = false;
    // A spiral layer goes on from where the layer below ended: no travel to the loop's start.
    // Otherwise it starts where the layer below ended, when that is known.
    let mut cursor: Option<Point> = if spiral && !l.spiral_start {
        l.paths.first().and_then(|p| l.path_points(p).first().copied())
    } else {
        start_at.or(layer_wiped.as_ref().map(|w| w.end)).or(entry)
    };
    #[allow(clippy::cast_precision_loss, reason = "z in thousandths is small")]
    {
        chunk.start = cursor.map(|p| {
            let p = crate::griffin::shifted(p, off);
            [p.x_mm(), p.y_mm(), z_below as f64 / 1000.0]
        });
    }
    // Where the nozzle really is when the layer starts, for the travel round the keep-out zones.
    let mut zone_from: Option<Point> = if spiral && !l.spiral_start {
        cursor
    } else {
        start_at
            .or(layer_wiped.as_ref().map(|w| w.end))
            .or(entry)
            .or(l.below_wipe.points.last().copied())
    };
    let mut feature: Option<Feature> = None;
    // Extrusion role change G-code (`change_extrusion_role_gcode` and the filament's and process's).
    let mut role_ctx = crate::customgcode::role_hooks(c).then(|| shared.role_context(l.cfg));
    // the width last written, in thousandths as written: the layer below's last, which orca's writer still holds
    #[allow(clippy::cast_possible_truncation, reason = "width in thousandths is small")]
    let thousandths = |w: f32| (f64::from(w) * 1000.0).round() as i64;
    // At a `bridge_flow` above 1 an overhang wall's comments state a taller bead of the same area, and with
    // `thick_bridges` a round thread as tall as it is wide (`overhang::raised_wall_label`): its width and height in
    // thousandths, as written. Other paths state their own width and the layer height.
    let raise = crate::overhang::raised_wall(c);
    // Bridge strands state their bead as it prints on printers other than Bambu Lab's ([`BeadLabels`]).
    let beads = BeadLabels::of(c);
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a layer height in thousandths is small"
    )]
    let layer_h = (h * 1000.0).round() as i64;
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a width and a height in thousandths are small"
    )]
    let label = |feature: Feature, w: f32, flow: f32| -> (i64, i64) {
        match raise {
            Some(r) if feature == Feature::OverhangWall => {
                let (lw, lh) = crate::overhang::raised_wall_label(f64::from(w), h, r);
                ((lw * 1000.0).round() as i64, (lh * 1000.0).round() as i64)
            }
            _ => match beads.stated(feature, f64::from(w), f64::from(flow), h) {
                Some((lw, lh)) => ((lw * 1000.0).round() as i64, (lh * 1000.0).round() as i64),
                None => (thousandths(w), layer_h),
            },
        }
    };
    // A path of an object at a layer height of its own, merged onto this layer, states that object's thickness.
    #[allow(clippy::cast_possible_truncation, reason = "a height in thousandths is small")]
    let own_height = |owner: u16, stated: (i64, i64)| -> (i64, i64) {
        match l.own_heights.iter().find(|(o, _)| *o == owner) {
            Some((_, own)) if stated.1 == layer_h => (stated.0, (f64::from(*own) * 1000.0).round() as i64),
            _ => stated,
        }
    };
    #[allow(clippy::cast_possible_truncation, reason = "a width in thousandths is small")]
    let mut width_written = if l.below_wipe.overhang_wall {
        label(Feature::OverhangWall, l.below_wipe.width_mm, 1.0).0
    } else if l.below_wipe.feature == Some(Feature::Bridge) {
        // The layer below may have ended on a bridge strand stated taller than it is wide.
        beads
            .flat_bridge(f64::from(l.below_wipe.width_mm), h)
            .map_or(thousandths(l.below_wipe.width_mm), |(lw, _)| {
                (lw * 1000.0).round() as i64
            })
    } else {
        thousandths(l.below_wipe.width_mm)
    };
    let mut height_written = layer_h;
    // The role-based extrusion multipliers of this layer.
    let role_flow: Vec<f64> = Feature::ALL
        .iter()
        .map(|&f| c.role_flow_ratio(f, l.local == 0))
        .collect();
    // `small_area_infill_flow_compensation`: short solid infill lines extrude less (smallflow.rs).
    let small_area = crate::smallflow::Compensator::of(c);
    let mut speed_feed = layer_wiped.as_ref().map_or(-1, |w| w.feed);
    // Where the bytes written since the last path's feed rate decision start: travels, retractions,
    // wipes, lifts and custom G-code there may have set another feed rate.
    let mut feed_mark = 0usize;
    let mut last_pts: &[Point] = &[];
    // Orca wipes forward along a loop (past its start) and backward along any other path.
    let wipe_forward = true;
    let mut last_was_loop = false;
    let labels = crate::firmware::Labels::new(&out.objects, base, flavor);
    // The layer's timelapse block (on a Bambu Lab printer inside the mask of the layer's objects), then
    // its wrapping detection block, each with the spot it goes in.
    let mut blocks: Vec<(crate::timelapse::Spot, String)> = Vec::new();
    if let Some(spot) = lapse.filter(|s| *s != crate::timelapse::Spot::LayerChange) {
        let wrap = labels.as_ref().and_then(|lb| {
            let objects: std::collections::BTreeSet<usize> =
                l.paths.iter().filter_map(|p| lb.owner_of(p)).collect();
            lb.layer_wrap(l.index, &objects)
        });
        let mut text = String::new();
        if let Some((open, _)) = &wrap {
            text.push_str(open);
        }
        push_text(&mut text, &lapse_body);
        if let Some((_, close)) = &wrap {
            text.push_str(close);
        }
        blocks.push((spot, text));
    }
    if let Some(spot) = crate::timelapse::wrapping_spot(base, l) {
        blocks.push((
            spot,
            custom(base, "wrapping_detection_gcode", ctx.as_ref(), &mut error),
        ));
    }
    blocks.retain(|(_, t)| !t.is_empty());
    // The printer's keep-out zones, which travels go round (zoneroute.rs) and lifts keep out of; not the nozzle wrap
    // check corner on a plate whose first layer is in it.
    let zone_router = crate::zoneroute::Router::of_plate(c, shared.in_wrap_corner());
    // Acceleration and jerk last written in this layer (0: not yet), and the lines that set them. A layer change that
    // wiped left the wipe's acceleration in effect, unless its G-code after the retraction may set one of its own.
    let after_sets = (!deferred && crate::motion::sets_accel(&after))
        || (lapse == Some(crate::timelapse::Spot::LayerChange) && crate::motion::sets_accel(&lapse_body));
    let mut motion_now = wipe_state.filter(|_| !after_sets).unwrap_or_default();
    // One per filament slot: each path accelerates as its extruder's settings say ([`PrintConfig::for_slot`]).
    let top_tool = l.paths.iter().map(|p| p.tool).max().unwrap_or(0);
    let slot_cfgs: Vec<std::borrow::Cow<'_, PrintConfig>> = (0..=top_tool).map(|t| c.for_slot(t)).collect();
    let mut motions: Vec<crate::motion::Motion<'_>> = slot_cfgs
        .iter()
        .map(|s| crate::motion::Motion::new(s, flavor, l.local == 0))
        .collect();
    for (_, text) in blocks.iter().filter(|(s, _)| *s == crate::timelapse::Spot::Start) {
        if pending_lift.take().is_some() {
            if accel_on && crate::timelapse::moves_head(text) {
                let at = l.paths.first().map_or(0, |p| p.tool);
                b.extend_from_slice(lift_travel_lines(&mut motions, at, &mut motion_now).as_bytes());
            }
            write_eager_lift(
                b,
                off,
                &rc,
                Lift::of_block(&rc),
                cursor,
                [z_below, z + hop],
                z_feed,
                zone_router.as_ref(),
            );
            pending_drop = true;
        }
        push_lines(b, text);
        motion_now.stale |= crate::motion::sets_accel(text);
        if crate::timelapse::moves_z(text) && !pending_drop {
            b.extend_from_slice(b"G1 Z");
            put_fixed(b, z, 3);
            b.extend_from_slice(b" F");
            put_int(b, z_feed);
            b.push(b'\n');
        }
        if crate::timelapse::moves_head(text) {
            cursor = None;
        }
    }
    // The object whose label is open. Object labels open after the retract that
    // leaves the last object and close before the retract that leaves this one, so
    // the travel to the next object belongs to it and a skipped object skips it.
    let mut open_object: Option<usize> = None;
    let wipe_loops = crate::firmware::truthy(c, "wipe_on_loops");
    let wipe_before_loop = crate::firmware::truthy(c, "wipe_before_external_loop")
        && c.wall_sequence == crate::config::WallSequence::OuterInner;
    let comb = crate::firmware::truthy(c, "reduce_crossing_wall");
    let reduce_infill = crate::firmware::reduce_infill_retraction(c);
    let detour = detour_limit(c);
    let travel_layout = (comb || reduce_infill)
        .then(|| crate::travel::Layout::for_travels(l, c, comb))
        .flatten();
    // Extrusion rate smoothing turns arc fitting off (as Orca's tooltip says): it works on straight moves.
    let smoothing = crate::equalizer::Params::of(c, out.tool_count);
    let arcs = crate::firmware::truthy(c, "enable_arc_fitting") && !spiral && smoothing.is_none();
    // The nozzle's height in thousandths while it extrudes (a scarf rise starts below the layer).
    let mut cur_z: i64 = z;
    // A prime tower printed below the layer (`wipe_tower_no_sparse_layers`) keeps the nozzle down between the pieces
    // of its block: the height it stays at and where in the output it was left there.
    let mut tower_low: Option<(i64, usize)> = None;
    // orca's bambu tower writer frames each tower block: `WIPE_TOWER_START` to `END`, and a change in
    // `CP TOOLCHANGE START` to `END` (`WipeTower::tool_change_new`); true while a change block is open
    let bbl_tower = crate::firmware::bambu_printer(c, flavor) && out.prime_tower.is_some();
    // On a Bambu Lab printer the first layer's prime tower part that a filament prints after a tool change takes
    // `initial_layer_flow_ratio` on its E and its stated width; the part before the layer's first change keeps both.
    let tower_first_flow = if l.index == 0 {
        c.initial_layer_flow_ratio()
    } else {
        1.0
    };
    let mut tower_block: Option<bool> = None;
    // A single nozzle's moves around each change ([`LayerPaths::tower_changes`]): the next one to write and the
    // tower blocks they stand in.
    let mut next_change = 0usize;
    let change_spans = change_blocks(l);
    for (pi, p) in l.paths.iter().enumerate() {
        let pts = l.path_points(p);
        let Some(&start) = pts.first() else { continue };
        let swaps_here = p.tool != tool && tool != u8::MAX;
        if let Some(changed) = tower_block
            && (p.feature != Feature::PrimeTower || swaps_here)
        {
            close_tower_block(b, changed, c);
            tower_block = None;
        }
        if bbl_tower && tower_block.is_none() && p.feature == Feature::PrimeTower && !swaps_here {
            b.extend_from_slice(b"; WIPE_TOWER_START\n");
            tower_block = Some(false);
        }
        // A single nozzle's tower block around a change: the firmware lines before and after it.
        if change_spans.iter().any(|&(_, last)| last + 1 == pi) {
            block_end(b, c, flavor);
        }
        if let Some(&(_, last)) = change_spans.iter().find(|&&(first, _)| first == pi) {
            let to = l.paths.get(last).map_or(p.tool, |q| q.tool);
            block_start(b, c, flavor, to);
        }
        // A block that waits for a moment inside the layer: retracted, out of the object's label.
        // orca's retract with apply_instantly: a wipe when on, the object's label left open (process_layer)
        for (_, text) in blocks
            .iter()
            .filter(|(s, _)| *s == crate::timelapse::Spot::Before(pi))
        {
            if !retracted && style.active(retract) {
                let at = cursor.unwrap_or(start);
                let slot = if tool == u8::MAX { p.tool } else { tool };
                if let Some(w) = retract_wiping(
                    b,
                    style,
                    (&rc, c),
                    (at, last_pts, wipe_forward && last_was_loop),
                    (retract, retract_feed),
                    speed_feed,
                    off,
                    &mut || wipe_accel_lines(accel_on, &mut motions, slot, &mut motion_now),
                ) {
                    speed_feed = w.feed;
                    cursor = Some(w.end);
                }
                retracted = true;
                retracted_by = retract;
            }
            // Orca retracts and lifts at once before the block (`GCode::retract` with `apply_instantly`); the
            // travel after it keeps the height and comes down at the path.
            if lift_ok && retracted && !pending_drop {
                if accel_on && crate::timelapse::moves_head(text) {
                    let at = if tool == u8::MAX { p.tool } else { tool };
                    b.extend_from_slice(lift_travel_lines(&mut motions, at, &mut motion_now).as_bytes());
                }
                let z0 = if pending_lift.take().is_some() { z_below } else { z };
                write_eager_lift(
                    b,
                    off,
                    &rc,
                    Lift::of_block(&rc),
                    cursor,
                    [z0, z + hop],
                    z_feed,
                    zone_router.as_ref(),
                );
                pending_drop = true;
            }
            push_lines(b, text);
            motion_now.stale |= crate::motion::sets_accel(text);
            if crate::timelapse::moves_z(text) && !pending_drop {
                b.extend_from_slice(b"G1 Z");
                put_fixed(b, z, 3);
                b.extend_from_slice(b" F");
                put_int(b, z_feed);
                b.push(b'\n');
            }
            if crate::timelapse::moves_head(text) {
                cursor = None;
            }
        }
        let want_object = labels.as_ref().and_then(|lb| lb.owner_of(p));
        if let Some(lb) = labels.as_ref()
            && want_object != open_object
        {
            if let Some(t) = open_object.and_then(|prev| lb.comment_end(prev)) {
                b.extend_from_slice(t.as_bytes());
            }
            if let Some(t) = want_object.and_then(|o| lb.comment_start(o)) {
                b.extend_from_slice(t.as_bytes());
            }
        }
        if first_path && tool == u8::MAX && !resume_first && start_loaded == Some(p.tool.max(1) - 1) {
            tool = p.tool;
        }
        // Orca's tower writer moves between the pieces of one filament's tower block (outline,
        // purge rows, the fill above them) without retracting.
        let mut within_tower =
            feature == Some(Feature::PrimeTower) && p.feature == Feature::PrimeTower && p.tool == tool;
        if (p.tool != tool && (tool != u8::MAX || out.tool_count > 1))
            || (first_path && out.tool_count > 1 && (tool == u8::MAX || resume_first))
        {
            if p.tool != tool && tool != u8::MAX {
                chunk.tool_changes += 1;
                chunk.change_at.get_or_insert(b.len());
                wipe_due = true;
            }
            let next = i64::from(p.tool.max(1) - 1);
            let from = (tool != u8::MAX).then(|| i64::from(tool.max(1) - 1));
            let oozing = !ultimaker && ooze_prevention(c) && p.tool != tool && tool != u8::MAX && tool != 0;
            // orca's set_extruder: retract for the tool change, then a spiral lift made at once before the
            // change g-code, whatever the lift type
            let swap = !ultimaker && p.tool != tool && tool != u8::MAX;
            let tower_change = bbl_tower && swap && p.feature == Feature::PrimeTower;
            if tower_change {
                let kind = |slot: u8| crate::customgcode::filament_type(c, slot);
                let _ = write!(
                    b,
                    ";--------------------\n; CP TOOLCHANGE START\n; toolchange #{}\n; material : {} -> {}\n;--------------------\nM220 S100\n; WIPE_TOWER_START\n",
                    u64::from(l.changes_before) + u64::try_from(change_i).unwrap_or(0) + 1,
                    kind(tool.max(1)),
                    kind(p.tool.max(1)),
                );
            }
            // A single nozzle's change on its tower: the old filament unloads where its ramming stopped.
            // Not on a tower printed below the layer (`wipe_tower_no_sparse_layers`).
            let moves = if swap {
                take_change(&l.tower_changes, &mut next_change, tool, p.tool).filter(|_| p.dz >= 0.0)
            } else {
                None
            };
            let manual = moves.is_some() && crate::tower::flag(c, "manual_filament_change");
            let unload_from = b.len();
            let unload_at = cursor.map(|q| [q.x_mm(), q.y_mm()]);
            if let Some(m) = moves {
                // Without a ramming the old filament's last path was not the tower's: the moves are.
                if feature != Some(Feature::PrimeTower) {
                    b.extend_from_slice(b";TYPE:");
                    b.extend_from_slice(Feature::PrimeTower.gcode_label().as_bytes());
                    b.push(b'\n');
                }
                b.extend_from_slice(SWAP_START);
                put_change_steps(b, off, &m.unload, &mut cursor, travel_feed);
            }
            // A shared nozzle heats to the new filament's temperature for the layer before the change, once the moves
            // before it are done (`G4 S0`), when the nozzle was last set to another one.
            if swap && nozzle_temps {
                #[allow(clippy::cast_possible_truncation, reason = "temperatures are small")]
                let want = print_temp(c, p.tool, l.index).round() as i64;
                if nozzle_temp != Some(want) {
                    b.extend_from_slice(b"G4 S0\n");
                    #[allow(clippy::cast_precision_loss, reason = "temperatures are small")]
                    temperature_line(b, flavor, want as f64, false, None, "");
                }
                nozzle_temp = Some(want);
            }
            // Then it cools, parks and waits at the park point for the moves to finish.
            if let Some(m) = moves {
                put_change_steps(b, off, &m.cool, &mut cursor, travel_feed);
                b.extend_from_slice(b"G4 S0\n");
                change_time +=
                    gcode_text_time(c, b.get(unload_from..).unwrap_or(&[]), unload_at, f64::from(l.z));
            }
            let tc = e_units(crate::tower::per_slot_raw(
                &rc,
                "retract_length_toolchange",
                tool.max(1),
                10.0,
            ));
            if swap && retracted && !style.firmware && tc > retracted_by {
                // already retracted for the travel: down to the tool change length
                retract_move(b, style, retracted_by - tc, retract_feed);
                retracted_by = tc;
            } else if swap && !retracted && style.active(tc) {
                let at = cursor.unwrap_or(start);
                if let Some(w) = retract_wiping(
                    b,
                    style,
                    (&rc, c),
                    (
                        at,
                        if moves.is_some() { &[] } else { last_pts },
                        wipe_forward && last_was_loop,
                    ),
                    (tc, retract_feed),
                    speed_feed,
                    off,
                    &mut || wipe_accel_lines(accel_on, &mut motions, tool, &mut motion_now),
                ) {
                    speed_feed = w.feed;
                    // The wipe moved the nozzle: the lift below starts where it stopped.
                    if cursor.is_some() {
                        cursor = Some(w.end);
                    }
                }
                retracted = true;
                retracted_by = tc;
            }
            let change_from = b.len();
            // A single nozzle's change on its tower ends the old filament before the lift.
            if moves.is_some()
                && let Some(cx) = ctx.as_ref()
            {
                let mut fctx = cx.clone();
                fctx.set_num("filament_extruder_id", f64::from(tool.max(1) - 1));
                fctx.extruder = usize::from(tool.max(1) - 1);
                match crate::customgcode::render_slot(base, &fctx, "filament_end_gcode", tool.max(1)) {
                    Ok(t) => push_lines(b, &t.unwrap_or_default()),
                    Err(e) => {
                        error.get_or_insert(e);
                    }
                }
            }
            // Whether the travel acceleration went out before the change's lift.
            let mut change_lifted = false;
            if oozing && let Some(t) = standby_temp(c, tool, l.index) {
                tool_temp(b, flavor, tool, t, false, "cooldown");
            }
            if swap
                && lift_ok
                && !pending_drop
                && style.active(retract)
                && lift_allowed(&rc, l.local == 0, last_fill)
            {
                // The lift and the change template's moves are travels of the layer (on a Bambu Lab printer).
                if accel_on && crate::firmware::bambu_printer(c, flavor) {
                    b.extend_from_slice(lift_travel_lines(&mut motions, tool, &mut motion_now).as_bytes());
                    change_lifted = true;
                }
                let z0 = if pending_lift.take().is_some() { z_below } else { z };
                write_eager_lift(
                    b,
                    off,
                    &rc,
                    Lift::Spiral,
                    cursor,
                    [z0, z + hop],
                    z_feed,
                    zone_router.as_ref(),
                );
                pending_drop = true;
            }
            match (from, ctx.as_mut()) {
                // Ultimaker: Cura's print core switch; the firmware works the lift switch (griffin.rs).
                (Some(_), _) if ultimaker && p.tool != tool => {
                    let to_rc = shared.filament(l.cfg, p.tool.max(1));
                    let bit = tool_bit(p.tool);
                    let primed = primed_mask & bit != 0;
                    primed_mask |= bit;
                    // Cura's lift after a switch (`retraction_hop_after_extruder_switch_height`), else the usual lift.
                    let lift = crate::tower::per_slot_raw(&rc, "z_hop", tool.max(1), 0.0);
                    let hop = crate::tower::per_slot_raw(&rc, "retract_lift_toolchange", tool.max(1), lift);
                    let tool_text = match ctx.as_mut() {
                        Some(ctx) => {
                            for (k, v) in [
                                ("previous_extruder", tool.max(1) - 1),
                                ("current_extruder", p.tool.max(1) - 1),
                                ("next_extruder", p.tool.max(1) - 1),
                            ] {
                                ctx.set_num(k, f64::from(v));
                            }
                            custom(base, "extruder_start_gcode", Some(&*ctx), &mut error)
                        }
                        None => String::new(),
                    };
                    #[allow(
                        clippy::cast_possible_truncation,
                        clippy::cast_precision_loss,
                        reason = "a hop and a retraction are small"
                    )]
                    let w = crate::griffin::Switch {
                        tool_start: &tool_text,
                        from: &rc,
                        to: &to_rc,
                        from_slot: tool.max(1),
                        to_slot: p.tool.max(1),
                        z,
                        hop: (hop * 1000.0).round() as i64,
                        retracted_mm: if retracted { retracted_by as f64 / 1e5 } else { 0.0 },
                        primed,
                        travel_feed,
                        z_feed,
                        from_print: print_temp(c, tool, l.index),
                        to_print: print_temp(c, p.tool, l.index),
                    };
                    let (text, left) = crate::griffin::switch(&w);
                    b.extend_from_slice(text.as_bytes());
                    off = crate::griffin::offset(c, p.tool.max(1));
                    // Left lifted and retracted at the switching position: the next travel comes down and primes.
                    retracted = left > 0.0;
                    retracted_by = e_units(left);
                    pending_drop = true;
                    cursor = None;
                }
                // The profile's tool change G-code stands in for the bare T command.
                (Some(prev), Some(ctx))
                    if p.tool != tool
                        && crate::customgcode::text(base, "change_filament_gcode").is_some() =>
                {
                    for (k, v) in [
                        ("previous_extruder", prev),
                        ("current_extruder", prev),
                        ("next_extruder", next),
                        ("current_filament_id", prev),
                        ("next_filament_id", next),
                    ] {
                        #[allow(clippy::cast_precision_loss, reason = "tool indexes are small")]
                        ctx.set_num(k, v as f64);
                    }
                    // One extruder whose hotends are its tools (the H3C): the hotends the two filaments print on, as
                    // nozzle ids. The hotend ids stay -1 ([`crate::customgcode::context`]).
                    if crate::nozzles::hotend_tools(c) {
                        let hotend = |f: i64| {
                            let slot = u8::try_from(f.max(0) + 1).unwrap_or(1);
                            #[allow(clippy::cast_precision_loss, reason = "a hotend index")]
                            let h = crate::nozzles::hotend_of_slot(c, slot) as f64;
                            h
                        };
                        for (k, v) in [
                            ("current_nozzle_id", hotend(prev)),
                            ("next_nozzle_id", hotend(next)),
                        ] {
                            ctx.set_num(k, v);
                        }
                    }
                    ctx.set_num("toolchange_z", f64::from(l.z));
                    // orca's change at the tower reads the new filament's outer wall volumetric speed, any other
                    // change the start's (`WipeTowerIntegration::append_tcr`)
                    let speed_slot = if p.feature == Feature::PrimeTower {
                        p.tool.max(1)
                    } else {
                        crate::customgcode::first_filaments(base, out).1 + 1
                    };
                    ctx.set_num(
                        "outer_wall_volumetric_speed",
                        crate::customgcode::outer_wall_volumetric_speed(base, speed_slot),
                    );
                    // The flush starts from what the new filament's nozzle holds: the old filament on one
                    // nozzle, nothing when the nozzle already holds the new one or is empty. A hotend of the H3C
                    // that still holds the new filament flushes nothing even without a flush matrix entry for it.
                    let by_hotend = crate::nozzles::hotend_tools(c);
                    let flush_from = match out.filament_map.as_ref() {
                        Some(m) => held
                            .get(m.nozzle_of(p.tool))
                            .copied()
                            .filter(|&h| h != 0 && !(by_hotend && h == p.tool))
                            .map(|h| i64::from(h - 1)),
                        None => Some(prev),
                    };
                    crate::tower::tool_change_vars(
                        ctx,
                        c,
                        out.tool_count,
                        prev,
                        next,
                        flush_from,
                        p.feature == Feature::PrimeTower,
                    );
                    // On the first layer the new filament prints at its first layer temperature and does not cool
                    // before the tower: the flush template's temperature waits read both (Bambu Studio).
                    if l.index == 0 {
                        let slot = u8::try_from(next.max(0) + 1).unwrap_or(1);
                        ctx.set_num("new_filament_temp", print_temp(c, slot, 0));
                        if let Some(serde_json::Value::Array(a)) = c.raw.get("filament_cooling_before_tower")
                        {
                            ctx.vars.insert(
                                "filament_cooling_before_tower".into(),
                                crate::template::Value::List(vec![crate::template::Value::Num(0.0); a.len()]),
                            );
                        }
                    }
                    // orca counts the changes of the print, this one included (`m_toolchange_count`)
                    ctx.set_num(
                        "toolchange_count",
                        f64::from(l.changes_before) + f64::from(u32::try_from(change_i).unwrap_or(0)) + 1.0,
                    );
                    // orca's tower change ends the old filament first (`append_tcr`, `filament_end_gcode`)
                    if tower_change {
                        // after the retraction and the lift, the object's label closes (`add_object_end_labels`)
                        if let (Some(lb), Some(prev)) = (labels.as_ref(), open_object.take())
                            && let Some(t) = lb.fw_end(prev)
                        {
                            b.extend_from_slice(t.as_bytes());
                        }
                        let mut fctx = ctx.clone();
                        fctx.set_num("filament_extruder_id", f64::from(tool.max(1) - 1));
                        fctx.extruder = usize::from(tool.max(1) - 1);
                        match crate::customgcode::render_slot(base, &fctx, "filament_end_gcode", tool.max(1))
                        {
                            Ok(t) => push_lines(b, &t.unwrap_or_default()),
                            Err(e) => {
                                error.get_or_insert(e);
                            }
                        }
                        b.push(b'\n');
                    }
                    let text = custom(base, "change_filament_gcode", Some(&*ctx), &mut error);
                    // orca's cooling buffer drops the feed rates that change nothing in the layer's g-code
                    let text = strip_feeds(&text, last_feed(b).unwrap_or(0));
                    // The in-printer flush the template writes (`;VG1` lines between `; VFLUSH_START` and
                    // `; VFLUSH_END`) is filament used though never printed: the nozzle's volume of it is the filament
                    // the nozzle held, the rest the new one (Bambu Studio's used weight).
                    // The template's own extrusion (a chute flush on the X1 and P1 series, its retractions and
                    // primes) is filament used as well: the old filament's before the template selects the new
                    // one, the new filament's after. Lines inside firmware conditionals (`M622` to `M623`) count
                    // too: a change's purge is what the totals exist to count. Only the start and end sequences
                    // leave their conditional lines out (`firmware::SequenceE`).
                    let (before, after) = change_extrusion_mm(&text);
                    if let Some(e) = usize::try_from(prev).ok().and_then(|o| chunk.e_units.get_mut(o)) {
                        *e += e_units(before);
                    }
                    if let Some(e) = usize::try_from(next).ok().and_then(|n| chunk.e_units.get_mut(n)) {
                        *e += e_units(after);
                    }
                    let flushed = virtual_flush_mm(&text);
                    if flushed > 0.0 {
                        let nozzle = out.filament_map.as_ref().map_or(0, |m| m.nozzle_of(p.tool));
                        let old = flush_from
                            .filter(|&o| o != next)
                            .and_then(|o| usize::try_from(o).ok());
                        // The flush is pushed with the new filament; what the nozzle held is the old one's length.
                        let slot_of = |i: usize| u8::try_from(i + 1).unwrap_or(u8::MAX);
                        let new_area = usize::try_from(next).map_or(fil_area(1), |n| fil_area(slot_of(n)));
                        let held = old.map_or(0.0, |_| nozzle_volume(c, nozzle) / new_area);
                        let to_old = flushed.min(held);
                        let to_new = flushed - to_old;
                        if let Some(o) = old
                            && let Some(e) = chunk.e_units.get_mut(o)
                        {
                            let old_area = fil_area(slot_of(o));
                            *e += e_units(if (old_area - new_area).abs() <= f64::EPSILON * new_area {
                                to_old
                            } else {
                                to_old * new_area / old_area
                            });
                        }
                        if let Some(e) = usize::try_from(next).ok().and_then(|n| chunk.e_units.get_mut(n)) {
                            *e += e_units(to_new);
                        }
                    }
                    push_lines(b, &text);
                    // On a printer whose hotends are its tools, a filament that prints nothing more after this change
                    // has its hotend's heater turned off, in the form the printer's own start G-code addresses a
                    // filament's hotend with (`M104 I<filament> S<temperature>`).
                    if let Some(&Some(last)) = usize::try_from(prev).ok().and_then(|i| shared.last_use.get(i))
                        && last < (l.index, pi)
                    {
                        let _ = writeln!(b, "M104 I{prev} S0");
                    }
                    // A change template that sets an acceleration of its own leaves it in effect: the next travel
                    // writes its own again.
                    if change_lifted && crate::motion::sets_accel(&text) {
                        motion_now.accel = 0;
                        motion_now.travel = 0;
                    }
                    // orca's cooling buffer sets the fans again after the change (`_FORCE_RESUME_FAN_SPEED`):
                    // the auxiliary fan, then the part fan of the new filament
                    if let Some(v) = aux_fan(c, l.local, p.tool.max(1)) {
                        let _ = writeln!(b, "M106 P2 S{v}");
                    }
                    layer_fan_value = layer_fan(c, l.local, layer_time, p.tool.max(1));
                    fan_now = layer_fan_value;
                    b.extend_from_slice(fan_cmd(flavor, fan_now).as_bytes());
                    // Orca writes the tool command itself when the profile's G-code does not select the new
                    // tool (`custom_gcode_changes_tool`); a bambu lab printer's is `M1020 S`.
                    let prefix = if crate::firmware::bambu_printer(c, flavor) {
                        "M1020 S"
                    } else {
                        toolchange_prefix(flavor)
                    };
                    if !changes_tool(&text, prefix, next) {
                        if manual {
                            b.extend_from_slice(b"; MANUAL_TOOL_CHANGE ");
                        }
                        b.extend_from_slice(prefix.as_bytes());
                        put_int(b, next);
                        b.push(b'\n');
                    }
                    // then the new filament's start, and the tower wipe
                    if tower_change {
                        let mut fctx = ctx.clone();
                        fctx.set_num("filament_extruder_id", f64::from(p.tool.max(1) - 1));
                        fctx.extruder = usize::from(p.tool.max(1) - 1);
                        match crate::customgcode::render_slot(
                            base,
                            &fctx,
                            "filament_start_gcode",
                            p.tool.max(1),
                        ) {
                            Ok(t) => push_lines(b, &t.unwrap_or_default()),
                            Err(e) => {
                                error.get_or_insert(e);
                            }
                        }
                        b.extend_from_slice(b"G4 S0\n; CP TOOLCHANGE WIPE\n");
                        tower_block = Some(true);
                    }
                }
                _ => {
                    if manual {
                        b.extend_from_slice(b"; MANUAL_TOOL_CHANGE ");
                    }
                    b.extend_from_slice(toolchange_prefix(flavor).as_bytes());
                    put_int(b, next);
                    b.push(b'\n');
                }
            }
            // A single nozzle's change on its tower starts the new filament, with its own pressure advance back after
            // the ramming's `M900 K0`.
            if moves.is_some() {
                if let Some(cx) = ctx.as_ref() {
                    let mut fctx = cx.clone();
                    fctx.set_num("filament_extruder_id", f64::from(p.tool.max(1) - 1));
                    fctx.extruder = usize::from(p.tool.max(1) - 1);
                    match crate::customgcode::render_slot(base, &fctx, "filament_start_gcode", p.tool.max(1))
                    {
                        Ok(t) => push_lines(b, &t.unwrap_or_default()),
                        Err(e) => {
                            error.get_or_insert(e);
                        }
                    }
                }
                if c.enable_pressure_advance && ramming_pa_off(c, flavor, p.tool) {
                    pressure_advance(b, flavor, 1, c.pressure_advance_for(p.tool));
                }
            }
            if oozing && c.raw_number("standby_temperature_delta", -5.0) != 0.0 {
                tool_temp(
                    b,
                    flavor,
                    p.tool,
                    print_temp(c, p.tool, l.index),
                    true,
                    "back from standby",
                );
            }
            if p.tool != tool && tool != u8::MAX {
                let start = cursor.map(|q| [q.x_mm(), q.y_mm()]);
                let fixed = shared
                    .change_fixed
                    .get(l.index as usize)
                    .and_then(|v| v.get(change_i))
                    .copied();
                change_i += 1;
                change_time += tool_change_time(
                    c,
                    fixed,
                    b.get(change_from..).unwrap_or(&[]),
                    start,
                    f64::from(l.z),
                );
            }
            tool = p.tool;
            if let Some(m) = out.filament_map.as_ref() {
                let n = m.nozzle_of(tool);
                if held.len() <= n {
                    held.resize(n + 1, 0);
                }
                if let Some(h) = held.get_mut(n) {
                    *h = tool;
                }
            }
            rc = shared.filament(l.cfg, tool.max(1));
            (retract, retract_feed) = (e_units(rc.retraction_length), feed(rc.retraction_speed));
            (hop, lift_ok, restart, deretract_feed) = lift_and_restart(&rc, f64::from(l.z));
            // A single nozzle's change on its tower: back to the park point, down, primed, and the new filament loads.
            if let Some(m) = moves {
                let load_from = b.len();
                let load_at = cursor.map(|q| [q.x_mm(), q.y_mm()]);
                b.extend_from_slice(b"G0");
                put_xy(b, off, m.park);
                b.extend_from_slice(b" F");
                put_int(b, travel_feed);
                b.push(b'\n');
                cursor = Some(m.park);
                if std::mem::take(&mut pending_drop) {
                    b.extend_from_slice(b"G1 Z");
                    put_fixed(b, z, 3);
                    b.extend_from_slice(b" F");
                    put_int(b, z_feed);
                    b.push(b'\n');
                }
                if retracted {
                    retract_move(b, style, retracted_by + restart, deretract_feed);
                    retracted = false;
                }
                b.extend_from_slice(b"G4 S0\n");
                put_change_steps(b, off, &m.load, &mut cursor, travel_feed);
                b.extend_from_slice(SWAP_END);
                // The new filament's tower block goes on from here.
                within_tower = p.feature == Feature::PrimeTower;
                if crate::tower::flag(c, "high_current_on_filament_swap") {
                    b.extend_from_slice(b"M907 E550\n");
                }
                change_time += gcode_text_time(c, b.get(load_from..).unwrap_or(&[]), load_at, f64::from(l.z));
                // The filament the change uses up net, counted with the new filament.
                if let Some(e) = chunk.e_units.get_mut(usize::from(p.tool.max(1) - 1)) {
                    *e += e_units(m.net_mm);
                }
            }
            // no raise moves back across a tool change
            if lead_on {
                b.extend_from_slice(crate::fanlead::WALL);
            }
        }
        first_path = false;
        // A piece of a Bambu Lab type tower's wall after an opening: the nozzle hops the opening retracted, at
        // 10 mm/s, so the start of the wipe there is left clear (`prime_tower_skip_points`).
        if p.tower_hop
            && within_tower
            && !retracted
            && pending_lift.is_none()
            && let Some(from) = cursor.filter(|&q| q != start)
        {
            let retracts = style.active(retract);
            if retracts {
                retract_move(b, style, -retract, retract_feed);
            }
            if accel_on && let Some(motion) = motions.get_mut(usize::from(p.tool)) {
                b.extend_from_slice(motion.travel_lines(false, p.feature, &mut motion_now).as_bytes());
            }
            put_travel(b, off, from, start, Some(NOZZLE_WIPE_BACK_FEED));
            if retracts {
                retract_move(b, style, retract, retract_feed);
            }
            cursor = Some(start);
        }
        // Travel.
        let dist = cursor.map_or(f64::INFINITY, |cur| cur.dist_mm(start));
        // Combing and the internal-region test, when the profile asks for either, then round the keep-out zones,
        // leg by leg, or over them: the same router the collision check asks. A travel routed round a zone leaves
        // the part, so the retraction rule below reads it as any travel out of it. The zones are read only while
        // the nozzle's place is known: a change or custom G-code before the first path leaves it unknown (`cursor`
        // None), and the first travel of the layer uses up where the layer started.
        let zoned = feature != Some(Feature::Custom) && p.feature != Feature::Custom;
        let planner = TravelPlanner {
            layout: travel_layout.as_ref(),
            comb,
            detour,
            zones: zone_router.as_ref().filter(|_| zoned),
            z_mm: f64::from(l.z),
        };
        let travel_from = cursor.map(|c| zone_from.take().unwrap_or(c));
        zone_from = None;
        let (mut plan, mut zone_lift) = match (cursor, travel_from) {
            (Some(cur), Some(zf)) => planner.plan(cur, zf, start),
            _ => (None, None),
        };
        // Orca's rule (GCode::needs_retraction): leaving an outer or overhang wall always retracts; a travel to
        // anything but a wall needs none when it stays inside an internal region of the layer and sparse infill is on.
        let left_outer = matches!(feature, Some(Feature::OuterWall | Feature::OverhangWall));
        let in_infill = reduce_infill
            && c.sparse_infill_density > 0.0
            && !left_outer
            && !crate::travel::is_wall(p.feature)
            && plan.as_ref().is_some_and(|p| p.internal);
        let route_len = plan.as_ref().map_or(dist, |p| {
            let mut from = cursor.unwrap_or(start);
            p.route
                .iter()
                .map(|&q| {
                    let d = from.dist_mm(q);
                    from = q;
                    d
                })
                .sum()
        });
        // Orca's same rule for support: a travel to a support path that stays inside one support island (or,
        // for slim, strong and hybrid trees, inside the branch areas) needs no retraction.
        let in_support = p.feature == Feature::Support
            && !left_outer
            && l.support_areas.as_ref().is_some_and(|a| {
                let mut from = cursor.unwrap_or(start);
                let legs: Vec<Point> = plan.as_ref().map_or_else(
                    || vec![start],
                    |p| {
                        let mut v = p.route.clone();
                        if v.last() != Some(&start) {
                            v.push(start);
                        }
                        v
                    },
                );
                legs.into_iter().all(|q| {
                    let ok = a.holds(from, q);
                    from = q;
                    ok
                })
            });
        // A path that starts where the last one ended makes no travel, so it does not retract either (Orca's
        // GCode::_extrude calls travel_to, where the retraction is decided, only when the nozzle is not already
        // there). A planned detour between the two would otherwise retract, wipe the nozzle away and leave it there.
        let need_retract = style.active(retract)
            && !retracted
            && cursor != Some(start)
            && (zone_lift.is_some()
                || (route_len > rc.retraction_minimum_travel && !in_infill && !in_support && !within_tower));
        // Orca's GCode::_extrude calls travel_to, which writes the travel's acceleration and jerk, only when the
        // nozzle is not already at the path's first point or a layer change still owes its lift: paths that
        // join end to start (a zig-zag fill) get no travel lines between them.
        let travel_accel = accel_on && (cursor != Some(start) || pending_lift.is_some());
        // A travel shorter than the retraction minimum is short whether or not it retracts.
        let short = dist < rc.retraction_minimum_travel;
        // A retraction that wipes runs at the layer's wipe acceleration: the travel's lines follow the wipe instead.
        // A ramp lift waiting for the layer's first travel climbs after the retraction, not before it.
        let wipes_first =
            need_retract && matches!(pending_lift, None | Some(Lift::Ramp)) && wipes(&rc, last_pts);
        if travel_accel
            && !wipes_first
            && let Some(motion) = motions.get_mut(usize::from(p.tool))
        {
            let lines = motion.travel_lines(short, p.feature, &mut motion_now);
            b.extend_from_slice(lines.as_bytes());
        }
        let mut lifted = std::mem::take(&mut pending_drop);
        // A slope lift too steep for its travel climbs on the travel move itself (Orca's `travel_to_xyz`).
        let mut lift_on_travel: Option<i64> = None;
        // A ramp lift climbs along the travel itself, from this height (thousandths): the layer's, or the old layer's
        // at a layer change. Settled: the layer change's ramp is this travel's lift, so it makes no other.
        let mut ramp_from: Option<i64> = None;
        let mut lift_settled = false;
        // The layer change's lift, made by the layer's first travel; with no travel to make it on, the nozzle
        // just moves to the layer's height.
        // A lift heads along the travel's first leg, which a planned route turns away from the straight line.
        let toward = |plan: &Option<crate::travel::Plan>| {
            plan.as_ref()
                .and_then(|p| p.route.first().copied())
                .unwrap_or(start)
        };
        if let Some(kind) = pending_lift.take() {
            match cursor.filter(|&from| from != start) {
                // The ramp runs once the travel's retraction and wipe are done; at 0 or 90 degrees the nozzle goes to
                // the new layer and travels there.
                Some(_) if kind == Lift::Ramp => {
                    if crate::ramplift::straight(crate::ramplift::angle(&rc)) {
                        write_normal_lift(b, z, z_feed);
                    } else {
                        ramp_from = Some(z_below);
                    }
                    lift_settled = true;
                }
                Some(from) => {
                    lift_on_travel = write_lift(
                        b,
                        off,
                        &rc,
                        kind,
                        [from, toward(&plan)],
                        [z_below, z + hop],
                        [travel_feed, z_feed],
                        zone_router.as_ref(),
                    );
                    lifted = true;
                }
                // A ramp lift's first travel from an unknown place (the print's first): straight up when it
                // retracts inside the lift limits, across, and straight down.
                None if kind == Lift::Ramp
                    && retracted
                    && lift_ok
                    && lift_allowed(&rc, l.local == 0, last_fill) =>
                {
                    write_normal_lift(b, z + hop, z_feed);
                    lifted = true;
                }
                None => write_normal_lift(b, z, z_feed),
            }
        }
        if need_retract {
            let at = cursor.unwrap_or(start);
            let slot = if tool == u8::MAX { p.tool } else { tool };
            if let Some(w) = retract_wiping(
                b,
                style,
                (&rc, c),
                (at, last_pts, wipe_forward && last_was_loop),
                (retract, retract_feed),
                speed_feed,
                off,
                &mut || wipe_accel_lines(accel_on, &mut motions, slot, &mut motion_now),
            ) {
                // After the wipe and its retraction, before the lift: the travel's lines, when they differ from the
                // wipe's.
                if travel_accel && let Some(motion) = motions.get_mut(usize::from(p.tool)) {
                    let lines = motion.travel_lines(short, p.feature, &mut motion_now);
                    b.extend_from_slice(lines.as_bytes());
                }
                speed_feed = w.feed;
                // The wipe moved the nozzle along the last path: the lift and the travel start where it stopped,
                // so the route is planned again from there.
                if cursor.is_some() && w.end != at {
                    cursor = Some(w.end);
                    (plan, zone_lift) = planner.plan(w.end, w.end, start);
                }
            }
            retracted = true;
            retracted_by = retract;
            if lift_ok && !lifted && !lift_settled && lift_allowed(&rc, l.local == 0, last_fill) {
                // A travel that retracts lifts as Orca's needs_retraction picks: Auto Lift slopes, the others are
                // their own kind. A ramp lift climbs along the travel (straight up at 0 or 90 degrees, or over a
                // zone no way round clears).
                if cursor.is_some()
                    && zone_lift.is_none()
                    && ramp_kind(&rc)
                    && !crate::ramplift::straight(crate::ramplift::angle(&rc))
                {
                    ramp_from = Some(z);
                } else if let Some(from) = cursor {
                    let first = toward(&plan);
                    let over = || {
                        l.lift_overhangs
                            .as_ref()
                            .is_some_and(|h| over_overhang(c, &rc, h, from, first))
                    };
                    lift_on_travel = write_lift(
                        b,
                        off,
                        &rc,
                        Lift::of_travel(&rc, over),
                        [from, first],
                        [z, z + hop],
                        [travel_feed, z_feed],
                        zone_router.as_ref(),
                    );
                } else {
                    write_normal_lift(b, z + hop, z_feed);
                }
                lifted = true;
            }
        }
        if let Some(lb) = labels.as_ref()
            && want_object != open_object
        {
            if let Some(prev) = open_object
                && let Some(t) = lb.fw_end(prev)
            {
                b.extend_from_slice(t.as_bytes());
            }
            if let Some(t) = want_object.and_then(|o| lb.fw_start(o)) {
                b.extend_from_slice(t.as_bytes());
            }
            open_object = want_object;
        }
        // Over a zone no way round clears: lifted by the profile's travel lift, whatever the lift rules say.
        if let Some(h) = zone_lift
            && !lifted
        {
            write_normal_lift(b, z + h, z_feed);
            lifted = true;
            ramp_from = None;
        }
        // Wipe before external loop: with the outer wall first, the nozzle lands a little before
        // the start of the loop, unretracts there and then moves onto the start.
        let approach = (wipe_before_loop
            && p.feature == Feature::OuterWall
            && retracted
            && pts.len() > 3
            && is_loop(pts))
        .then(|| pts.get(1).and_then(|&q| before_start(start, q)))
        .flatten();
        if cursor != Some(start) {
            let mut route = plan.as_ref().map_or_else(|| vec![start], |p| p.route.clone());
            if let (Some(a), Some(last)) = (approach, route.last_mut()) {
                *last = a;
            }
            let mut leg_from = cursor;
            if let (Some(base), Some(from)) = (ramp_from, cursor) {
                lifted =
                    write_ramp_travel(b, off, &rc, (from, route.as_slice()), [base, z, hop], travel_feed);
                route.clear();
            }
            for stop in route {
                if zoned
                    && !lifted
                    && let Some(a) = leg_from
                {
                    note_zone_travel(
                        &mut zone_travels,
                        zone_router.as_ref(),
                        (l, objects),
                        pi,
                        (a, stop),
                    );
                }
                leg_from = Some(stop);
                b.extend_from_slice(b"G0");
                put_xy(b, off, stop);
                if let Some(zl) = lift_on_travel.take() {
                    b.extend_from_slice(b" Z");
                    put_fixed(b, zl, 3);
                }
                b.extend_from_slice(b" F");
                put_int(b, travel_feed);
                b.push(b'\n');
            }
        }
        // A ramp from the old layer with no travel to make it on comes straight down to the layer.
        if cursor == Some(start) && ramp_from.is_some_and(|f| f != z) {
            lifted = true;
        }
        if lifted {
            b.extend_from_slice(b"G1 Z");
            put_fixed(b, z, 3);
            b.extend_from_slice(b" F");
            put_int(b, z_feed);
            b.push(b'\n');
        }
        if retracted {
            retract_move(b, style, retracted_by + restart, deretract_feed);
            retracted = false;
        }
        if approach.is_some() && cursor != Some(start) {
            b.extend_from_slice(b"G1");
            put_xy(b, off, start);
            b.push(b'\n');
        }
        if accel_on {
            // After a travel the jerk is the default again; the feature's own comes back with the extrusion.
            if let Some(motion) = motions.get_mut(usize::from(p.tool)) {
                let lines = motion.accel_lines(p.feature, &mut motion_now);
                b.extend_from_slice(lines.as_bytes());
            }
        }
        let tower_flow = if p.feature == Feature::PrimeTower && chunk.tool_changes > 0 {
            tower_first_flow
        } else {
            1.0
        };
        #[allow(clippy::cast_possible_truncation, reason = "a line width is small")]
        let (width_label, height_label) = own_height(
            p.owner,
            label(p.feature, (f64::from(p.width_mm) * tower_flow) as f32, p.flow),
        );
        if feature != Some(p.feature) {
            if let Some(rc) = role_ctx.as_mut() {
                match crate::customgcode::role_change(
                    c,
                    rc,
                    p.tool,
                    p.feature,
                    feature,
                    l.index + 1,
                    f64::from(l.z),
                ) {
                    Ok(t) => b.extend_from_slice(t.as_bytes()),
                    Err(e) => {
                        error.get_or_insert(e);
                    }
                }
            }
            b.extend_from_slice(b";TYPE:");
            b.extend_from_slice(p.feature.gcode_label().as_bytes());
            b.push(b'\n');
            // orca's _extrude writes the width only when it changes, and always after the tower
            if width_label != width_written || feature == Some(Feature::PrimeTower) {
                width_written = width_label;
                b.extend_from_slice(b";WIDTH:");
                put_fixed(b, width_written, 3);
                b.push(b'\n');
            }
            if height_label != height_written {
                height_written = height_label;
                b.extend_from_slice(b";HEIGHT:");
                put_fixed(b, height_written, 3);
                b.push(b'\n');
            }
            feature = Some(p.feature);
        }
        if p.feature != Feature::GapFill {
            last_fill = Some(p.feature);
        }
        // Fans by role, as Orca's cooling buffer sets them (`CoolingBuffer::apply_layer_cooldown`): none before
        // `close_fan_the_first_x_layers`; then overhangs and bridges, internal bridges, support interface and
        // ironing, in that order of precedence, each over the layer's own fan.
        if l.local >= c.close_fan_the_first_x_layers {
            let value = |pct: f64| fan_pwm(c, pct);
            let overhang = value(
                fan_ramp(c, l.local)
                    .map_or(c.overhang_fan_speed, |f| (c.overhang_fan_speed * f + 0.5).floor()),
            );
            // Overhang cooling takes over only when it is faster than the layer's fan.
            let overhang_on = c.enable_overhang_bridge_fan && overhang > layer_fan_value;
            // `overhang_fan_threshold` 0% cools every outer wall like an overhang (Orca's `Overhang_threshold_none`);
            // above it, the pieces of a wall that hang past the threshold do (`PathInfo::overhang_fan`).
            let outer_too = p.feature == Feature::OuterWall && overhang_fan_on_walls(c);
            let own = |key: &str| {
                Some(crate::tower::per_slot_raw(c, key, p.tool, -1.0))
                    .filter(|v| *v >= 0.0)
                    .map(value)
            };
            let want = if (matches!(p.feature, Feature::Bridge | Feature::OverhangWall)
                || outer_too
                || p.overhang_fan)
                && overhang_on
            {
                overhang
            } else if p.feature == Feature::InternalBridge && c.enable_overhang_bridge_fan {
                // `internal_bridge_fan_speed` -1 follows the overhang fan.
                match own("internal_bridge_fan_speed") {
                    Some(v) => v,
                    None if overhang_on => overhang,
                    None => layer_fan_value,
                }
            } else if p.feature == Feature::SupportInterface {
                own("support_material_interface_fan_speed").unwrap_or(layer_fan_value)
            } else if p.feature == Feature::Ironing {
                own("ironing_fan_speed").unwrap_or(layer_fan_value)
            } else {
                layer_fan_value
            };
            if want != fan_now {
                // A raise may start ahead of its path by the filament's lead; ironing's never does.
                let lead = if lead_on && want > fan_now && p.feature != Feature::Ironing {
                    crate::fanlead::lead_s(c, p.tool)
                } else {
                    0.0
                };
                if lead > 0.0 {
                    b.extend_from_slice(crate::fanlead::raise_line(&fan_cmd(flavor, want), lead).as_bytes());
                } else {
                    b.extend_from_slice(fan_cmd(flavor, want).as_bytes());
                }
                fan_now = want;
            }
        }
        // Variable-width walls change width inside a feature.
        if width_label != width_written {
            width_written = width_label;
            b.extend_from_slice(b";WIDTH:");
            put_fixed(b, width_written, 3);
            b.push(b'\n');
        }
        if height_label != height_written {
            height_written = height_label;
            b.extend_from_slice(b";HEIGHT:");
            put_fixed(b, height_written, 3);
            b.push(b'\n');
        }
        // Brick layers: a bead printed half a layer higher than the layer it belongs to.
        let lifted_bead = p.dz != 0.0 && !spiral;
        if lifted_bead {
            #[allow(clippy::cast_possible_truncation, reason = "z in thousandths fits in i64")]
            let zb = z + (f64::from(p.dz) * 1000.0).round() as i64;
            let held = tower_low
                .take()
                .is_some_and(|(h, at)| h == zb && !writes_z(b.get(at..).unwrap_or(&[])));
            if !held {
                b.extend_from_slice(b"G1 Z");
                put_fixed(b, zb, 3);
                b.extend_from_slice(b" F");
                put_int(b, z_feed);
                b.push(b'\n');
                speed_feed = -1;
            }
        }
        // A slowed span of a floating vertical shell is marked, its feed rate included: once around the pieces it
        // was cut into where its width changes.
        if p.slow_span && !(pi > 0 && slow_joins(l, pi - 1)) {
            b.extend_from_slice(b"; Slow Down Start\n");
        }
        // The feed rate the printer holds is the last F written on any move (G0 and G1 share it), as
        // Orca's cooling buffer tracks it when it drops a path's `G1 F` that changes nothing.
        if let Some(v) = last_feed(b.get(feed_mark..).unwrap_or(&[])) {
            speed_feed = v;
        }
        let f = feed(f64::from(p.speed_mm_s));
        if f != speed_feed {
            b.extend_from_slice(b"G1 F");
            put_int(b, f);
            b.push(b'\n');
            speed_feed = f;
        }
        feed_mark = b.len();
        // The prime tower prints the plain bead: no filament, print or role flow ratio on top.
        let plain = bead_area(f64::from(p.width_mm), h) / fil_area(p.tool);
        let e_per_mm = if p.feature == Feature::PrimeTower {
            plain * f64::from(p.flow) * tower_flow
        } else {
            plain
                * c.flow_ratio(p.tool)
                * f64::from(p.flow)
                * role_flow.get(p.feature as usize).copied().unwrap_or(1.0)
        };
        let mut prev = start;
        let mut e_sum = 0i64;
        let small = small_area.as_ref().filter(|s| s.applies(p.feature, l.local == 0));
        let line_e = |len: f64| e_units(len * e_per_mm * small.map_or(1.0, |s| s.factor(len)));
        // Points with their own Z and flow: a spiral vase layer, or the sloped parts of a scarf seam.
        let spans = (!l.zs.is_empty())
            .then(|| {
                let (s, e) = (p.start as usize, p.end as usize);
                l.zs.get(s..e).zip(l.flows.get(s..e))
            })
            .flatten()
            .filter(|(zv, fv)| {
                spiral
                    || zv.iter().any(|z| (z - l.z).abs() > 1e-4)
                    || fv.iter().any(|f| (f - 1.0).abs() > 1e-4)
            });
        #[allow(clippy::cast_possible_truncation, reason = "z in thousandths fits in i64")]
        let z_i = |v: f32| (f64::from(v) * 1000.0).round() as i64;
        // The first row of the wipe after a tool change on a Bambu Lab type tower starts with a short nozzle wipe.
        let nozzle_wipe = (p.tower_wipe
            && p.feature == Feature::PrimeTower
            && wipe_due
            && spans.is_none()
            && pts.get(1).is_some_and(|&q| start.dist_mm(q) > 1e-3))
        .then(|| {
            wipe_due = false;
            let motion = motions.get_mut(usize::from(p.tool)).filter(|_| accel_on);
            let (travel_lines, print_lines) = motion.map_or_else(Default::default, |m| {
                let travel = m.travel_lines(false, Feature::PrimeTower, &mut motion_now);
                (travel, m.accel_lines(Feature::PrimeTower, &mut motion_now))
            });
            NozzleWipe {
                style,
                retract,
                retract_feed,
                row_feed: f,
                spiral: crate::tower::flag(c, "prime_tower_flat_ironing").then(|| {
                    let area = crate::tower::per_slot_raw(c, "filament_tower_ironing_area", p.tool, 4.0);
                    spiral_loops(area, f64::from(p.width_mm))
                }),
                angle: out.prime_tower.as_ref().map_or(0.0, |t| t.angle),
                travel_lines,
                print_lines,
                reheat: tower_reheat(c, p.tool, l.index, printer_extruder(c, out, p.tool)),
            }
        });
        if let Some(nw) = nozzle_wipe {
            let (e, end) = write_nozzle_wipe(b, off, &nw, pts, &line_e);
            e_sum += e;
            prev = end;
        } else if let Some((zv, fv)) = spans {
            // A scarf rise starts below the layer: the nozzle goes down to it before extruding.
            if !spiral
                && let Some(&z0) = zv.first()
                && z_i(z0) != cur_z
            {
                b.extend_from_slice(b"G1 Z");
                put_fixed(b, z_i(z0), 3);
                b.extend_from_slice(b" F");
                put_int(b, z_feed);
                b.push(b'\n');
                cur_z = z_i(z0);
                speed_feed = -1;
            }
            // A spiral layer writes no move to its loop's start: the nozzle goes on from where the layer below
            // ended, which is the loop's start only when both loops start at the same vertex. When the move from
            // there to the loop's next point stays on the wall (every point of it within a line width of this loop
            // or the loop below), it extrudes with the E of its own length, and one shorter than the loop's shortest
            // segment (the nozzle already on that point) is left out instead of extruding in place. A move that
            // would leave the wall (the largest outline moved to another part of the object, so the loop below was
            // another ring) lays no plastic: the nozzle travels to the loop's start, with no retraction or lift, and
            // the loop prints from there.
            let entry = (spiral && !l.spiral_start && pi == 0)
                .then_some(l.enter_from)
                .flatten();
            let min_seg = (2.0 * c.raw_number("resolution", 0.01)).max(1e-4);
            let mut entering = false;
            if let Some(at) = entry {
                let reach = f64::from(p.width_mm);
                // Every point of the move, sampled at least each half line width, ends included.
                let on_wall = pts.get(1).is_some_and(|&q| {
                    #[allow(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        reason = "a sample count of a move in mm"
                    )]
                    let n = ((at.dist_mm(q) / (reach / 2.0).max(1e-3)).ceil() as usize).max(1);
                    (0..=n).all(|k| {
                        #[allow(clippy::cast_precision_loss, reason = "a small sample index")]
                        let t = k as f64 / n as f64;
                        let p = Point::from_mm(
                            at.x_mm() + t * (q.x_mm() - at.x_mm()),
                            at.y_mm() + t * (q.y_mm() - at.y_mm()),
                        );
                        near_loop(p, pts, reach) || near_loop(p, &l.below_wipe.points, reach)
                    })
                });
                if on_wall {
                    prev = at;
                    entering = true;
                } else if at.dist_mm(start) >= min_seg {
                    // Round the printer's keep-out zones as any other travel goes (zoneroute.rs), still with no
                    // retraction: one the router cannot take round any way is lifted over it by the profile's travel
                    // lift. A travel that meets no zone stays one straight move.
                    let route = zone_router.as_ref().map_or(crate::zoneroute::Route::Clear, |zr| {
                        zr.route(
                            [at.x_mm(), at.y_mm()],
                            [start.x_mm(), start.y_mm()],
                            f64::from(l.z),
                        )
                    });
                    #[allow(
                        clippy::cast_possible_truncation,
                        reason = "a lift of a few mm in thousandths"
                    )]
                    let lift = match &route {
                        crate::zoneroute::Route::Lift(h) => Some((h * 1000.0).round() as i64),
                        _ => None,
                    };
                    if let Some(h) = lift {
                        write_normal_lift(b, cur_z + h, z_feed);
                    }
                    if lift.is_none() {
                        let mut from = at;
                        let legs = match &route {
                            crate::zoneroute::Route::Around(way) => {
                                way.iter().map(|w| Point::from_mm(w[0], w[1])).collect()
                            }
                            _ => vec![start],
                        };
                        for q in legs {
                            note_zone_travel(
                                &mut zone_travels,
                                zone_router.as_ref(),
                                (l, objects),
                                pi,
                                (from, q),
                            );
                            from = q;
                        }
                    }
                    if let crate::zoneroute::Route::Around(way) = &route {
                        for w in way.iter().take(way.len().saturating_sub(1)) {
                            b.extend_from_slice(b"G0");
                            put_xy(b, off, Point::from_mm(w[0], w[1]));
                            b.extend_from_slice(b" F");
                            put_int(b, travel_feed);
                            b.push(b'\n');
                        }
                    }
                    b.extend_from_slice(b"G0");
                    put_xy(b, off, start);
                    b.extend_from_slice(b" F");
                    put_int(b, travel_feed);
                    b.push(b'\n');
                    if lift.is_some() {
                        write_normal_lift(b, cur_z, z_feed);
                    }
                    b.extend_from_slice(b"G1 F");
                    put_int(b, f);
                    b.push(b'\n');
                }
            }
            // `G1 X Y Z E`: the flow of the first layer ramps up and the repeated last loop ramps down, so
            // a segment may carry no extrusion at all.
            for ((&q, &zq), &fq) in pts.iter().zip(zv).zip(fv).skip(1) {
                let len = prev.dist_mm(q);
                if len <= 0.0 || (entering && len < min_seg) {
                    continue;
                }
                entering = false;
                let e = e_units(len * e_per_mm * f64::from(fq));
                b.extend_from_slice(b"G1");
                put_xy(b, off, q);
                if spiral || z_i(zq) != cur_z {
                    b.extend_from_slice(b" Z");
                    put_fixed(b, z_i(zq), 3);
                    cur_z = z_i(zq);
                }
                b.extend_from_slice(b" E");
                put_fixed(b, e.max(0), 5);
                b.push(b'\n');
                e_sum += e;
                prev = q;
            }
        } else if arcs {
            for seg in crate::arcfit::fit(pts, arc_tolerance(c, p.feature)) {
                match seg {
                    crate::arcfit::Seg::Line(q) => {
                        let e = line_e(prev.dist_mm(q));
                        if e <= 0 {
                            continue;
                        }
                        b.extend_from_slice(b"G1");
                        put_xy(b, off, q);
                        b.extend_from_slice(b" E");
                        put_fixed(b, e, 5);
                        b.push(b'\n');
                        e_sum += e;
                        prev = q;
                    }
                    crate::arcfit::Seg::Arc {
                        end,
                        center,
                        ccw,
                        len,
                    } => {
                        let e = line_e(len);
                        b.extend_from_slice(if ccw { b"G3" } else { b"G2" });
                        put_xy(b, off, end);
                        b.extend_from_slice(b" I");
                        put_fixed(b, e_units_mm(center[0]), 3);
                        b.extend_from_slice(b" J");
                        put_fixed(b, e_units_mm(center[1]), 3);
                        b.extend_from_slice(b" E");
                        put_fixed(b, e, 5);
                        b.push(b'\n');
                        e_sum += e;
                        prev = end;
                    }
                }
            }
        } else {
            for &q in pts.iter().skip(1) {
                let len = prev.dist_mm(q);
                let e = line_e(len);
                if e <= 0 {
                    continue;
                }
                b.extend_from_slice(b"G1");
                put_xy(b, off, q);
                b.extend_from_slice(b" E");
                put_fixed(b, e, 5);
                b.push(b'\n');
                e_sum += e;
                prev = q;
            }
        }
        if p.slow_span && !slow_joins(l, pi) {
            b.extend_from_slice(b"; Slow Down End\n");
        }
        if let Some(slot) = chunk.e_units.get_mut(usize::from(p.tool.max(1) - 1)) {
            *slot += e_sum;
        }
        if !spiral && cur_z != z && !lifted_bead {
            b.extend_from_slice(b"G1 Z");
            put_fixed(b, z, 3);
            b.extend_from_slice(b" F");
            put_int(b, z_feed);
            b.push(b'\n');
            cur_z = z;
            speed_feed = -1;
        }
        // The tower's next piece in the same block prints at the same height: the nozzle stays down over the tower.
        let stays_low = lifted_bead
            && p.feature == Feature::PrimeTower
            && l.paths.get(pi + 1).is_some_and(|q| {
                q.feature == Feature::PrimeTower
                    && q.tool == p.tool
                    && q.dz.to_bits() == p.dz.to_bits()
                    && !l.path_points(q).is_empty()
            })
            && !blocks
                .iter()
                .any(|(s, _)| *s == crate::timelapse::Spot::Before(pi + 1));
        if stays_low {
            #[allow(clippy::cast_possible_truncation, reason = "z in thousandths fits in i64")]
            let zb = z + (f64::from(p.dz) * 1000.0).round() as i64;
            tower_low = Some((zb, b.len()));
        } else if lifted_bead {
            b.extend_from_slice(b"G1 Z");
            put_fixed(b, z, 3);
            b.extend_from_slice(b" F");
            put_int(b, z_feed);
            b.push(b'\n');
            speed_feed = -1;
        }
        // Wipe on loops: a short move into the part before the nozzle leaves a closed outer wall.
        if wipe_loops
            && !spiral
            && p.feature == Feature::OuterWall
            && pts.len() > 3
            && is_loop(pts)
            && let Some(inward) = inward_wipe_point(pts, prev)
        {
            b.extend_from_slice(b"G1");
            put_xy(b, off, inward);
            b.push(b'\n');
            prev = inward;
        }
        cursor = Some(prev);
        last_pts = pts;
        last_was_loop = wipes_forward(pts, p.feature);
    }
    if change_spans.iter().any(|&(_, last)| last + 1 == l.paths.len()) {
        block_end(b, c, flavor);
    }
    if let Some(changed) = tower_block {
        close_tower_block(b, changed, c);
    }
    // A block for the end of the layer: retracted and out of the object's label, then primed again, since
    // every chunk ends unretracted.
    if pending_lift.is_some() {
        write_normal_lift(b, z, z_feed);
    }
    // The print's last layer ending with its timelapse block: the closing retraction and wipe first, along the last
    // path, then the label closes and the block parks the head, and nothing comes after it but the end G-code (Orca
    // and Bambu Studio write it so). The footer leaves its own closing retraction out then.
    let closing = out.layer_count > 0
        && l.index + 1 == out.layer_count
        && crate::timelapse::ends_print_with_block(base, flavor, l, out.prime_tower.is_some());
    if closing {
        if !retracted {
            let last_tool = l.paths.last().map_or(1, |p| p.tool.max(1));
            let slot = l.paths.last().map_or(0, |p| p.tool);
            closing_retract(b, style, (&c.for_filament(last_tool), c), (l, off), &mut || {
                wipe_accel_lines(accel_on, &mut motions, slot, &mut motion_now)
            });
        }
        if let (Some(lb), Some(prev)) = (labels.as_ref(), open_object.take()) {
            for t in [lb.comment_end(prev), lb.fw_end(prev)].into_iter().flatten() {
                b.extend_from_slice(t.as_bytes());
            }
        }
        for (_, text) in blocks.iter().filter(|(s, _)| *s == crate::timelapse::Spot::End) {
            push_lines(b, text);
        }
    }
    for (_, text) in blocks
        .iter()
        .filter(|(s, _)| !closing && *s == crate::timelapse::Spot::End)
    {
        // A spiral layer's wall goes on into the next layer's without a break. A block that leaves the nozzle where
        // it is (the photo a timelapse template takes in spiral mode) goes in as it is, with no retraction, lift or
        // prime around it to leave a seam or a blob on the wall. The solid base under a spiral takes it the same way.
        let in_place = (spiral || vase_base) && in_place_lapse(text);
        let primed = !in_place && !retracted && style.active(retract);
        if primed {
            retract_move(b, style, -retract, retract_feed);
        }
        if let (Some(lb), Some(prev)) = (labels.as_ref(), open_object.take()) {
            for t in [lb.comment_end(prev), lb.fw_end(prev)].into_iter().flatten() {
                b.extend_from_slice(t.as_bytes());
            }
        }
        if !in_place && lift_ok && style.active(retract) {
            if accel_on && crate::timelapse::moves_head(text) {
                let at = l.paths.last().map_or(0, |p| p.tool);
                b.extend_from_slice(lift_travel_lines(&mut motions, at, &mut motion_now).as_bytes());
            }
            write_eager_lift(
                b,
                off,
                &rc,
                Lift::of_block(&rc),
                cursor,
                [cur_z, cur_z + hop],
                z_feed,
                zone_router.as_ref(),
            );
        }
        push_lines(b, text);
        motion_now.stale |= crate::motion::sets_accel(text);
        // A block that parked the head off the part: back to where the layer's last path ended, still lifted, before
        // the nozzle comes down and primes, so the next layer's wipe and prime happen over the part and nothing
        // extrudes or wipes from the park position.
        if crate::timelapse::moves_head(text)
            && let Some(at) = cursor
        {
            b.extend_from_slice(b"G0");
            put_xy(b, off, at);
            b.extend_from_slice(b" F");
            put_int(b, travel_feed);
            b.push(b'\n');
        }
        if crate::timelapse::moves_z(text) || (!in_place && lift_ok && style.active(retract)) {
            b.extend_from_slice(b"G1 Z");
            put_fixed(b, cur_z, 3);
            b.extend_from_slice(b" F");
            put_int(b, z_feed);
            b.push(b'\n');
        }
        if primed {
            retract_move(b, style, retract, deretract_feed);
        }
    }
    if let Some(lb) = labels.as_ref()
        && let Some(prev) = open_object
    {
        // Every chunk closes its label, so chunks concatenate.
        if let Some(t) = lb.comment_end(prev) {
            b.extend_from_slice(t.as_bytes());
        }
        if let Some(t) = lb.fw_end(prev) {
            b.extend_from_slice(t.as_bytes());
        }
    }
    if lead_on {
        chunk.bytes = crate::fanlead::apply(&chunk.bytes, flavor);
    }
    if let Some(p) = smoothing.as_ref() {
        chunk.bytes = crate::equalizer::apply(&chunk.bytes, p);
    }
    if absolute_e_mode(c) {
        // The lines before the tool change get longer or shorter, so its place moves with them.
        chunk.change_at = chunk
            .change_at
            .and_then(|at| chunk.bytes.get(..at))
            .map(|before| absolute_e(before, e_reset_line(flavor)).len());
        chunk.bytes = absolute_e(&chunk.bytes, e_reset_line(flavor));
    }
    if crate::firmware::truthy(c, "gcode_comments") {
        chunk.bytes = add_comments(&chunk.bytes);
    }
    #[allow(clippy::cast_possible_truncation, reason = "seconds of a layer")]
    let change_f32 = change_time as f32;
    let mut tools: Vec<u8> = l.paths.iter().map(|p| p.tool.max(1)).collect();
    tools.sort_unstable();
    tools.dedup();
    let marker = crate::firmware::layer_marker(l.time_s + change_f32, &chunk.e_units, &tools);
    chunk.bytes.extend_from_slice(marker.as_bytes());
    chunk.change_time_s = f64::from(change_f32);
    chunk.error = error;
    chunk.zone_travels = zone_travels;
    chunk
}

/// Notes the travel leg `a`-`b`, written before path `pi` of `l`, when it runs into one of `router`'s zones: the
/// collision check reports it ([`crate::collide::plate::add_written_travels`]). It counts for the object the travel
/// leaves, else the one it goes to (the prime tower after the plate's `objects`), as the check's own travels do; a
/// travel of no object (between skirt paths) is left out.
fn note_zone_travel(
    list: &mut Vec<crate::collide::plate::WrittenTravel>,
    router: Option<&crate::zoneroute::Router>,
    (l, objects): (&LayerPaths, u32),
    pi: usize,
    (a, b): (Point, Point),
) {
    let Some((zone, p)) = router.and_then(|r| r.enters([a.x_mm(), a.y_mm()], [b.x_mm(), b.y_mm()])) else {
        return;
    };
    let owner_of = |q: &crate::output::PathInfo| match q.feature {
        Feature::PrimeTower => Some(objects),
        Feature::Skirt | Feature::Custom => None,
        _ => (q.owner != crate::preview::OBJECT_NONE).then_some(u32::from(q.owner)),
    };
    let left = pi.checked_sub(1).and_then(|k| l.paths.get(k)).and_then(owner_of);
    let Some(owner) = left.or_else(|| l.paths.get(pi).and_then(owner_of)) else {
        return;
    };
    let segments = |paths: &[crate::output::PathInfo]| {
        paths
            .iter()
            .map(|q| l.path_points(q).len().saturating_sub(1))
            .sum::<usize>()
    };
    let segment = segments(l.paths.get(..pi).unwrap_or(&[]));
    let total = segments(&l.paths).max(1);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "preview data is f32, and a layer has far fewer segments than f32 counts exactly"
    )]
    list.push(crate::collide::plate::WrittenTravel {
        layer: l.index,
        segment: u32::try_from(segment).unwrap_or(u32::MAX),
        share: (segment as f32 / total as f32).min(1.0),
        owner,
        zone: u32::try_from(zone).unwrap_or(u32::MAX),
        at: [p[0] as f32, p[1] as f32, l.z],
    });
}

/// The lift height (thousandths of a mm), whether a travel at height `zmm` lifts (`retract_lift_above` and
/// `_below`), the extra length on unretract and the unretract feed of a retraction config.
fn lift_and_restart(rc: &PrintConfig, zmm: f64) -> (i64, bool, i64, i64) {
    let hop = if rc.z_hop > 0.0 {
        e_units(rc.z_hop) / 100
    } else {
        0
    };
    let lift_ok = hop > 0
        && zmm >= rc.retract_lift_above
        && (rc.retract_lift_below <= 0.0 || zmm <= rc.retract_lift_below);
    let deretract = if rc.deretraction_speed > 0.0 {
        rc.deretraction_speed
    } else {
        rc.retraction_speed
    };
    (hop, lift_ok, e_units(rc.retract_restart_extra), feed(deretract))
}

/// What a wipe reads (Orca: `Wipe`, `GCode::retract`).
struct Wipe<'a> {
    /// Where the nozzle is.
    cursor: Point,
    /// The nozzle offset the moves are written less (`griffin::shifted`).
    off: Point,
    /// The last extrusion's points; a closed loop repeats its first point.
    path: &'a [Point],
    /// Wipe on along the path from its second point (a loop) rather than back along it.
    forward: bool,
    /// The retraction length in E units.
    retract: i64,
    retract_feed: i64,
    /// Share of the retraction done fast before the wipe, 0 to 1.
    before: f64,
    distance_mm: f64,
    /// The acceleration line the wipe runs at, written after its feed rate (empty when already in effect).
    accel: &'a str,
    speed_mm_s: f64,
}

/// The wipe speed in mm/s: the speed of the extrusion just made when `role_based_wipe_speed` is on (it
/// is by default), else `wipe_speed` (mm/s, or a percent of the travel speed, 80 by default); never under 10.
fn wipe_speed_mm_s(c: &PrintConfig, current_feed: i64) -> f64 {
    #[allow(clippy::cast_precision_loss, reason = "feed rates are small")]
    let role = if current_feed > 0 {
        Some(current_feed as f64 / 60.0)
    } else {
        None
    };
    let based = match c.raw.get("role_based_wipe_speed") {
        Some(serde_json::Value::Bool(v)) => *v,
        Some(serde_json::Value::String(t)) => t != "0" && !t.eq_ignore_ascii_case("false"),
        Some(serde_json::Value::Number(n)) => n.as_f64().is_some_and(|v| v != 0.0),
        _ => true,
    };
    let absolute = match c.raw.get("wipe_speed") {
        Some(v) => crate::config::float_or_percent(v, c.travel_speed).unwrap_or(0.8 * c.travel_speed),
        None => 0.8 * c.travel_speed,
    };
    let speed = if based { role.unwrap_or(absolute) } else { absolute };
    speed.max(10.0)
}

/// Whether a retraction with `rc` wipes along `path` ([`retract_wiping`]).
fn wipes(rc: &PrintConfig, path: &[Point]) -> bool {
    rc.wipe && rc.wipe_distance > 0.0 && path.len() >= 2
}

/// a retraction that wipes along `path` from `at` when wipe is on and there is a path (orca's
/// `GCode::retract`), else a plain one; the wipe's result when it wiped. `accel` gives the wipe's acceleration
/// line ([`crate::motion::Motion::wipe_lines`]); it is asked only when the retraction wipes.
#[allow(
    clippy::too_many_arguments,
    reason = "the retraction's parts, each from its own place"
)]
fn retract_wiping(
    b: &mut Vec<u8>,
    style: Retraction,
    (rc, c): (&PrintConfig, &PrintConfig),
    (at, path, forward): (Point, &[Point], bool),
    (retract, retract_feed): (i64, i64),
    speed_feed: i64,
    off: Point,
    accel: &mut dyn FnMut() -> String,
) -> Option<Wiped> {
    if !wipes(rc, path) {
        retract_move(b, style, -retract, retract_feed);
        return None;
    }
    let accel = accel();
    Some(wipe_retract(
        b,
        style,
        &Wipe {
            cursor: at,
            off,
            path,
            forward,
            retract,
            retract_feed,
            before: rc.raw_number("retract_before_wipe", 100.0).clamp(0.0, 100.0) / 100.0,
            distance_mm: rc.wipe_distance,
            speed_mm_s: wipe_speed_mm_s(c, speed_feed),
            accel: &accel,
        },
    ))
}

/// What the wipe left behind.
struct Wiped {
    /// The feed rate the writer is left at, mm/min.
    feed: i64,
    /// where the nozzle stops
    end: Point,
}

/// Retracts the way Orca does with wipe on (`GCode::retract`, `Wipe::calculateWipeRetractionLengths`,
/// `Wipe::wipe`): the share before the wipe goes first at the retraction speed, then the nozzle follows the
/// last path for `wipe_distance` at the wipe speed while the rest of the retraction, as much as the retraction
/// speed allows in that time, comes off along it; whatever is left is retracted after.
fn wipe_retract(b: &mut Vec<u8>, style: Retraction, w: &Wipe<'_>) -> Wiped {
    let off = w.off;
    // The points the nozzle goes through: from where it is, along the path.
    let mut pts: Vec<Point> = vec![w.cursor];
    if w.forward {
        pts.extend(w.path.iter().skip(1).copied());
    } else {
        pts.extend(w.path.iter().rev().skip(1).copied());
    }
    // The wipe path ends `distance_mm` from its start.
    let mut walk: Vec<(Point, f64)> = Vec::new();
    let mut left = w.distance_mm;
    for pair in pts.windows(2) {
        let [a, z] = pair else { continue };
        let len = a.dist_mm(*z);
        if len <= left {
            walk.push((*z, len));
            left -= len;
        } else {
            let t = left / len;
            #[allow(clippy::cast_possible_truncation, reason = "a point between two i32 points")]
            let p = Point::new(
                (f64::from(a.x) + (f64::from(z.x) - f64::from(a.x)) * t).round() as i32,
                (f64::from(a.y) + (f64::from(z.y) - f64::from(a.y)) * t).round() as i32,
            );
            walk.push((p, left));
            left = 0.0;
        }
        if left <= 1e-9 {
            break;
        }
    }
    let path_mm: f64 = walk.iter().map(|s| s.1).sum();
    let total = e_mm(w.retract);
    // How much comes off before and during the wipe.
    let mut before = total * w.before;
    let remaining = total - before;
    let mut during = 0.0;
    if remaining > EPS_E {
        #[allow(clippy::cast_precision_loss, reason = "feed rates are small")]
        let feed_mm_s = w.retract_feed as f64 / 60.0;
        let possible = feed_mm_s * path_mm / w.speed_mm_s;
        if possible > EPS_E {
            if possible - remaining > EPS_E {
                during = remaining;
            } else {
                before += remaining - possible;
                during = possible;
            }
        } else {
            // Nothing to gain along the path: all of it comes off first.
        }
    }
    let mut retracted = 0.0;
    if style.firmware {
        // The firmware does the whole retraction in one command; the wipe moves carry no E.
        retract_move(b, style, -1, w.retract_feed);
        (before, during, retracted) = (0.0, 0.0, total);
    } else if before > EPS_E {
        retract_move(b, style, -e_units(before), w.retract_feed);
        retracted += before;
    }
    let _ = before;
    b.extend_from_slice(b";WIPE_START\n");
    let feed = feed(w.speed_mm_s);
    b.extend_from_slice(b"G1 F");
    put_int(b, feed);
    b.push(b'\n');
    b.extend_from_slice(w.accel.as_bytes());
    let span = path_mm.max(1e-6);
    let end = walk.last().map_or(w.cursor, |s| s.0);
    for (p, len) in walk {
        let de = during * len / span;
        b.extend_from_slice(b"G1");
        put_xy(b, off, p);
        if de.abs() > f64::EPSILON {
            b.extend_from_slice(b" E");
            put_fixed(b, -e_units(de), 5);
            retracted += de;
        }
        b.push(b'\n');
    }
    b.extend_from_slice(b";WIPE_END\n");
    // Whatever the wipe did not take, as long as it is worth a move.
    let rest = total - retracted;
    if rest > EPS_E {
        retract_move(b, style, -e_units(rest), w.retract_feed);
    }
    Wiped { feed, end }
}

/// Orca's `EPSILON`: retraction lengths below it count as nothing, mm.
const EPS_E: f64 = 1e-4;

/// Appends `text` as lines, ending with a newline; nothing for empty text.
/// [`push_lines`] for a `String`.
fn push_text(s: &mut String, text: &str) {
    if !text.is_empty() {
        s.push_str(text);
        if !text.ends_with('\n') {
            s.push('\n');
        }
    }
}

/// Net extrusion of a change template's own moves (`G0` to `G3` with an `E`, relative extrusion), mm: before the line
/// that selects the new tool (`T<n>`, or Bambu Lab's `M1020 S<n>`), and from it on.
fn change_extrusion_mm(text: &str) -> (f64, f64) {
    let (mut before, mut after, mut switched) = (0.0, 0.0, false);
    for line in text.lines() {
        let code = line.split(';').next().unwrap_or("").trim();
        let mut words = code.split_ascii_whitespace();
        let Some(cmd) = words.next() else { continue };
        let is_tool = (cmd.len() > 1 && cmd.starts_with('T') && cmd[1..].chars().all(|c| c.is_ascii_digit()))
            || (cmd == "M1020" && code.contains(" S"));
        if is_tool {
            switched = true;
            continue;
        }
        if !matches!(cmd, "G0" | "G1" | "G2" | "G3") {
            continue;
        }
        if let Some(e) = words
            .find_map(|w| w.strip_prefix('E'))
            .and_then(|v| v.parse::<f64>().ok())
        {
            if switched {
                after += e;
            } else {
                before += e;
            }
        }
    }
    (before, after)
}

/// Filament the in-printer flush of a change template uses, mm: the `;VG1 E<length>` lines between `; VFLUSH_START`
/// and `; VFLUSH_END` (the deretracts before the start are not flush).
fn virtual_flush_mm(text: &str) -> f64 {
    let mut inside = false;
    let mut mm = 0.0;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("; VFLUSH_START") {
            inside = true;
        } else if t.starts_with("; VFLUSH_END") {
            inside = false;
        } else if inside && let Some(rest) = t.strip_prefix(";VG1 ") {
            mm += rest
                .split_ascii_whitespace()
                .find_map(|w| w.strip_prefix('E'))
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|v| *v > 0.0)
                .unwrap_or(0.0);
        }
    }
    mm
}

/// The volume nozzle `nozzle` (0-based) holds, mm3 (`nozzle_volume`): the entry of its own extruder variant when the
/// list has one per variant (`printer_extruder_id`, `printer_extruder_variant`, the extruder's `extruder_type` and
/// `nozzle_volume_type`), else the nozzle's entry. 0 when the printer gives none.
fn nozzle_volume(c: &PrintConfig, nozzle: usize) -> f64 {
    let strings = |k: &str| -> Vec<String> {
        match c.raw.get(k) {
            Some(serde_json::Value::Array(a)) => a
                .iter()
                .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
                .collect(),
            Some(serde_json::Value::String(t)) => t
                .split([';', ','])
                .map(|x| x.trim().trim_matches('"').to_owned())
                .collect(),
            _ => Vec::new(),
        }
    };
    let vols: Vec<f64> = strings("nozzle_volume")
        .iter()
        .filter_map(|v| v.trim().parse().ok())
        .collect();
    let ids = strings("printer_extruder_id");
    let variants = strings("printer_extruder_variant");
    let id = (nozzle + 1).to_string();
    if vols.len() == ids.len() && ids.len() == variants.len() && ids.iter().filter(|i| **i == id).count() > 1
    {
        let types = strings("extruder_type");
        let sizes = strings("nozzle_volume_type");
        let pick = |v: &[String], d: &str| {
            v.get(nozzle)
                .or_else(|| v.first())
                .cloned()
                .unwrap_or_else(|| d.to_owned())
        };
        let want = format!("{} {}", pick(&types, "Direct Drive"), pick(&sizes, "Standard"));
        let at = (0..ids.len())
            .find(|&i| ids.get(i) == Some(&id) && variants.get(i) == Some(&want))
            .or_else(|| ids.iter().position(|i| *i == id));
        return at.and_then(|i| vols.get(i)).copied().unwrap_or(0.0);
    }
    vols.get(nozzle).or_else(|| vols.first()).copied().unwrap_or(0.0)
}

fn push_lines(b: &mut Vec<u8>, text: &str) {
    if text.is_empty() {
        return;
    }
    b.extend_from_slice(text.as_bytes());
    if !text.ends_with('\n') {
        b.push(b'\n');
    }
}

/// How the flavor and the profile write a retraction (`GCodeWriter::_retract`, `unretract`): an `E` move, or
/// firmware retraction (`G10` and `G11`, `G22` and `G23` on Machinekit), with `M103` and `M101` round the
/// extruder on `MakerWare` and `Sailfish`.
#[derive(Clone, Copy)]
struct Retraction {
    flavor: GcodeFlavor,
    firmware: bool,
    /// Absolute extruder distances on a flavor that takes `G92 E0` (`GCodeWriter::reset_e`): a firmware
    /// unretraction is followed by one.
    reset_e: bool,
}

impl Retraction {
    fn of(c: &PrintConfig, flavor: GcodeFlavor) -> Self {
        Self {
            flavor,
            firmware: crate::firmware::truthy(c, "use_firmware_retraction"),
            reset_e: absolute_e_mode(c) && takes_e_reset(flavor),
        }
    }

    /// Whether the printer is asked to retract at all: a length, or the firmware's own.
    fn active(self, length: i64) -> bool {
        length > 0 || self.firmware
    }

    /// `M103` after a retraction and `M101` before an unretraction: `MakerWare` only.
    fn extruder_toggle(self) -> bool {
        self.flavor == GcodeFlavor::MakerWare
    }
}

/// Whether the flavor takes `G92 E0` (`GCodeWriter::reset_e` writes none on Mach3, `MakerWare` and `Sailfish`).
fn takes_e_reset(flavor: GcodeFlavor) -> bool {
    !matches!(
        flavor,
        GcodeFlavor::Mach3 | GcodeFlavor::MakerWare | GcodeFlavor::Sailfish
    )
}

/// A retraction (`e` below 0) or an unretraction (above 0) at feed rate `f`.
fn retract_move(b: &mut Vec<u8>, style: Retraction, e: i64, f: i64) {
    if e > 0 && style.extruder_toggle() {
        b.extend_from_slice(b"M101 ; extruder on\n");
    }
    if style.firmware {
        let machinekit = style.flavor == GcodeFlavor::Machinekit;
        match (e < 0, machinekit) {
            (true, false) => b.extend_from_slice(b"G10 ; retract\n"),
            (true, true) => b.extend_from_slice(b"G22 ; retract\n"),
            (false, false) => b.extend_from_slice(b"G11 ; unretract\n"),
            (false, true) => b.extend_from_slice(b"G23 ; unretract\n"),
        }
        if e > 0 && style.reset_e {
            b.extend_from_slice(b"G92 E0\n");
        }
    } else {
        b.extend_from_slice(b"G1 E");
        put_fixed(b, e, 5);
        b.extend_from_slice(b" F");
        put_int(b, f);
        b.push(b'\n');
    }
    if e < 0 && style.extruder_toggle() {
        b.extend_from_slice(b"M103 ; extruder off\n");
    }
}

/// The point one nozzle width behind `start`, against the way the loop goes on to `next`.
fn before_start(start: Point, next: Point) -> Option<Point> {
    let (dx, dy) = (next.x_mm() - start.x_mm(), next.y_mm() - start.y_mm());
    let len = dx.m_hypot(dy);
    (len > 1e-6).then(|| {
        Point::from_mm(
            start.x_mm() - dx / len * APPROACH_MM,
            start.y_mm() - dy / len * APPROACH_MM,
        )
    })
}

/// How far before a loop's start the nozzle lands when it wipes before an external loop, mm.
const APPROACH_MM: f64 = 0.4;

/// How far the nozzle moves into the part at the end of a wall loop, mm.
const LOOP_WIPE_MM: f64 = 0.1;

/// The point [`LOOP_WIPE_MM`] into the part from `end`, the last point of the closed loop
/// `pts`: to the left of the way it was going for a counterclockwise loop, to the right for a clockwise one.
fn inward_wipe_point(pts: &[Point], end: Point) -> Option<Point> {
    let before = pts.iter().rev().skip(1).find(|q| q.dist_mm(end) > 0.02)?;
    let (dx, dy) = (end.x_mm() - before.x_mm(), end.y_mm() - before.y_mm());
    let len = dx.m_hypot(dy);
    if len < 1e-9 {
        return None;
    }
    let side = if crate::geom::area2(pts) >= 0 { 1.0 } else { -1.0 };
    let (nx, ny) = (-dy / len * side, dx / len * side);
    Some(Point::from_mm(
        end.x_mm() + nx * LOOP_WIPE_MM,
        end.y_mm() + ny * LOOP_WIPE_MM,
    ))
}

/// What a travel's route reads: the layer's combing layout, the detour limit and the keep-out zones.
struct TravelPlanner<'a> {
    layout: Option<&'a crate::travel::Layout>,
    comb: bool,
    detour: Detour,
    /// The zones the travel goes round, None when it has none or ignores them (to or from custom G-code).
    zones: Option<&'a crate::zoneroute::Router>,
    z_mm: f64,
}

impl TravelPlanner<'_> {
    /// The route of a travel to `start`: combed from `from`, then round the zones from `zone_from` (where the
    /// nozzle really is, when that differs at the start of a layer). With no layout the travel is straight. Also the
    /// lift over a zone no way round clears, thousandths.
    fn plan(
        &self,
        from: Point,
        zone_from: Point,
        start: Point,
    ) -> (Option<crate::travel::Plan>, Option<i64>) {
        let plan = self.layout.map(|lay| {
            let limit = match self.detour {
                Detour::Mm(v) => v,
                Detour::Percent(p) => from.dist_mm(start) * p / 100.0,
            };
            lay.plan(from, start, self.comb, limit)
        });
        let Some(zr) = self.zones.filter(|_| zone_from != start) else {
            return (plan, None);
        };
        // The planned route starts at `from`; from anywhere else the travel goes straight.
        let legs = match plan.as_ref() {
            Some(p) if zone_from == from => p.route.clone(),
            _ => vec![start],
        };
        let mut at = zone_from;
        let mut routed: Vec<Point> = Vec::with_capacity(legs.len());
        let mut around = false;
        let mut zone_lift: Option<i64> = None;
        for q in legs {
            match zr.route([at.x_mm(), at.y_mm()], [q.x_mm(), q.y_mm()], self.z_mm) {
                crate::zoneroute::Route::Around(way) => {
                    around = true;
                    let k = way.len().saturating_sub(1);
                    routed.extend(way.iter().take(k).map(|w| Point::from_mm(w[0], w[1])));
                    routed.push(q);
                }
                crate::zoneroute::Route::Lift(h) => {
                    #[allow(
                        clippy::cast_possible_truncation,
                        reason = "a lift of a few mm in thousandths"
                    )]
                    let h = (h * 1000.0).round() as i64;
                    zone_lift = Some(zone_lift.map_or(h, |v| v.max(h)));
                    routed.push(q);
                }
                crate::zoneroute::Route::Clear | crate::zoneroute::Route::Blocked => routed.push(q),
            }
            at = q;
        }
        if around || zone_lift.is_some() {
            (
                Some(crate::travel::Plan {
                    route: routed,
                    internal: false,
                }),
                zone_lift,
            )
        } else {
            (plan, None)
        }
    }
}

/// The most a combed route may be longer than the straight travel.
#[derive(Debug, Clone, Copy)]
enum Detour {
    Mm(f64),
    Percent(f64),
}

/// `max_travel_detour_distance`: mm, or a percent of the travel; 0 means no limit.
fn detour_limit(cfg: &PrintConfig) -> Detour {
    let text = match cfg.raw.get("max_travel_detour_distance") {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Array(a)) => a.first().and_then(|v| v.as_str()).unwrap_or("0").to_owned(),
        Some(v) => v.to_string(),
        None => "0".to_owned(),
    };
    match text.trim().strip_suffix('%') {
        Some(p) => Detour::Percent(p.trim().parse().unwrap_or(0.0)),
        None => Detour::Mm(text.trim().parse().unwrap_or(0.0)),
    }
}

/// How far a fitted arc may stray from the points it replaces, mm. Orca's
/// `LayerRegion::simplify_path` and `Layer::simplify_support` pick it per role:
/// sparse infill 0.04, support 0.0375, everything else the `resolution` setting.
fn arc_tolerance(c: &PrintConfig, feature: Feature) -> f64 {
    match feature {
        Feature::SparseInfill => 0.04,
        Feature::Support | Feature::SupportInterface => 0.0375,
        _ => c
            .raw
            .get("resolution")
            .and_then(|v| match v {
                serde_json::Value::Number(n) => n.as_f64(),
                serde_json::Value::String(t) => t.trim().parse().ok(),
                _ => None,
            })
            .filter(|r| *r > 0.0)
            .unwrap_or(0.012),
    }
}

/// Thousandths of a millimeter, for an arc's center offset.
#[allow(
    clippy::cast_possible_truncation,
    reason = "offsets are far below 2^40 thousandths"
)]
fn e_units_mm(mm: f64) -> i64 {
    (mm * 1000.0).round() as i64
}

fn put_xy(b: &mut Vec<u8>, off: Point, p: Point) {
    // Ultimaker writes the second print core's moves less its nozzle offset (griffin.rs).
    let p = crate::griffin::shifted(p, off);
    b.extend_from_slice(b" X");
    put_fixed(b, round_div(i64::from(p.x), 10), 3);
    b.extend_from_slice(b" Y");
    put_fixed(b, round_div(i64::from(p.y), 10), 3);
}

fn round_div(v: i64, d: i64) -> i64 {
    (v + d / 2).div_euclid(d)
}

/// Writes an integer.
fn put_int(b: &mut Vec<u8>, v: i64) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    let neg = v < 0;
    let mut u = v.unsigned_abs();
    loop {
        i -= 1;
        if let Some(slot) = buf.get_mut(i) {
            #[allow(clippy::cast_possible_truncation, reason = "a single digit")]
            {
                *slot = b'0' + (u % 10) as u8;
            }
        }
        u /= 10;
        if u == 0 || i == 0 {
            break;
        }
    }
    if neg {
        b.push(b'-');
    }
    b.extend_from_slice(buf.get(i..).unwrap_or(&[]));
}

/// Writes `v / 10^decimals` with trailing zeros removed.
fn put_fixed(b: &mut Vec<u8>, v: i64, decimals: u32) {
    let scale = 10i64.pow(decimals);
    if v < 0 {
        b.push(b'-');
    }
    let u = v.unsigned_abs();
    let scale_u = scale.unsigned_abs();
    #[allow(clippy::cast_possible_wrap, reason = "quotient of an i64 magnitude")]
    put_int(b, (u / scale_u) as i64);
    let mut frac = u % scale_u;
    if frac == 0 {
        return;
    }
    let mut digits = decimals;
    while frac.is_multiple_of(10) {
        frac /= 10;
        digits -= 1;
    }
    b.push(b'.');
    let mut buf = [b'0'; 20];
    let mut i = digits as usize;
    while i > 0 {
        i -= 1;
        if let Some(slot) = buf.get_mut(i) {
            #[allow(clippy::cast_possible_truncation, reason = "a single digit")]
            {
                *slot = b'0' + (frac % 10) as u8;
            }
        }
        frac /= 10;
    }
    b.extend_from_slice(buf.get(..digits as usize).unwrap_or(&[]));
}

/// Whether a wall path is a closed loop: it ends within a millimeter of its start (the seam gap leaves the
/// end a little short of it).
/// a loop of walls, skirt or brim, which the wipe follows on past its start
pub(crate) fn wipes_forward(pts: &[Point], f: Feature) -> bool {
    is_loop(pts)
        && matches!(
            f,
            Feature::OuterWall | Feature::InnerWall | Feature::OverhangWall | Feature::Skirt | Feature::Brim
        )
}

pub(crate) fn is_loop(pts: &[Point]) -> bool {
    pts.len() > 2
        && match (pts.first(), pts.last()) {
            (Some(a), Some(b)) => a.dist_mm(*b) < 1.0,
            _ => false,
        }
}

/// Orca's lift kinds (`LiftType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lift {
    Normal,
    Slope,
    Spiral,
    /// A `PrusaSlicer` filament's ramping lift ([`crate::ramplift`]): along the whole travel from where its retraction
    /// ends, and at a layer change from the old layer whether or not it retracts.
    Ramp,
}

impl Lift {
    /// The lift of a travel that retracts (Orca `GCode::needs_retraction`): Auto Lift spirals when the travel's
    /// start crosses an overhang (`over`) and slopes otherwise, the others are their own kind
    /// (`GCode::to_lift_type`).
    fn of_travel(rc: &PrintConfig, over: impl FnOnce() -> bool) -> Self {
        match z_hop_kind(rc).as_str() {
            "Spiral Lift" => Lift::Spiral,
            "Auto Lift" if over() => Lift::Spiral,
            "Slope Lift" | "Auto Lift" => Lift::Slope,
            RAMP_LIFT => Lift::Ramp,
            _ => Lift::Normal,
        }
    }

    /// The lift at a layer change (Orca `GCode::change_layer`): Auto Lift spirals, the others are their own kind.
    fn of_layer_change(rc: &PrintConfig) -> Self {
        match z_hop_kind(rc).as_str() {
            "Spiral Lift" | "Auto Lift" => Lift::Spiral,
            "Slope Lift" => Lift::Slope,
            RAMP_LIFT => Lift::Ramp,
            _ => Lift::Normal,
        }
    }

    /// The lift made at once before custom G-code inside or at the start of a layer (Orca `GCode::retract` with
    /// `apply_instantly`, `GCodeWriter::eager_lift`): a spiral unless the kind is Normal Lift.
    fn of_block(rc: &PrintConfig) -> Self {
        match z_hop_kind(rc).as_str() {
            "Spiral Lift" | "Auto Lift" | "Slope Lift" => Lift::Spiral,
            _ => Lift::Normal,
        }
    }
}

/// The `z_hop_types` value of the ramp lift ([`Lift::Ramp`]).
const RAMP_LIFT: &str = "Ramp Lift";

/// Whether a filament's lifts are ramp lifts.
fn ramp_kind(rc: &PrintConfig) -> bool {
    z_hop_kind(rc) == RAMP_LIFT
}

/// A plain lift straight up to `z_to` (thousandths).
fn write_normal_lift(b: &mut Vec<u8>, z_to: i64, z_feed: i64) {
    b.extend_from_slice(b"G1 Z");
    put_fixed(b, z_to, 3);
    b.extend_from_slice(b" F");
    put_int(b, z_feed);
    b.push(b'\n');
}

/// `travel_slope`, the angle a lift climbs at, degrees from horizontal: 3 when it is unset, not a number, or
/// at or under 0.5 (a climb over 40 times its rise); 90 and over climb straight up.
fn travel_slope_deg(rc: &PrintConfig) -> f64 {
    crate::motion::raw_f(rc, "travel_slope")
        .filter(|a| a.is_finite() && *a > 0.5)
        .map_or(3.0, |a| a.min(90.0))
}

/// How far a lift of `rise_mm` runs across at the `travel_slope` angle, mm; 0 at 90 degrees.
fn lift_run(rc: &PrintConfig, rise_mm: f64) -> f64 {
    let angle = travel_slope_deg(rc);
    if angle >= 90.0 {
        return 0.0;
    }
    rise_mm / angle.to_radians().m_tan()
}

/// The radius of a spiral lift that climbs `rise_mm` in one turn at the `travel_slope` angle: the turn's
/// circumference is the run of that rise at that angle.
fn spiral_radius(rc: &PrintConfig, rise_mm: f64) -> f64 {
    lift_run(rc, rise_mm) / std::f64::consts::TAU
}

/// Whether the turn of a spiral lift from `from` around the point `ij` (mm) away stays on the printable area and
/// clear of the keep-out zones. Leaving this to the firmware sends the nozzle past the edge of a part near it,
/// which Klipper refuses as a move out of range. The center must be on the bed and the circle clear of every edge
/// and zone; an unknown bed always fits.
fn spiral_fits(
    rc: &PrintConfig,
    zones: Option<&crate::zoneroute::Router>,
    from: Point,
    ij: [f64; 2],
) -> bool {
    let (cx, cy) = (from.x_mm() + ij[0], from.y_mm() + ij[1]);
    let r = ij[0].m_hypot(ij[1]);
    if zones.is_some_and(|z| !z.circle_clear([cx, cy], r)) {
        return false;
    }
    let bed = &rc.printable_area;
    if bed.len() < 3 {
        return true;
    }
    let mut inside = false;
    for (a, b) in bed.iter().zip(bed.iter().cycle().skip(1)) {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l2 = dx * dx + dy * dy;
        let t = if l2 > 0.0 {
            (((cx - a[0]) * dx + (cy - a[1]) * dy) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        if (a[0] + dx * t - cx).m_hypot(a[1] + dy * t - cy) < r {
            return false;
        }
        if (a[1] > cy) != (b[1] > cy) && cx < dx * (cy - a[1]) / dy + a[0] {
            inside = !inside;
        }
    }
    inside
}

/// Printers whose firmware takes a spiral lift as one helical arc (`G17`, then `G3 Z.. I.. J.. P1`) even with
/// arc fitting off. Their makers' slicer (Bambu Studio 2.8.4, as a black box, 2026-10-11) writes every spiral
/// lift that way on these models with `enable_arc_fitting` 0, never as short moves. The H2S and H2C are left
/// out until they are checked the same way. The list is read from `printer_model`, as the profile names it.
const HELICAL_LIFT_PRINTERS: &[&str] = &[
    "Bambu Lab A1",
    "Bambu Lab A1 mini",
    "Bambu Lab P1P",
    "Bambu Lab P1S",
    "Bambu Lab X1 Carbon",
    "Bambu Lab X1E",
    "Bambu Lab P2S",
    "Bambu Lab H2D",
];

/// Whether a spiral lift is written as one helical arc: with arc fitting on, or on a printer known to take it.
fn helical_lift(rc: &PrintConfig) -> bool {
    crate::firmware::truthy(rc, "enable_arc_fitting")
        || rc
            .raw
            .get("printer_model")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|m| HELICAL_LIFT_PRINTERS.contains(&m))
}

/// Orca's spiral lift (`GCodeWriter::_spiral_travel_to_z`): one counterclockwise turn from `from` around the
/// point `ij` (mm) away, climbing from `z_from` to `z_to` (thousandths) at the Z feed rate. As one `G3 ... P1`
/// arc when [`helical_lift`] says the printer takes it; otherwise short moves round the circle, their count set by
/// the profile's resolution (8 at 0.01 mm, 4 to 16).
fn write_spiral_lift(
    b: &mut Vec<u8>,
    off: Point,
    rc: &PrintConfig,
    from: Point,
    ij: [f64; 2],
    z: [i64; 2],
    z_feed: i64,
) {
    let [i, j] = ij;
    let [z_from, z_to] = z;
    // Orca's wording with `gcode_comments` (GCodeWriter::_spiral_travel_to_z).
    let comments = crate::firmware::truthy(rc, "gcode_comments");
    if helical_lift(rc) {
        b.extend_from_slice(if comments {
            b"G17 ; XY plane for arc\nG3 Z"
        } else {
            b"G17\nG3 Z"
        });
        put_fixed(b, z_to, 3);
        #[allow(
            clippy::cast_possible_truncation,
            reason = "offsets of a few mm in thousandths"
        )]
        let (ti, tj) = ((i * 1000.0).round() as i64, (j * 1000.0).round() as i64);
        b.extend_from_slice(b" I");
        put_fixed(b, ti, 3);
        b.extend_from_slice(b" J");
        put_fixed(b, tj, 3);
        b.extend_from_slice(b" P1 F");
        put_int(b, z_feed);
        if comments {
            b.extend_from_slice(b" ; spiral lift Z");
        }
        b.push(b'\n');
        return;
    }
    let resolution = crate::motion::raw_f(rc, "resolution")
        .filter(|r| *r > 0.0)
        .unwrap_or(0.012);
    #[allow(clippy::cast_possible_truncation, reason = "a small count")]
    let segments = ((8.0 * 0.01 / resolution).round() as i64).clamp(4, 16);
    let (px, py) = (from.x_mm(), from.y_mm());
    let (cx, cy) = (px + i, py + j);
    let radius = i.m_hypot(j);
    let a0 = (py - cy).m_atan2(px - cx);
    if comments {
        b.extend_from_slice(b";spiral lift Z\n");
    }
    b.extend_from_slice(b"G1 F");
    put_int(b, z_feed);
    b.push(b'\n');
    for k in 1..segments {
        #[allow(clippy::cast_precision_loss, reason = "a small count")]
        let t = k as f64 / segments as f64;
        let a = a0 + std::f64::consts::TAU * t;
        b.extend_from_slice(b"G1");
        put_xy(
            b,
            off,
            Point::from_mm(cx + radius * a.m_cos(), cy + radius * a.m_sin()),
        );
        b.extend_from_slice(b" Z");
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_precision_loss,
            reason = "z in thousandths"
        )]
        put_fixed(b, z_from + ((z_to - z_from) as f64 * t).round() as i64, 3);
        b.push(b'\n');
    }
    b.extend_from_slice(b"G1");
    put_xy(b, off, from);
    b.extend_from_slice(b" Z");
    put_fixed(b, z_to, 3);
    b.push(b'\n');
}

/// The lift of a travel along `way` (from where the nozzle is toward the travel's first stop), from the height
/// the nozzle is really at to the lifted one (`z`, thousandths), which at a layer change is the layer's own lift
/// plus the step up from the layer below: a spiral beside the travel, a slope ramp along it, or a plain lift.
/// The spiral turns to the travel's left, else to its right, else the nozzle lifts straight up: its whole turn
/// stays on the bed and out of the keep-out zones. Returns the height the travel itself climbs to when the lift
/// rides on it (a slope too short for its ramp). `feeds` are the travel's and the Z moves'.
#[allow(clippy::too_many_arguments, reason = "the move's parts, each its own value")]
fn write_lift(
    b: &mut Vec<u8>,
    off: Point,
    rc: &PrintConfig,
    kind: Lift,
    way: [Point; 2],
    z: [i64; 2],
    feeds: [i64; 2],
    zones: Option<&crate::zoneroute::Router>,
) -> Option<i64> {
    let [from, to] = way;
    let [z_from, z_to] = z;
    let [travel_feed, z_feed] = feeds;
    let (dx, dy) = (to.x_mm() - from.x_mm(), to.y_mm() - from.y_mm());
    let len = dx.m_hypot(dy);
    #[allow(clippy::cast_precision_loss, reason = "z in thousandths")]
    let rise = (z_to - z_from) as f64 / 1000.0;
    if rise <= 0.0 {
        // Nothing to climb: the nozzle is already that high.
        write_normal_lift(b, z_to, z_feed);
        return None;
    }
    match kind {
        Lift::Spiral if len > 0.0 => {
            let r = spiral_radius(rc, rise);
            let left = [-dy / len * r, dx / len * r];
            let right = [-left[0], -left[1]];
            match [left, right]
                .into_iter()
                .find(|&ij| r > 0.0 && spiral_fits(rc, zones, from, ij))
            {
                Some(ij) => write_spiral_lift(b, off, rc, from, ij, [z_from, z_to], z_feed),
                None => write_normal_lift(b, z_to, z_feed),
            }
            None
        }
        Lift::Slope if len > 0.0 => match slope_point(rc, from, to, rise) {
            Some(mid) => {
                // The ramp is part of the travel and runs at the travel speed.
                b.extend_from_slice(b"G1");
                put_xy(b, off, mid);
                b.extend_from_slice(b" Z");
                put_fixed(b, z_to, 3);
                b.extend_from_slice(b" F");
                put_int(b, travel_feed);
                b.push(b'\n');
                None
            }
            None if lift_run(rc, rise) <= 0.0 => {
                write_normal_lift(b, z_to, z_feed);
                None
            }
            None => Some(z_to),
        },
        _ => {
            write_normal_lift(b, z_to, z_feed);
            None
        }
    }
}

/// A travel along `way` (from where the nozzle is, through the route's stops) that climbs as a ramp lift
/// ([`crate::ramplift`]) from the height `z[0]` (thousandths: the layer's, or the old layer's at a layer change) by up
/// to the lift `z[2]`, on a layer at `z[1]`. When the ramp gets no higher than the layer, the travel moves evenly from
/// its height to the layer's along its whole length instead. Moves that change the height are `G1` with a Z, the rest
/// `G0`, all at the travel feed `feed`. Returns whether the nozzle ends above the layer, to come straight down there.
fn write_ramp_travel(
    b: &mut Vec<u8>,
    off: Point,
    rc: &PrintConfig,
    way: (Point, &[Point]),
    z: [i64; 3],
    feed: i64,
) -> bool {
    let (from, route) = way;
    let [base, layer, hop] = z;
    let mut len = 0.0;
    let mut at = from;
    for &q in route {
        len += at.dist_mm(q);
        at = q;
    }
    #[allow(clippy::cast_precision_loss, reason = "a lift in thousandths")]
    let h = hop as f64 / 1000.0;
    let ramp = crate::ramplift::Ramp::of(
        h,
        crate::ramplift::angle(rc),
        crate::ramplift::Limits::of(rc).as_ref(),
        len,
    );
    #[allow(clippy::cast_possible_truncation, reason = "a lift in thousandths")]
    let rise = |s: f64| (ramp.at(s) * 1000.0).round() as i64;
    let climbs = len > 0.0 && base + rise(len) > layer;
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "heights in thousandths"
    )]
    let height = |s: f64| -> i64 {
        if climbs {
            base + rise(s)
        } else if len > 0.0 {
            base + ((layer - base) as f64 * (s / len).min(1.0)).round() as i64
        } else {
            layer
        }
    };
    let knots = if climbs { ramp.knots(len) } else { Vec::new() };
    let mut written = base;
    let mut put = |b: &mut Vec<u8>, p: Point, zt: i64| {
        if zt == written {
            b.extend_from_slice(b"G0");
            put_xy(b, off, p);
        } else {
            b.extend_from_slice(b"G1");
            put_xy(b, off, p);
            b.extend_from_slice(b" Z");
            put_fixed(b, zt, 3);
            written = zt;
        }
        b.extend_from_slice(b" F");
        put_int(b, feed);
        b.push(b'\n');
    };
    let mut knot = knots.iter().copied().peekable();
    let (mut s0, mut at) = (0.0, from);
    for &q in route {
        let leg = at.dist_mm(q);
        let s1 = s0 + leg;
        while let Some(s) = knot.next_if(|&s| s < s1 - 1e-6) {
            if s > s0 + 1e-6 && leg > 0.0 {
                let t = (s - s0) / leg;
                let p = Point::from_mm(
                    at.x_mm() + (q.x_mm() - at.x_mm()) * t,
                    at.y_mm() + (q.y_mm() - at.y_mm()) * t,
                );
                put(b, p, height(s));
            }
        }
        put(b, q, height(s1));
        (s0, at) = (s1, q);
    }
    written > layer
}

/// The layer's travel acceleration (and jerk) lines before a lift made at once ahead of custom G-code that moves the
/// head: the lift and the template's travels run at it, and nothing restores the print acceleration after the
/// template. Nothing when it is already in effect. `tool` picks the filament slot's settings (the print's own when
/// the layer has no path on that slot).
fn lift_travel_lines(
    motions: &mut [crate::motion::Motion<'_>],
    tool: u8,
    state: &mut crate::motion::Written,
) -> String {
    let i = usize::from(tool);
    let motion = if i < motions.len() {
        motions.get_mut(i)
    } else {
        motions.first_mut()
    };
    motion.map_or_else(String::new, |m| m.travel_lines(false, Feature::Custom, state))
}

/// The wipe's acceleration line ([`crate::motion::Motion::wipe_lines`]) for filament slot `tool`'s settings (the
/// print's own when the layer has no path on that slot); nothing with accelerations off.
fn wipe_accel_lines(
    on: bool,
    motions: &mut [crate::motion::Motion<'_>],
    tool: u8,
    state: &mut crate::motion::Written,
) -> String {
    if !on {
        return String::new();
    }
    let i = usize::from(tool);
    let motion = if i < motions.len() {
        motions.get_mut(i)
    } else {
        motions.first_mut()
    };
    motion.map_or_else(String::new, |m| m.wipe_lines(state))
}

/// The lift made at once before custom G-code, from the height the nozzle is at to the lifted one (`z`,
/// thousandths): for a spiral, a turn beside the nozzle on +X, else on -X, when the nozzle's place is known and
/// the turn fits ([`spiral_fits`]); otherwise straight up.
#[allow(clippy::too_many_arguments, reason = "the move's parts, each its own value")]
fn write_eager_lift(
    b: &mut Vec<u8>,
    off: Point,
    rc: &PrintConfig,
    kind: Lift,
    at: Option<Point>,
    z: [i64; 2],
    z_feed: i64,
    zones: Option<&crate::zoneroute::Router>,
) {
    let [z_from, z_to] = z;
    #[allow(clippy::cast_precision_loss, reason = "z in thousandths")]
    let r = spiral_radius(rc, (z_to - z_from) as f64 / 1000.0);
    let turn = at.filter(|_| kind == Lift::Spiral && r > 0.0).and_then(|from| {
        [[r, 0.0], [-r, 0.0]]
            .into_iter()
            .find(|&ij| spiral_fits(rc, zones, from, ij))
            .map(|ij| (from, ij))
    });
    match turn {
        Some((from, ij)) => write_spiral_lift(b, off, rc, from, ij, z, z_feed),
        None => write_normal_lift(b, z_to, z_feed),
    }
}

/// `initial_layer_travel_speed` in mm/s: a number, or a percent of `travel_speed` (100 percent by default).
pub(crate) fn initial_layer_travel_speed(c: &PrintConfig) -> f64 {
    c.raw
        .get("initial_layer_travel_speed")
        .and_then(|v| crate::config::float_or_percent(v, c.travel_speed))
        .unwrap_or(c.travel_speed)
}

/// `retract_lift_enforce`: on which surfaces a retraction may lift.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LiftEnforce {
    All,
    Top,
    Bottom,
    TopAndBottom,
}

fn lift_enforce(cfg: &PrintConfig) -> LiftEnforce {
    let text = match cfg.raw.get("retract_lift_enforce") {
        Some(serde_json::Value::String(s)) => s.as_str(),
        Some(serde_json::Value::Array(a)) => a.first().and_then(|v| v.as_str()).unwrap_or(""),
        _ => "",
    };
    match text {
        "Top Only" => LiftEnforce::Top,
        "Bottom Only" => LiftEnforce::Bottom,
        "Top and Bottom" => LiftEnforce::TopAndBottom,
        _ => LiftEnforce::All,
    }
}

/// Whether a retraction lifts here (Orca `GCode::retract`): always for all surfaces; on the first layer for
/// bottom only and top and bottom; after top surface or ironing for top only and top and bottom; else never.
fn lift_allowed(cfg: &PrintConfig, first_layer: bool, last_fill: Option<Feature>) -> bool {
    match lift_enforce(cfg) {
        LiftEnforce::All => true,
        LiftEnforce::Bottom | LiftEnforce::TopAndBottom if first_layer => true,
        LiftEnforce::Top | LiftEnforce::TopAndBottom => {
            matches!(last_fill, Some(Feature::TopSurface | Feature::Ironing))
        }
        LiftEnforce::Bottom => false,
    }
}

/// Whether a filament lifts with Auto Lift, so the slice keeps the overhangs its travels spiral over.
pub(crate) fn auto_lift(cfg: &PrintConfig) -> bool {
    cfg.z_hop > 0.0
        && match cfg.raw.get("z_hop_types") {
            Some(serde_json::Value::Array(a)) => a.iter().any(|v| v.as_str() == Some("Auto Lift")),
            Some(serde_json::Value::String(s)) => s.split(',').any(|k| k.trim() == "Auto Lift"),
            _ => false,
        }
}

/// Whether the start of a travel from `from` toward `to` crosses an overhang (orca `is_through_overhang`):
/// the travel cut to the length a slope lift climbs over, at the largest lift of any filament.
fn over_overhang(
    c: &PrintConfig,
    rc: &PrintConfig,
    hangs: &crate::perimeters::Shapes,
    from: Point,
    to: Point,
) -> bool {
    let most = match c.raw.get("z_hop") {
        Some(serde_json::Value::Array(a)) => {
            a.iter().filter_map(serde_json::Value::as_f64).fold(0.0, f64::max)
        }
        _ => c.z_hop,
    }
    .max(rc.z_hop);
    let reach = lift_run(rc, most);
    let len = from.dist_mm(to);
    let end = if len > reach && len > 0.0 {
        let t = reach / len;
        Point::from_mm(
            from.x_mm() + (to.x_mm() - from.x_mm()) * t,
            from.y_mm() + (to.y_mm() - from.y_mm()) * t,
        )
    } else {
        to
    };
    let (a, b) = (IntPoint::new(from.x, from.y), IntPoint::new(end.x, end.y));
    let side = |p: IntPoint<i32>, q: IntPoint<i32>, r: IntPoint<i32>| -> i64 {
        (i64::from(q.x - p.x) * i64::from(r.y - p.y) - i64::from(q.y - p.y) * i64::from(r.x - p.x)).signum()
    };
    hangs.iter().any(|shape| {
        let inside = |p| {
            shape.first().is_some_and(|o| crate::perimeters::point_in(o, p))
                && !shape.iter().skip(1).any(|h| crate::perimeters::point_in(h, p))
        };
        inside(a)
            || inside(b)
            || shape.iter().any(|ring| {
                (0..ring.len()).any(|i| {
                    let (Some(&c), Some(&d)) = (ring.get(i), ring.get((i + 1) % ring.len())) else {
                        return false;
                    };
                    let boxed = a.x.min(b.x) <= c.x.max(d.x)
                        && c.x.min(d.x) <= a.x.max(b.x)
                        && a.y.min(b.y) <= c.y.max(d.y)
                        && c.y.min(d.y) <= a.y.max(b.y);
                    boxed && side(a, b, c) * side(a, b, d) <= 0 && side(c, d, a) * side(c, d, b) <= 0
                })
            })
    })
}

/// `z_hop_types`: Normal Lift, Slope Lift, Spiral Lift or Auto Lift; Slope Lift (Orca's default) when unset.
fn z_hop_kind(cfg: &PrintConfig) -> String {
    match cfg.raw.get("z_hop_types") {
        // a per-filament list written as one string ("Spiral Lift,Spiral Lift") reads its first entry
        Some(serde_json::Value::String(s)) => s.split(',').next().unwrap_or("").trim().to_owned(),
        Some(serde_json::Value::Array(a)) => a
            .first()
            .and_then(|v| v.as_str())
            .unwrap_or("Slope Lift")
            .to_owned(),
        _ => "Slope Lift".to_owned(),
    }
}

/// Whether lifts are slope lifts (`z_hop_types` Slope Lift, or Auto Lift on a travel).
fn slope_kind(cfg: &PrintConfig) -> bool {
    let kind = z_hop_kind(cfg);
    (kind.contains("Slope") || kind.contains("Auto")) && cfg.z_hop > 0.0
}

/// Where a slope lift of `rise_mm` reaches its height along a travel from `from` to `to`: the rise is
/// `travel_slope` degrees from horizontal. None when the travel is too short for it (the travel climbs on
/// itself) or the angle is vertical.
fn slope_point(cfg: &PrintConfig, from: Point, to: Point, rise_mm: f64) -> Option<Point> {
    if !slope_kind(cfg) {
        return None;
    }
    let run = lift_run(cfg, rise_mm);
    let dist = from.dist_mm(to);
    if run <= 0.0 || dist <= run + 0.01 {
        return None;
    }
    let t = run / dist;
    Some(Point::from_mm(
        from.x_mm() + (to.x_mm() - from.x_mm()) * t,
        from.y_mm() + (to.y_mm() - from.y_mm()) * t,
    ))
}

/// True when the profile asks for absolute extruder distances (`use_relative_e_distances` off).
pub(crate) fn absolute_e_mode(cfg: &PrintConfig) -> bool {
    cfg.raw.contains_key("use_relative_e_distances")
        && !crate::firmware::truthy(cfg, "use_relative_e_distances")
}

/// The part fan command (`GCodeWriter::set_fan`) for a speed of 0 to 255.
fn fan_cmd(flavor: GcodeFlavor, speed: i64) -> String {
    if speed <= 0 {
        return match flavor {
            GcodeFlavor::MakerWare | GcodeFlavor::Sailfish => "M127\n".to_owned(),
            GcodeFlavor::Griffin | GcodeFlavor::Cheetah => "M107\n".to_owned(),
            _ => "M106 S0\n".to_owned(),
        };
    }
    match flavor {
        GcodeFlavor::MakerWare | GcodeFlavor::Sailfish => "M126\n".to_owned(),
        GcodeFlavor::Mach3 | GcodeFlavor::Machinekit => format!("M106 P{speed}\n"),
        _ => format!("M106 S{speed}\n"),
    }
}

/// The extruder mode line for the start of the file.
fn e_mode_line(cfg: &PrintConfig, flavor: GcodeFlavor) -> Vec<u8> {
    let mut s = String::new();
    if flavor != GcodeFlavor::MakerWare {
        s.push_str("G90\nG21\n");
    }
    // Only these flavors take an extruder mode line, and with absolute distances the extruder is reset.
    if matches!(
        flavor,
        GcodeFlavor::Sprinter
            | GcodeFlavor::RepRapFirmware
            | GcodeFlavor::Marlin
            | GcodeFlavor::Marlin2
            | GcodeFlavor::Bambu
            | GcodeFlavor::Teacup
            | GcodeFlavor::Repetier
            | GcodeFlavor::Smoothie
            | GcodeFlavor::Klipper
    ) {
        if absolute_e_mode(cfg) {
            s.push_str("M82 ; use absolute distances for extrusion\nG92 E0\n");
        } else {
            s.push_str("M83 ; use relative distances for extrusion\n");
        }
    }
    s.into_bytes()
}

/// Closes a bambu tower block: the plain one, or a change's with orca's travel feed, a planner flush and the
/// extruder reset (`WipeTower::tool_change_new`).
/// The nozzle wipe that starts the first row of a wipe after a tool change on a Bambu Lab type tower
/// (`prime_tower_skip_points`), as the writer needs it.
struct NozzleWipe {
    style: Retraction,
    /// The new filament's retraction length (E units) and feed rate.
    retract: i64,
    retract_feed: i64,
    /// The row's feed rate, mm/min.
    row_feed: i64,
    /// With `prime_tower_flat_ironing`: the square spiral's loops and its step (the tower's bead width), mm.
    spiral: Option<(u32, f64)>,
    /// The tower's rotation, degrees: the spiral runs along the tower's own axes.
    angle: f64,
    /// The acceleration lines before the travels and before the row resumes.
    travel_lines: String,
    print_lines: String,
    /// The line that heats the nozzle back up from `filament_cooling_before_tower`.
    reheat: Option<String>,
}

/// Length of the row printed before the nozzle wipe, mm (shorter rows are printed whole).
const NOZZLE_WIPE_LEAD: f64 = 3.0;
/// Feed rates of the nozzle wipe's travels back over the row start and forward again, mm/min.
const NOZZLE_WIPE_BACK_FEED: i64 = 600;
const NOZZLE_WIPE_FORWARD_FEED: i64 = 240;

/// Whether `p` lies within `reach` mm of the closed loop through `pts`.
fn near_loop(p: Point, pts: &[Point], reach: f64) -> bool {
    let (x, y) = (p.x_mm(), p.y_mm());
    pts.iter().zip(pts.iter().cycle().skip(1)).any(|(a, b)| {
        let (ax, ay, bx, by) = (a.x_mm(), a.y_mm(), b.x_mm(), b.y_mm());
        let (dx, dy) = (bx - ax, by - ay);
        let l2 = dx * dx + dy * dy;
        let t = if l2 > 0.0 {
            (((x - ax) * dx + (y - ay) * dy) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (x - ax - t * dx).m_hypot(y - ay - t * dy) <= reach
    })
}

/// The loops of the flat ironing spiral for an area of `area` mm2 at bead width `w` mm: enough that the
/// spiral's side reaches the side of a square of that area.
fn spiral_loops(area: f64, w: f64) -> (u32, f64) {
    if area <= 0.0 || w <= 0.0 {
        return (0, w);
    }
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a small loop count"
    )]
    let n = (area.sqrt() / w / 2.0).ceil().clamp(0.0, 1000.0) as u32;
    (n, w)
}

/// The extruder the printer's commands name for filament `slot` (0-based): its extruder in the filament map, as the
/// printer numbers them (`physical_extruder_map`); 0 without a map.
fn printer_extruder(c: &PrintConfig, out: &SliceOutput, slot: u8) -> usize {
    let logical = out.filament_map.as_ref().map_or(0, |m| m.extruder_of(slot));
    crate::nozzles::int_list(c, "physical_extruder_map")
        .get(logical)
        .and_then(|&e| usize::try_from(e).ok())
        .unwrap_or(logical)
}

/// `M104` that heats the new filament's nozzle (on `extruder`, 0-based) back to its print temperature before the
/// wipe, when the filament cools down before the tower (`filament_cooling_before_tower`, 10 when the profile leaves
/// it out); never on the first layer.
fn tower_reheat(c: &PrintConfig, slot: u8, layer: u32, extruder: usize) -> Option<String> {
    if layer == 0 || crate::tower::per_slot_raw(c, "filament_cooling_before_tower", slot, 10.0) <= 0.0 {
        return None;
    }
    #[allow(clippy::cast_possible_truncation, reason = "temperatures are small")]
    let temp = print_temp(c, slot, layer).round() as i64;
    Some(format!(
        "M104 T{extruder} S{temp} N0 ;Wipe tower reheat before wipe\n"
    ))
}

/// The next of a layer's change moves ([`LayerPaths::tower_changes`]) from filament `from` to `to`, from `next` on;
/// `next` moves past it.
fn take_change<'a>(
    changes: &'a [crate::tower::ChangeMoves],
    next: &mut usize,
    from: u8,
    to: u8,
) -> Option<&'a crate::tower::ChangeMoves> {
    let at = *next
        + changes
            .get(*next..)?
            .iter()
            .position(|m| m.from == from && m.to == to)?;
    *next = at + 1;
    changes.get(at)
}

/// The tower block of each change that has moves of its own ([`LayerPaths::tower_changes`]), as path indices: from
/// the first of the old filament's tower paths right before the change (its ramming) to the last of the new
/// filament's right after it (its wall and wipe), in change order.
fn change_blocks(l: &LayerPaths) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    if l.tower_changes.is_empty() {
        return out;
    }
    let tower = |i: usize, t: u8| {
        l.paths
            .get(i)
            .is_some_and(|p| p.feature == Feature::PrimeTower && p.tool == t)
    };
    let mut next = 0usize;
    for at in 1..l.paths.len() {
        let (Some(a), Some(q)) = (l.paths.get(at - 1), l.paths.get(at)) else {
            continue;
        };
        if a.tool == q.tool
            || take_change(&l.tower_changes, &mut next, a.tool, q.tool).is_none()
            || q.dz < 0.0
        {
            continue;
        }
        let mut first = at;
        while first > 0 && tower(first - 1, a.tool) {
            first -= 1;
        }
        let mut last = at;
        while tower(last + 1, q.tool) {
            last += 1;
        }
        out.push((first, last));
    }
    out
}

/// Whether a single nozzle's change turns pressure advance off for its ramming (`M900 K0`): on Marlin firmware,
/// when the new filament `to` gets its own value back after the change (pressure advance on, or a start G-code
/// that sets it).
fn ramming_pa_off(c: &PrintConfig, flavor: GcodeFlavor, to: u8) -> bool {
    let start_sets = match c.raw.get("filament_start_gcode") {
        Some(serde_json::Value::Array(a)) => a
            .get(usize::from(to.max(1) - 1))
            .or_else(|| a.last())
            .and_then(|v| v.as_str())
            .is_some_and(|t| t.contains("M900")),
        Some(serde_json::Value::String(t)) => t.contains("M900"),
        _ => false,
    };
    matches!(flavor, GcodeFlavor::Marlin | GcodeFlavor::Marlin2) && (c.enable_pressure_advance || start_sets)
}

/// The firmware lines that open a single nozzle's tower block into filament `to`: the feed rate override saved
/// and reset (`M220 B`, `M220 S100`; Klipper only resets it), the extruder's high current for the swap
/// (`high_current_on_filament_swap`) and pressure advance off for the ramming ([`ramming_pa_off`]).
fn block_start(b: &mut Vec<u8>, c: &PrintConfig, flavor: GcodeFlavor, to: u8) {
    match flavor {
        GcodeFlavor::Marlin | GcodeFlavor::Marlin2 => b.extend_from_slice(b"M220 B\nM220 S100\n"),
        GcodeFlavor::Klipper => b.extend_from_slice(b"M220 S100\n"),
        _ => {}
    }
    if crate::tower::flag(c, "high_current_on_filament_swap") {
        b.extend_from_slice(b"M907 E750\n");
    }
    if ramming_pa_off(c, flavor, to) {
        b.extend_from_slice(b"M900 K0\n");
    }
}

/// The firmware lines that close a single nozzle's tower block: the saved feed rate override back (`M220 R`, on
/// Marlin) and the extruder's usual current.
fn block_end(b: &mut Vec<u8>, c: &PrintConfig, flavor: GcodeFlavor) {
    if matches!(flavor, GcodeFlavor::Marlin | GcodeFlavor::Marlin2) {
        b.extend_from_slice(b"M220 R\n");
    }
    if crate::tower::flag(c, "high_current_on_filament_swap") {
        b.extend_from_slice(b"M907 E550\n");
    }
}

/// The marks around a single nozzle's filament swap, from the unload to the end of the load: inside them the filament
/// moves in and out of the nozzle's cooling tube, so the validator takes its moves as they are
/// ([`crate::validate::validate_gcode`]).
pub(crate) const SWAP_START: &[u8] = b"; FILAMENT_SWAP_START\n";
pub(crate) const SWAP_END: &[u8] = b"; FILAMENT_SWAP_END\n";

/// Writes a single nozzle's change moves ([`crate::tower::ChangeStep`]): filament moves as `G1` with their own feed,
/// travels as `G1` and waits as `G4 S`. `cursor` follows the nozzle.
fn put_change_steps(
    b: &mut Vec<u8>,
    off: Point,
    steps: &[crate::tower::ChangeStep],
    cursor: &mut Option<Point>,
    travel_feed: i64,
) {
    #[allow(clippy::cast_possible_truncation, reason = "feedrates are small")]
    let rate = |f: f64| f.round() as i64;
    for step in steps {
        match *step {
            crate::tower::ChangeStep::Feed { to, e, feed } => {
                b.extend_from_slice(b"G1");
                if let Some(q) = to {
                    put_xy(b, off, q);
                    *cursor = Some(q);
                }
                b.extend_from_slice(b" E");
                put_fixed(b, e_units(e), 5);
                b.extend_from_slice(b" F");
                put_int(b, rate(feed));
                b.push(b'\n');
            }
            crate::tower::ChangeStep::Travel { to, feed } => {
                let f = feed.map_or(travel_feed, rate);
                if let Some(from) = *cursor {
                    put_travel(b, off, from, to, Some(f));
                } else {
                    b.extend_from_slice(b"G1");
                    put_xy(b, off, to);
                    b.extend_from_slice(b" F");
                    put_int(b, f);
                    b.push(b'\n');
                }
                *cursor = Some(to);
            }
            crate::tower::ChangeStep::Dwell(s) => {
                let _ = writeln!(b, "G4 S{s:.3}");
            }
        }
    }
}

/// A `G1` travel from `from` to `to` with only the axes that change, and the feed rate when given.
fn put_travel(b: &mut Vec<u8>, off: Point, from: Point, to: Point, f: Option<i64>) {
    let (a, q) = (
        crate::griffin::shifted(from, off),
        crate::griffin::shifted(to, off),
    );
    let (ax, ay) = (round_div(i64::from(a.x), 10), round_div(i64::from(a.y), 10));
    let (qx, qy) = (round_div(i64::from(q.x), 10), round_div(i64::from(q.y), 10));
    b.extend_from_slice(b"G1");
    if qx != ax || qy == ay {
        b.extend_from_slice(b" X");
        put_fixed(b, qx, 3);
    }
    if qy != ay {
        b.extend_from_slice(b" Y");
        put_fixed(b, qy, 3);
    }
    if let Some(f) = f {
        b.extend_from_slice(b" F");
        put_int(b, f);
    }
    b.push(b'\n');
}

/// Writes the first row of a wipe with its nozzle wipe: 3 mm of the row (the whole row when shorter), a
/// retraction, a travel back 1.5 times that length over the row start at 10 mm/s and forward to where the
/// extrusion stopped at 4 mm/s (with flat ironing: half that length forward to the row start, a square spiral
/// round it, and back at the row's feed), the unretraction, then the rest of the row. Returns the extrusion
/// written and where the nozzle ends.
fn write_nozzle_wipe(
    b: &mut Vec<u8>,
    off: Point,
    w: &NozzleWipe,
    pts: &[Point],
    line_e: &dyn Fn(f64) -> i64,
) -> (i64, Point) {
    let (Some(&s), Some(&e)) = (pts.first(), pts.get(1)) else {
        return (0, Point::new(0, 0));
    };
    let row = s.dist_mm(e);
    let lead = row.min(NOZZLE_WIPE_LEAD);
    let (dx, dy) = ((e.x_mm() - s.x_mm()) / row, (e.y_mm() - s.y_mm()) / row);
    let along = |t: f64| Point::from_mm(s.x_mm() + t * dx, s.y_mm() + t * dy);
    let mid = if lead >= row { e } else { along(lead) };
    let mut e_sum = 0i64;
    let first = line_e(lead);
    b.extend_from_slice(b"G1");
    put_xy(b, off, mid);
    b.extend_from_slice(b" E");
    put_fixed(b, first.max(0), 5);
    b.push(b'\n');
    e_sum += first.max(0);
    let retracts = w.style.active(w.retract);
    if retracts {
        retract_move(b, w.style, -w.retract, w.retract_feed);
    }
    b.extend_from_slice(w.travel_lines.as_bytes());
    let back = along(-0.5 * lead);
    put_travel(b, off, mid, back, Some(NOZZLE_WIPE_BACK_FEED));
    match w.spiral {
        None => put_travel(b, off, back, mid, Some(NOZZLE_WIPE_FORWARD_FEED)),
        Some((loops, step)) => {
            put_travel(b, off, back, s, Some(NOZZLE_WIPE_FORWARD_FEED));
            // The tower's own axes on the plate.
            let (sin, cos) = w.angle.to_radians().m_sin_cos();
            let at =
                |u: f64, v: f64| Point::from_mm(s.x_mm() + u * cos - v * sin, s.y_mm() + u * sin + v * cos);
            // Loop k goes out to k beads on each side: +X, +Y, -X, -Y in the tower's frame.
            let mut v = 0.0;
            let mut cur = s;
            let mut feed = Some(NOZZLE_WIPE_BACK_FEED);
            for k in 1..=loops {
                let r = f64::from(k) * step;
                for (cu, cv) in [(r, v), (r, r), (-r, r), (-r, -r)] {
                    let q = at(cu, cv);
                    put_travel(b, off, cur, q, feed.take());
                    cur = q;
                }
                v = -r;
            }
            put_travel(b, off, cur, mid, Some(w.row_feed));
        }
    }
    if retracts {
        retract_move(b, w.style, w.retract, w.retract_feed);
    }
    if let Some(line) = &w.reheat {
        b.extend_from_slice(line.as_bytes());
    }
    b.extend_from_slice(w.print_lines.as_bytes());
    // The rest of the row and the step to the next one, the feed rate written again on the first line.
    let mut feed = Some(w.row_feed);
    let mut prev = mid;
    let rest = std::iter::once(e)
        .filter(|_| lead < row)
        .chain(pts.iter().skip(2).copied());
    for q in rest {
        let len = prev.dist_mm(q);
        let de = line_e(len);
        if de <= 0 {
            continue;
        }
        b.extend_from_slice(b"G1");
        put_xy(b, off, q);
        b.extend_from_slice(b" E");
        put_fixed(b, de, 5);
        if let Some(f) = feed.take() {
            b.extend_from_slice(b" F");
            put_int(b, f);
        }
        b.push(b'\n');
        e_sum += de;
        prev = q;
    }
    (e_sum, prev)
}

/// True when `text` holds a move that sets Z (`G0` to `G3` with a Z word).
fn writes_z(text: &[u8]) -> bool {
    text.split(|&c| c == b'\n').any(|line| {
        let code = line
            .split(|&c| c == b';')
            .next()
            .unwrap_or(&[])
            .trim_ascii_start();
        matches!(code.get(..2), Some(b"G0" | b"G1" | b"G2" | b"G3"))
            && code
                .split(|&c| c == b' ')
                .skip(1)
                .any(|w| w.first() == Some(&b'Z'))
    })
}

fn close_tower_block(b: &mut Vec<u8>, changed: bool, c: &PrintConfig) {
    b.extend_from_slice(b"; WIPE_TOWER_END\n");
    if changed {
        let _ = write!(
            b,
            "G1 F{}\nG4 S0\nG92 E0\n; CP TOOLCHANGE END\n;------------------\n\n\n",
            feed(c.travel_speed)
        );
    }
}

/// Custom g-code as orca's cooling buffer leaves it in a layer (`CoolingBuffer::apply_layer_cooldown`): a `G0`
/// to `G3` line whose `F` equals the feed rate in force loses it, or goes when it moves nothing.
fn strip_feeds(text: &str, mut current: i64) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let is_move = ["G0 ", "G1 ", "G2 ", "G3 "].iter().any(|m| line.starts_with(m));
        let code_end = line.find(';').unwrap_or(line.len());
        let code = line.get(..code_end).unwrap_or("");
        // the `F` word: where it starts and where its number ends
        let word = code.match_indices(" F").map(|(i, _)| i + 1).find(|&i| {
            code.get(i + 1..)
                .is_some_and(|r| r.starts_with(|ch: char| ch.is_ascii_digit() || ch == '.' || ch == '-'))
        });
        let (Some(at), true) = (word, is_move) else {
            out.push_str(line);
            continue;
        };
        let param_end = code
            .get(at..)
            .and_then(|r| r.find([' ', '\t', '\n', '\r']))
            .map_or(code.len(), |k| at + k);
        // orca reads the feed rate with atoi
        let value: i64 = code
            .get(at + 1..param_end)
            .map(|t| {
                t.chars()
                    .take_while(|ch| ch.is_ascii_digit() || *ch == '-')
                    .collect::<String>()
            })
            .and_then(|t| t.parse().ok())
            .unwrap_or(0);
        if value != current {
            current = value;
            out.push_str(line);
            continue;
        }
        // a line that moves nothing goes whole
        let moves = code
            .split_whitespace()
            .skip(1)
            .any(|w| w.starts_with(['X', 'Y', 'Z', 'E']));
        if !moves {
            continue;
        }
        out.push_str(code.get(..at).unwrap_or("").trim_end());
        out.push_str(line.get(param_end..).unwrap_or(""));
    }
    out
}

/// The feed rate the last move line of `bytes` that has an `F` sets (mm/min), `-1` when it is not a whole
/// number (so the next path writes its own), `None` when no move line sets one.
fn last_feed(bytes: &[u8]) -> Option<i64> {
    for line in bytes.split(|&c| c == b'\n').rev() {
        let is_move = [b"G0 ".as_slice(), b"G1 ", b"G2 ", b"G3 "]
            .iter()
            .any(|m| line.starts_with(m));
        if !is_move {
            continue;
        }
        let code = line.split(|&c| c == b';').next().unwrap_or(&[]);
        let Some(word) = code.split(|&c| c == b' ').find_map(|w| w.strip_prefix(b"F")) else {
            continue;
        };
        let text = std::str::from_utf8(word).unwrap_or("");
        return Some(match text.parse::<i64>() {
            Ok(v) => v,
            Err(_) => text
                .parse::<f64>()
                .ok()
                .filter(|v| v.fract() == 0.0 && v.abs() < 1e12)
                .map_or(-1, |v| {
                    #[allow(clippy::cast_possible_truncation, reason = "a whole feed rate")]
                    {
                        v as i64
                    }
                }),
        });
    }
    None
}

/// `E` as integer units of 1e-5 mm from text like `-0.8` or `.0202`.
fn parse_e(s: &str) -> Option<i64> {
    let (neg, s) = s.strip_prefix('-').map_or((false, s), |r| (true, r));
    let (int, frac) = s.split_once('.').unwrap_or((s, ""));
    if int.len() > 10 || !frac.bytes().all(|d| d.is_ascii_digit()) {
        return None;
    }
    // Custom G-code can carry more decimals than the writer's five (a template's arithmetic): round to five.
    let (frac, up) = match frac.get(..5) {
        Some(head) if frac.len() > 5 => (head, frac.as_bytes().get(5).is_some_and(|d| *d >= b'5')),
        _ => (frac, false),
    };
    let mut v: i64 = if int.is_empty() { 0 } else { int.parse().ok()? };
    v *= 100_000;
    if !frac.is_empty() {
        let scale = 10i64.pow(5 - u32::try_from(frac.len()).ok()?);
        v += frac.parse::<i64>().ok()? * scale;
    }
    v += i64::from(up);
    Some(if neg { -v } else { v })
}

/// The line that zeroes the extruder at the start of an absolute layer chunk. Mach3, `MakerWare` and `Sailfish`
/// never reset it in Orca (`GCodeWriter::reset_e`), so theirs is [`E_CARRY`], which finalize removes, carrying
/// the extruder position on from the layer before.
fn e_reset_line(flavor: GcodeFlavor) -> &'static [u8] {
    if takes_e_reset(flavor) {
        b"G92 E0\n"
    } else {
        b"G92 E0 ;@E\n"
    }
}

/// See [`e_reset_line`]; the line still resets the extruder if finalize never sees it.
pub(crate) const E_CARRY: &[u8] = b"G92 E0 ;@E";

/// `text` in pieces of at least `size` bytes that each end with a line, for passes that read a whole file on several
/// threads. The lines of a piece are in [`chunk_lines`].
pub(crate) fn line_chunks(text: &[u8], size: usize) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(end) = rest
        .get(size..)
        .and_then(|r| r.iter().position(|&b| b == b'\n'))
        .map(|i| size + i + 1)
        .filter(|&end| end < rest.len())
    {
        let (head, tail) = rest.split_at(end);
        out.push(head);
        rest = tail;
    }
    out.push(rest);
    out
}

/// The lines of piece `k` of [`line_chunks`]. Together the pieces have the lines `split` gives for the whole text: only
/// the last one has a line after its final newline.
pub(crate) fn chunk_lines<'a>(chunks: &[&'a [u8]], k: usize) -> impl Iterator<Item = &'a [u8]> + use<'a> {
    let chunk = chunks.get(k).copied().unwrap_or_default();
    let last = k + 1 >= chunks.len();
    let own = chunk.strip_suffix(b"\n").filter(|_| !last).unwrap_or(chunk);
    own.split(|&b| b == b'\n')
}

/// The newlines in `text`.
pub(crate) fn newlines(text: &[u8]) -> usize {
    #[allow(
        clippy::naive_bytecount,
        reason = "the compiler vectorizes this count; no crate for it"
    )]
    text.iter().filter(|&&b| b == b'\n').count()
}

/// Removes the [`E_CARRY`] resets of a whole file and adds to every later extruder position the position
/// the extruder had reached before each of them, so the distances run on through the file as Orca writes them
/// for flavors that never reset the extruder. Positions before the first reset (the start G-code) stay.
pub(crate) fn carry_e(gcode: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(gcode.len());
    let (mut offset, mut last, mut on) = (0i64, 0i64, false);
    for line in gcode.split_inclusive(|&c| c == b'\n') {
        let bare = line.strip_suffix(b"\n").unwrap_or(line);
        if bare == E_CARRY {
            offset = last;
            on = true;
            continue;
        }
        let text = std::str::from_utf8(line).unwrap_or("");
        let is_move = ["G0 ", "G1 ", "G2 ", "G3 "].iter().any(|p| text.starts_with(p));
        if on
            && is_move
            && let Some(i) = text.find(" E")
        {
            let rest = text.get(i + 2..).unwrap_or("");
            let end = rest.find([' ', ';', '\n']).unwrap_or(rest.len());
            if let Some(v) = rest.get(..end).and_then(parse_e) {
                last = v + offset;
                out.extend_from_slice(text.get(..i + 2).unwrap_or("").as_bytes());
                put_fixed(&mut out, last, 5);
                out.extend_from_slice(rest.get(end..).unwrap_or("").as_bytes());
                continue;
            }
        }
        out.extend_from_slice(line);
    }
    out
}

/// Rewrites the relative extrusion of one layer chunk as absolute distances counted from the reset
/// line `reset` at the start of the chunk, so chunks still concatenate.
///
/// Custom G-code in the chunk is often written for relative extrusion (the Bambu Lab blocks switch to `M83`
/// and zero the extruder, indented inside their conditions), so indented lines count, an `M83` becomes `M82`
/// since every later distance is rewritten as a position, and moves between `G91` and `G90`, where the
/// firmware moves E relatively whatever the mode, stay as written.
fn absolute_e(chunk: &[u8], reset: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(chunk.len() + 16);
    out.extend_from_slice(reset);
    let mut pos = 0i64;
    let mut all_relative = false;
    for line in chunk.split_inclusive(|&c| c == b'\n') {
        let text = std::str::from_utf8(line).unwrap_or("");
        let body = text.trim_start_matches([' ', '\t']);
        let indent = text.get(..text.len() - body.len()).unwrap_or("");
        let code = body.split(';').next().unwrap_or("");
        let cmd = code.split_whitespace().next().unwrap_or("");
        // The E word of the line's code, as (start, end) in `body`.
        let e_word = || {
            let i = code.find(" E")? + 2;
            let end = code
                .get(i..)?
                .find([' ', '\t', '\r', '\n'])
                .map_or(code.len(), |n| i + n);
            Some((i, end))
        };
        match cmd {
            "G91" => all_relative = true,
            "G90" => all_relative = false,
            "M83" => {
                out.extend_from_slice(indent.as_bytes());
                out.extend_from_slice(b"M82");
                out.extend_from_slice(body.get(3..).unwrap_or("").as_bytes());
                continue;
            }
            "G92" => {
                if let Some(v) = e_word().and_then(|(i, end)| body.get(i..end)).and_then(parse_e) {
                    pos = v;
                }
            }
            "G0" | "G1" | "G2" | "G3" => {
                if let Some((i, end)) = e_word()
                    && let Some(v) = body.get(i..end).and_then(parse_e)
                {
                    pos += v;
                    if !all_relative {
                        out.extend_from_slice(indent.as_bytes());
                        out.extend_from_slice(body.get(..i).unwrap_or("").as_bytes());
                        put_fixed(&mut out, pos, 5);
                        out.extend_from_slice(body.get(end..).unwrap_or("").as_bytes());
                        continue;
                    }
                }
            }
            _ => {}
        }
        out.extend_from_slice(line);
    }
    out
}

/// Adds the comments verbose G-code has, worded as `OrcaSlicer` words them: `; retract`,
/// `; unretract`, `; perimeter` and `; infill` on extrusions, `; move to first perimeter point`
/// (or infill) on the lift and travel before a feature, `; reset Z after contouring` on the drop.
fn add_comments(chunk: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(chunk);
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut notes: Vec<Option<&'static str>> = vec![None; lines.len()];
    let mut travel: Vec<usize> = Vec::new();
    let mut walls = false;
    let mut lifted = false;
    // Inside a spiral lift's segments, which Orca leaves without a comment of their own.
    let mut spiral = false;
    let class = |walls: bool| {
        if walls {
            "move to first perimeter point"
        } else {
            "move to first infill point"
        }
    };
    for (i, line) in lines.iter().enumerate() {
        let body = line.trim_end_matches('\n');
        if body.contains(';') && !body.starts_with(';') {
            continue;
        }
        if body == ";spiral lift Z" {
            spiral = true;
            continue;
        }
        if spiral {
            if body.starts_with("G1 F")
                || (body.starts_with("G1 X") && body.contains(" Z") && !body.contains(" E"))
            {
                continue;
            }
            spiral = false;
        }
        if let Some(t) = body.strip_prefix(";TYPE:") {
            walls = matches!(t, "Outer wall" | "Inner wall" | "Overhang wall");
            for &k in &travel {
                if let Some(n) = notes.get_mut(k) {
                    *n = Some(class(walls));
                }
            }
            travel.clear();
        } else if body.starts_with("G1 E-") {
            if let Some(n) = notes.get_mut(i) {
                *n = Some("retract");
            }
        } else if body.starts_with("G1 E") {
            if let Some(n) = notes.get_mut(i) {
                *n = Some("unretract");
            }
        } else if body.starts_with("G1 X") && !body.contains(" E") && !body.contains(" F") {
            if let Some(n) = notes.get_mut(i) {
                *n = Some("move inwards before travel");
            }
        } else if body.starts_with("G0 ")
            || (body.starts_with("G1 Z") && !lifted && travel.is_empty() && body.contains(" F600"))
        {
            travel.push(i);
            lifted |= body.starts_with("G1 Z");
        } else if body.starts_with("G1 Z") && lifted {
            if let Some(n) = notes.get_mut(i) {
                *n = Some("reset Z after contouring");
            }
            lifted = false;
        } else if body.starts_with("G1 X") && body.contains(" E")
            || body.starts_with("G2 ")
            || body.starts_with("G3 ")
        {
            if let Some(n) = notes.get_mut(i) {
                *n = Some(if walls { "perimeter" } else { "infill" });
            }
            for &k in &travel {
                if let Some(n) = notes.get_mut(k) {
                    *n = Some(class(walls));
                }
            }
            travel.clear();
            lifted = false;
        }
    }
    let mut out = Vec::with_capacity(chunk.len() + chunk.len() / 8);
    for (line, note) in lines.iter().zip(&notes) {
        match note {
            Some(n) if line.ends_with('\n') => {
                out.extend_from_slice(line.trim_end_matches('\n').as_bytes());
                out.extend_from_slice(b" ; ");
                out.extend_from_slice(n.as_bytes());
                out.push(b'\n');
            }
            _ => out.extend_from_slice(line.as_bytes()),
        }
    }
    out
}

/// True when path `i` of the layer is a slowed span of a floating vertical shell that the next path goes on with: a
/// slowed piece of the same filament starting where it ends.
fn slow_joins(l: &LayerPaths, i: usize) -> bool {
    let (Some(a), Some(b)) = (l.paths.get(i), l.paths.get(i + 1)) else {
        return false;
    };
    a.slow_span
        && b.slow_span
        && a.tool == b.tool
        && a.end > a.start
        && l.points.get(a.end as usize - 1) == l.points.get(b.start as usize)
}
#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    /// The layers of a 40 x 40 x 2 mm block at X100 Y100 sliced with `config`, and the config they used.
    fn block_layers(config: &serde_json::Value) -> (SliceOutput, PrintConfig) {
        let mut positions = Vec::new();
        for z in [0.0, 2.0] {
            for (x, y) in [(100.0, 100.0), (140.0, 100.0), (140.0, 140.0), (100.0, 140.0)] {
                positions.push([x, y, z]);
            }
        }
        let mut triangles = vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7]];
        for k in 0..4u32 {
            let n = (k + 1) % 4;
            triangles.push([k, n, 4 + n]);
            triangles.push([k, 4 + n, 4 + k]);
        }
        let mesh = std::sync::Arc::new(crate::mesh::Mesh {
            name: "block".into(),
            parts: vec![crate::mesh::MeshPart {
                name: "block".into(),
                slot: 1,
                color: None,
                positions,
                triangles,
                paint: Vec::new(),
                support_paint: Vec::new(),
                seam_paint: Vec::new(),
                fuzzy_paint: Vec::new(),
                paint_texts: Vec::new(),
            }],
            ..crate::mesh::Mesh::default()
        });
        let req: crate::api::SliceRequest = serde_json::from_value(serde_json::json!({
            "plate": {"objects": [{"mesh": "b", "transform": [1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1]}]},
            "config": config,
        }))
        .unwrap();
        let plate = crate::api::build_plate(&req, &move |_: &str| Ok(mesh.clone())).unwrap();
        let config = crate::api::request_config(&req).unwrap();
        let out = crate::slice(&plate, &config, &crate::SliceOptions::default()).unwrap();
        (out, config)
    }

    #[test]
    fn a_layer_knows_where_the_writer_starts_it() {
        let starts = |config: serde_json::Value| {
            let (out, config) = block_layers(&config);
            let shared = Shared::new(&out, &config);
            out.layers
                .iter()
                .map(|l| {
                    let chunk = emit_layer(l, &out, &config, config.gcode_flavor, false, &[], &shared);
                    let first = l.paths.first().and_then(|p| l.path_points(p).first().copied());
                    (l.index, l.z, l.spiral && !l.spiral_start, first, chunk)
                })
                .collect::<Vec<_>>()
        };
        let at = |start: Option<[f64; 3]>, p: Option<Point>, z: f64| {
            let (Some(s), Some(p)) = (start, p) else {
                return false;
            };
            (s[0] - p.x_mm()).abs() < 1e-3 && (s[1] - p.y_mm()).abs() < 1e-3 && (s[2] - z).abs() < 1e-3
        };
        // One wall and no seam gap: each loop starts on the end of the one below, so the layer writes no move
        // to its start, and its start is that point at the height of the layer below.
        let walls = starts(serde_json::json!({
            "wall_loops": 1, "top_shell_layers": 0, "bottom_shell_layers": 0, "sparse_infill_density": 0,
            "brim_width": 0, "skirt_loops": 0, "seam_gap": 0, "seam_position": "back",
        }));
        assert_eq!(walls.len(), 10);
        let mut unmoved = 0;
        for w in walls.windows(2) {
            let ((_, below, ..), (i, _, _, first, chunk)) = (&w[0], &w[1]);
            assert!(chunk.start.is_some(), "layer {i}");
            if !crate::cooling::moves_before_first_extrusion(&chunk.bytes) {
                unmoved += 1;
                assert!(
                    at(chunk.start, *first, f64::from(*below)),
                    "layer {i}: {:?} {first:?}",
                    chunk.start
                );
            }
        }
        assert!(unmoved >= 6, "{unmoved} layers start without a move");
        // A spiral layer goes on from where the layer below ended: the start of its loop.
        let vase = starts(serde_json::json!({
            "spiral_mode": true, "bottom_shell_layers": 2, "brim_width": 0, "skirt_loops": 0,
        }));
        let mut spirals = 0;
        for w in vase.windows(2) {
            let ((_, below, ..), (i, _, spiral, first, chunk)) = (&w[0], &w[1]);
            if *spiral {
                spirals += 1;
                assert!(
                    at(chunk.start, *first, f64::from(*below)),
                    "layer {i}: {:?} {first:?}",
                    chunk.start
                );
            }
        }
        assert!(spirals >= 6, "{spirals} spiral layers");
    }

    #[test]
    fn a_spiral_lift_that_would_leave_the_bed_lifts_straight_up() {
        // A part 4 mm from the front edge: the turn of a 2 mm spiral lift (about 6 mm across its radius) reached
        // Y -5, which Klipper refuses as a move out of range. Orca leaves this as a to-do in GCodeWriter.
        let rc = PrintConfig {
            printable_area: vec![[0.0, 0.0], [250.0, 0.0], [250.0, 210.0], [0.0, 210.0]],
            ..PrintConfig::default()
        };
        let lowest_y = |g: &str| {
            g.split_whitespace()
                .filter_map(|w| w.strip_prefix('Y'))
                .filter_map(|v| v.parse::<f64>().ok())
                .fold(f64::MAX, f64::min)
        };
        let lift = |from: Point, to: Point, kind: Lift| {
            let mut b = Vec::new();
            write_lift(
                &mut b,
                Point::new(0, 0),
                &rc,
                kind,
                [from, to],
                [200, 2200],
                [18_000, 600],
                None,
            );
            String::from_utf8(b).unwrap()
        };
        let edge = lift(Point::from_mm(80.6, 4.2), Point::from_mm(30.0, 4.2), Lift::Spiral);
        assert!(lowest_y(&edge) >= 0.0, "{edge}");
        assert!(edge.contains("Z2.2"), "{edge}");
        // The turn on the travel's left would leave the bed; the one on its right fits.
        assert!(edge.lines().count() > 3, "turns to the other side: {edge}");
        let middle = lift(
            Point::from_mm(125.0, 105.0),
            Point::from_mm(175.0, 105.0),
            Lift::Spiral,
        );
        assert!(
            middle.lines().count() > 3,
            "the turn stays where it fits: {middle}"
        );
        // Beside the right edge the turn made at once goes to -X instead; on a bed too narrow for either side
        // the nozzle lifts straight up.
        let eager = |rc: &PrintConfig, at: Point| {
            let mut b = Vec::new();
            write_eager_lift(
                &mut b,
                Point::new(0, 0),
                rc,
                Lift::Spiral,
                Some(at),
                [200, 2200],
                600,
                None,
            );
            String::from_utf8(b).unwrap()
        };
        let right = eager(&rc, Point::from_mm(248.0, 105.0));
        assert!(right.lines().count() > 3, "{right}");
        assert!(
            right
                .split_whitespace()
                .filter_map(|w| w.strip_prefix('X'))
                .filter_map(|v| v.parse::<f64>().ok())
                .all(|x| x <= 250.0),
            "{right}"
        );
        let narrow = PrintConfig {
            printable_area: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 210.0], [0.0, 210.0]],
            ..PrintConfig::default()
        };
        assert_eq!(eager(&narrow, Point::from_mm(5.0, 105.0)), "G1 Z2.2 F600\n");
    }

    /// A config on a 250 by 210 bed with `raw` settings.
    fn lift_config(raw: serde_json::Value) -> PrintConfig {
        let mut rc = PrintConfig {
            printable_area: vec![[0.0, 0.0], [250.0, 0.0], [250.0, 210.0], [0.0, 210.0]],
            z_hop: 0.4,
            ..PrintConfig::default()
        };
        if let serde_json::Value::Object(m) = raw {
            rc.raw.extend(m);
        }
        rc
    }

    /// The `I`, `J` and `Z` of a helical spiral lift's `G3` line.
    fn arc_of(g: &str) -> Option<(f64, f64, f64)> {
        let line = g.lines().find(|l| l.starts_with("G3 "))?;
        let word = |k: char| {
            line.split_whitespace()
                .find_map(|w| w.strip_prefix(k))
                .and_then(|v| v.parse::<f64>().ok())
        };
        Some((word('I')?, word('J')?, word('Z')?))
    }

    #[test]
    fn a_spiral_lift_climbs_at_the_set_angle_over_the_rise_it_really_makes() {
        // One turn whose circumference is the run of the rise at `travel_slope`: rise over circumference is the
        // tangent of the angle. At a layer change the rise is the lift plus the step up from the layer below.
        let rc = lift_config(serde_json::json!({"travel_slope": 10, "enable_arc_fitting": true}));
        let from = Point::from_mm(100.0, 100.0);
        let to = Point::from_mm(150.0, 100.0);
        for (z_from, z_to) in [(200, 600), (200, 800), (0, 1000)] {
            let mut b = Vec::new();
            write_lift(
                &mut b,
                Point::new(0, 0),
                &rc,
                Lift::Spiral,
                [from, to],
                [z_from, z_to],
                [18_000, 600],
                None,
            );
            let g = String::from_utf8(b).unwrap();
            let (i, j, z) = arc_of(&g).unwrap();
            #[allow(clippy::cast_precision_loss, reason = "z in thousandths")]
            let rise = (z_to - z_from) as f64 / 1000.0;
            assert!(near(z, f64::from(i32::try_from(z_to).unwrap()) / 1000.0), "{g}");
            let angle = (rise / (std::f64::consts::TAU * i.m_hypot(j)))
                .m_atan()
                .to_degrees();
            assert!((angle - 10.0).abs() < 0.05, "{angle} degrees: {g}");
        }
    }

    #[test]
    fn the_lift_angle_reads_its_limits() {
        // Unset, zero, negative or not a number: 3 degrees. 90 and over: straight up.
        for v in [
            serde_json::Value::Null,
            serde_json::json!(0),
            serde_json::json!(-5),
            serde_json::json!("x"),
        ] {
            let rc = lift_config(serde_json::json!({ "travel_slope": v }));
            assert!(near(travel_slope_deg(&rc), 3.0), "{v}");
        }
        let rc = lift_config(serde_json::json!({"travel_slope": 30}));
        assert!(near(travel_slope_deg(&rc), 30.0));
        let steep = lift_config(serde_json::json!({"travel_slope": 120, "z_hop_types": "Slope Lift"}));
        assert!(near(travel_slope_deg(&steep), 90.0));
        assert!(near(spiral_radius(&steep, 0.4), 0.0));
        for kind in [Lift::Slope, Lift::Spiral] {
            let mut b = Vec::new();
            let lifted = write_lift(
                &mut b,
                Point::new(0, 0),
                &steep,
                kind,
                [Point::from_mm(100.0, 100.0), Point::from_mm(150.0, 100.0)],
                [200, 600],
                [18_000, 600],
                None,
            );
            assert_eq!(lifted, None);
            assert_eq!(String::from_utf8(b).unwrap(), "G1 Z0.6 F600\n", "{kind:?}");
        }
        // A slope ramp runs the rise over the tangent of the angle along the travel.
        let rc = lift_config(serde_json::json!({"travel_slope": 30, "z_hop_types": "Slope Lift"}));
        let mid = slope_point(&rc, Point::from_mm(0.0, 0.0), Point::from_mm(10.0, 0.0), 0.6).unwrap();
        assert!((mid.x_mm() - 0.6 / 30f64.to_radians().m_tan()).abs() < 1e-3);
    }

    #[test]
    fn a_lift_with_nothing_to_climb_moves_straight_to_its_height() {
        let rc = lift_config(serde_json::json!({"enable_arc_fitting": true}));
        for kind in [Lift::Slope, Lift::Spiral, Lift::Normal] {
            let mut b = Vec::new();
            write_lift(
                &mut b,
                Point::new(0, 0),
                &rc,
                kind,
                [Point::from_mm(100.0, 100.0), Point::from_mm(150.0, 100.0)],
                [900, 600],
                [18_000, 600],
                None,
            );
            assert_eq!(String::from_utf8(b).unwrap(), "G1 Z0.6 F600\n", "{kind:?}");
        }
    }

    #[test]
    fn a_zero_upper_lift_limit_means_no_limit() {
        let rc = lift_config(serde_json::json!({}));
        for z in [0.2, 5.0, 250.0] {
            assert!(lift_and_restart(&rc, z).1, "lifts at {z}");
        }
        let capped = PrintConfig {
            retract_lift_below: 5.0,
            retract_lift_above: 1.0,
            ..rc
        };
        assert!(!lift_and_restart(&capped, 0.6).1);
        assert!(lift_and_restart(&capped, 3.0).1);
        assert!(!lift_and_restart(&capped, 5.2).1);
    }

    #[test]
    fn a_spiral_lift_keeps_its_turn_out_of_the_keep_out_zones() {
        // A zone on the travel's left: the turn goes to its right. Zones on both sides: straight up.
        let rc = lift_config(serde_json::json!({
            "enable_arc_fitting": true,
            "head_wrap_detect_zone": ["90x101", "110x101", "110x110", "90x110"],
        }));
        let zones = crate::zoneroute::Router::of(&rc).unwrap();
        let lift = |rc: &PrintConfig, zones| {
            let mut b = Vec::new();
            write_lift(
                &mut b,
                Point::new(0, 0),
                rc,
                Lift::Spiral,
                [Point::from_mm(100.0, 100.0), Point::from_mm(150.0, 100.0)],
                [200, 600],
                [18_000, 600],
                zones,
            );
            String::from_utf8(b).unwrap()
        };
        let (_, j_free, _) = arc_of(&lift(&rc, None)).unwrap();
        assert!(j_free > 0.0, "the turn goes to the travel's left");
        let (_, j, _) = arc_of(&lift(&rc, Some(&zones))).unwrap();
        assert!(j < 0.0, "round the zone, to the right");
        // At the front edge with a zone just behind: the left turn meets the zone, the right one leaves the bed.
        let both = lift_config(serde_json::json!({
            "enable_arc_fitting": true,
            "head_wrap_detect_zone": ["90x2.5", "110x2.5", "110x10", "90x10"],
        }));
        let zones = crate::zoneroute::Router::of(&both).unwrap();
        let mut b = Vec::new();
        write_lift(
            &mut b,
            Point::new(0, 0),
            &both,
            Lift::Spiral,
            [Point::from_mm(100.0, 1.0), Point::from_mm(150.0, 1.0)],
            [200, 600],
            [18_000, 600],
            Some(&zones),
        );
        assert_eq!(String::from_utf8(b).unwrap(), "G1 Z0.6 F600\n");
        let mut b = Vec::new();
        write_lift(
            &mut b,
            Point::new(0, 0),
            &both,
            Lift::Spiral,
            [Point::from_mm(100.0, 1.0), Point::from_mm(150.0, 1.0)],
            [200, 600],
            [18_000, 600],
            None,
        );
        assert!(
            arc_of(&String::from_utf8(b).unwrap()).is_some(),
            "the zone is what stops it"
        );
    }

    #[test]
    fn absolute_distances_take_extrusions_with_more_than_five_decimals() {
        // Bambu Lab's filament change works out flush lengths such as `E{(flush_length_1 - 23.7) * 0.02}`, which
        // render with six decimals. Left as written, the printer read 0.357503 as a position and pulled back 23 mm.
        let out = absolute_e(b"G1 E23.7\nG1 E0.357503 F50\nG1 E-0.0000049\n", b"G92 E0\n");
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "G92 E0\nG1 E23.7\nG1 E24.0575 F50\nG1 E24.0575\n"
        );
        assert_eq!(parse_e("0.357503"), Some(35_750));
        assert_eq!(parse_e("0.0000051"), Some(1));
        assert_eq!(parse_e("-1.999996"), Some(-200_000));
        assert_eq!(parse_e("2.5"), Some(250_000));
    }

    #[test]
    fn the_lines_before_a_tool_change_rewrite_the_same_on_their_own() {
        // The place of the change in the rewritten layer is the length of what comes before it.
        let g = b"G1 E-0.8 F1800\nG91\nG1 Z0.4 E0.2\nG90\nG1 E0.8\nT1\nG1 X1 Y1 E0.5\n";
        let at = g.windows(3).position(|w| w == b"T1\n").unwrap();
        let place = absolute_e(&g[..at], b"G92 E0\n").len();
        assert!(absolute_e(g, b"G92 E0\n")[place..].starts_with(b"T1\n"));
    }

    #[test]
    fn a_change_gcode_that_selects_no_tool_gets_the_tool_command() {
        // Orca's `custom_gcode_changes_tool`: the last tool command at a line start counts.
        assert!(changes_tool("G91\nM400\nT2\nG90\n", "T", 2));
        assert!(changes_tool("  T1 H-1\n", "T", 1));
        assert!(
            !changes_tool("M109 S210 T1\nSM_PRINT_PREEXTRUDE_FILAMENT INDEX=1\n", "T", 1),
            "T in a word is not a tool change"
        );
        assert!(!changes_tool("T1\nT0\n", "T", 1), "the last one wins");
        assert!(!changes_tool("TIMELAPSE_TAKE_FRAME\n", "T", 0));
        assert!(changes_tool("M135 T3\n", "M135 T", 3));
    }

    #[test]
    fn change_time_follows_the_extruder_map() {
        // H2D: filaments 1 and 2 on the left and right nozzle, 3 on the right as well.
        let mut c = PrintConfig::default();
        c.raw
            .insert("nozzle_diameter".into(), serde_json::json!([0.4, 0.4]));
        c.raw.insert("filament_map".into(), serde_json::json!([1, 2, 2]));
        c.raw
            .insert("machine_switch_extruder_time".into(), serde_json::json!(5.6));
        c.raw
            .insert("machine_load_filament_time".into(), serde_json::json!(26));
        c.raw
            .insert("machine_unload_filament_time".into(), serde_json::json!(26));
        let mut k = ChangeClock::new(&c);
        assert!(near(k.change(0), 26.0), "the first load");
        assert!(
            near(k.change(1), 5.6 + 26.0),
            "an empty extruder: switch and load"
        );
        assert!(near(k.change(0), 5.6), "the left nozzle still holds filament 1");
        assert!(
            near(k.change(2), 5.6 + 52.0),
            "the right nozzle held filament 2: unload, load, switch"
        );
        assert!(near(k.change(2), 0.0), "already there");
        // U1: four tools, one filament each, 5 s a change and no loading.
        let mut c = PrintConfig::default();
        c.raw
            .insert("nozzle_diameter".into(), serde_json::json!([0.4, 0.4, 0.4, 0.4]));
        c.raw
            .insert("machine_tool_change_time".into(), serde_json::json!(5));
        let mut k = ChangeClock::new(&c);
        assert!(near(k.change(0), 0.0));
        assert!(near(k.change(3), 5.0));
        assert!(near(k.change(1), 5.0));
        assert!(
            near(tool_change_time(&c, None, b"", None, 0.0), 5.0),
            "the stateless fallback is the switch"
        );
        // The same U1 with one nozzle listed for all four tools, as its settings give it.
        c.raw.insert("nozzle_diameter".into(), serde_json::json!([0.4]));
        c.raw
            .insert("single_extruder_multi_material".into(), serde_json::json!(false));
        let mut k = ChangeClock::new(&c);
        assert!(near(k.change(0), 0.0));
        assert!(near(k.change(3), 5.0));
        assert!(near(k.change(1), 5.0));
        assert!(near(k.change(1), 0.0), "already there");
        assert!(near(tool_change_time(&c, None, b"", None, 0.0), 5.0));
        // One nozzle with an AMS: unload and load, the first unload free.
        let mut c = PrintConfig::default();
        c.raw
            .insert("machine_load_filament_time".into(), serde_json::json!(29));
        c.raw
            .insert("machine_unload_filament_time".into(), serde_json::json!(28));
        let mut k = ChangeClock::new(&c);
        assert!(near(k.change(0), 29.0));
        assert!(near(k.change(1), 57.0));
        assert!(near(tool_change_time(&c, None, b"", None, 0.0), 57.0));
    }

    #[test]
    fn fan_ramps_to_full_and_beds_take_the_highest_filament() {
        let mut c = PrintConfig {
            close_fan_the_first_x_layers: 1,
            ..PrintConfig::default()
        };
        c.raw.insert("full_fan_speed_layer".into(), serde_json::json!(4));
        assert_eq!(fan_ramp(&c, 0), None);
        assert!(fan_ramp(&c, 1).is_some_and(|f| (f - 1.0 / 3.0).abs() < 1e-9));
        assert!(fan_ramp(&c, 2).is_some_and(|f| (f - 2.0 / 3.0).abs() < 1e-9));
        assert_eq!(fan_ramp(&c, 3), None);
        // 100 percent on a quick layer: a third, two thirds, then full.
        (c.fan_max_speed, c.slow_down_layer_time) = (100.0, 1000.0);
        let fans: Vec<i64> = (0..4).map(|i| layer_fan(&c, i, 5.0, 1)).collect();
        assert_eq!(fans, vec![0, 84, 171, 255]);
        // Bed temperature by the highest of the layer's filaments.
        c.raw
            .insert("hot_plate_temp".into(), serde_json::json!([55, 70, 60]));
        assert!((bed_for(&c, "hot_plate_temp", &[1, 3], 55.0) - 55.0).abs() < 1e-9);
        c.raw.insert(
            "bed_temperature_formula".into(),
            serde_json::json!("by_highest_temp"),
        );
        assert!((bed_for(&c, "hot_plate_temp", &[1, 3], 55.0) - 60.0).abs() < 1e-9);
        assert!((bed_for(&c, "hot_plate_temp", &[], 55.0) - 55.0).abs() < 1e-9);
        // Overhang fan on every outer wall at a 0% threshold.
        assert!(!overhang_fan_on_walls(&c));
        c.raw
            .insert("overhang_fan_threshold".into(), serde_json::json!(["0%"]));
        assert!(overhang_fan_on_walls(&c));
    }

    #[test]
    fn layer_fan_as_orca_writes_it() {
        // values from orca 2.4.2 on a cube: min 35, max 90, slow down at 2 s, full cooling at 40 s
        let mut c = PrintConfig {
            close_fan_the_first_x_layers: 1,
            fan_min_speed: 35.0,
            fan_max_speed: 90.0,
            slow_down_layer_time: 2.0,
            fan_cooling_layer_time: 40.0,
            ..PrintConfig::default()
        };
        assert_eq!(layer_fan(&c, 0, 1.0, 1), 0);
        assert_eq!(layer_fan(&c, 3, 1.0, 1), 229);
        // between the two times in whole percents: 62 of 62.5
        assert_eq!(layer_fan(&c, 3, 21.0, 1), 158);
        // slower layers stop the fan unless the filament keeps it on
        assert_eq!(layer_fan(&c, 3, 60.0, 1), 0);
        // A layer the slowdown stretched to its target (1.001 x 2 s) is a short layer: the maximum, where Orca
        // writes the maximum less one percent (89 %, S227), as it still does with the slowdown off.
        assert_eq!(layer_fan(&c, 3, 2.002, 1), 229);
        c.slow_down_for_layer_cooling = false;
        assert_eq!(layer_fan(&c, 3, 2.002, 1), 227);
        c.slow_down_for_layer_cooling = true;
        c.raw.insert(
            "reduce_fan_stop_start_freq".into(),
            serde_json::json!([false, true]),
        );
        assert_eq!(layer_fan(&c, 3, 60.0, 1), 0);
        assert_eq!(layer_fan(&c, 3, 60.0, 2), 89);
        c.raw
            .insert("part_cooling_fan_min_pwm".into(), serde_json::json!(50));
        assert_eq!(layer_fan(&c, 3, 60.0, 2), 127);
        assert_eq!(layer_fan(&c, 3, 60.0, 1), 0);
    }

    #[test]
    fn fan_percent_to_pwm_at_the_edges() {
        // The integer reference slicer's output for a flat fan of each percent on the A1 cube: 255.5 per hundred,
        // cut to an integer, so 29 and 49 percent give 74 and 125 (2.55 per percent would give 73 and 124), and only
        // 100 percent gives 255.
        let mut c = PrintConfig::default();
        let pwm: Vec<i64> = [0.0, 1.0, 29.0, 49.0, 50.0, 99.0, 99.9, 100.0, 120.0]
            .iter()
            .map(|&p| fan_pwm(&c, p))
            .collect();
        assert_eq!(pwm, vec![0, 2, 74, 125, 127, 252, 252, 255, 255]);
        c.raw
            .insert("part_cooling_fan_min_pwm".into(), serde_json::json!(30));
        assert_eq!(fan_pwm(&c, 0.0), 0);
        assert_eq!(fan_pwm(&c, 1.0), 76);
        assert_eq!(fan_pwm(&c, 99.0), 252);
    }

    #[test]
    fn a1_strict_case_fans() {
        // The A1 cube of the strict printer comparison: fan 20 to 100 %, 5 s and 60 s, no slowdown. A layer under
        // 5 s runs at 100 % (S255); one just over it blends to 99 % (S252), as the reference writes on its layer 99.
        let c = PrintConfig {
            close_fan_the_first_x_layers: 1,
            fan_min_speed: 20.0,
            fan_max_speed: 100.0,
            slow_down_layer_time: 5.0,
            fan_cooling_layer_time: 60.0,
            slow_down_for_layer_cooling: false,
            ..PrintConfig::default()
        };
        assert_eq!(layer_fan(&c, 0, 4.0, 1), 0);
        assert_eq!(layer_fan(&c, 1, 4.35, 1), 255);
        assert_eq!(layer_fan(&c, 98, 5.3, 1), 252);
        assert_eq!(layer_fan(&c, 98, 5.0, 1), 255);
    }

    fn s(v: i64, d: u32) -> String {
        let mut b = Vec::new();
        put_fixed(&mut b, v, d);
        String::from_utf8(b).unwrap()
    }

    #[test]
    fn fixed_formatting() {
        assert_eq!(s(123_456, 3), "123.456");
        assert_eq!(s(120_000, 3), "120");
        assert_eq!(s(120_500, 3), "120.5");
        assert_eq!(s(5, 3), "0.005");
        assert_eq!(s(-80_000, 5), "-0.8");
        assert_eq!(s(0, 5), "0");
        assert_eq!(s(3_136, 5), "0.03136");
    }

    #[test]
    fn temperatures_follow_the_flavor() {
        let line = |f: GcodeFlavor, wait: bool, tool: Option<u8>| {
            let mut b = Vec::new();
            temperature_line(&mut b, f, 215.0, wait, tool, "");
            String::from_utf8(b).unwrap()
        };
        assert_eq!(line(GcodeFlavor::Marlin2, false, None), "M104 S215\n");
        assert_eq!(line(GcodeFlavor::Marlin, true, Some(1)), "M109 S215 T1\n");
        assert_eq!(line(GcodeFlavor::RepRapFirmware, false, Some(1)), "G10 S215 P1\n");
        assert_eq!(
            line(GcodeFlavor::RepRapFirmware, true, Some(0)),
            "G10 S215 P0\nM116 ; wait for temperature to be reached\n"
        );
        assert_eq!(
            line(GcodeFlavor::Teacup, true, None),
            "M104 S215\nM116 ; wait for temperature to be reached\n"
        );
        assert_eq!(line(GcodeFlavor::Mach3, false, None), "M104 P215\n");
        assert_eq!(
            line(GcodeFlavor::MakerWare, true, None),
            "",
            "MakerWare cannot wait"
        );
    }

    #[test]
    fn custom_gcode_loses_the_feed_rates_that_change_nothing() {
        // orca's cooling buffer: the same feed rate goes from a move, and a move of nothing goes whole
        let text = "G1 X-48.2 F3000\nG1 Z9.2 F3000 ; up\nG1 F3000\n    G1 X1 F3000\nG1 Y128 F9000\nM400\nG1 E2 F9000\n";
        assert_eq!(
            strip_feeds(text, 1200),
            "G1 X-48.2 F3000\nG1 Z9.2 ; up\n    G1 X1 F3000\nG1 Y128 F9000\nM400\nG1 E2\n"
        );
        assert_eq!(strip_feeds("G1 E23.7 F523.843\n", 523), "G1 E23.7\n");
    }

    #[test]
    fn the_fan_and_the_preamble_follow_the_flavor() {
        assert_eq!(fan_cmd(GcodeFlavor::Marlin2, 0), "M106 S0\n");
        assert_eq!(fan_cmd(GcodeFlavor::Marlin2, 128), "M106 S128\n");
        assert_eq!(fan_cmd(GcodeFlavor::Sailfish, 128), "M126\n");
        assert_eq!(fan_cmd(GcodeFlavor::MakerWare, 0), "M127\n");
        assert_eq!(fan_cmd(GcodeFlavor::Mach3, 128), "M106 P128\n");
        let cfg = PrintConfig::default();
        let pre = |f| String::from_utf8(e_mode_line(&cfg, f)).unwrap();
        assert_eq!(
            pre(GcodeFlavor::Marlin2),
            "G90\nG21\nM83 ; use relative distances for extrusion\n"
        );
        assert_eq!(pre(GcodeFlavor::Mach3), "G90\nG21\n");
        assert_eq!(pre(GcodeFlavor::MakerWare), "");
    }

    #[test]
    fn retraction_is_an_e_move_or_the_firmwares_own() {
        let mut b = Vec::new();
        let plain = Retraction {
            flavor: GcodeFlavor::Marlin2,
            firmware: false,
            reset_e: false,
        };
        retract_move(&mut b, plain, -80_000, 1800);
        retract_move(&mut b, plain, 80_000, 1800);
        assert_eq!(String::from_utf8(b).unwrap(), "G1 E-0.8 F1800\nG1 E0.8 F1800\n");
        let mut b = Vec::new();
        let fw = Retraction {
            flavor: GcodeFlavor::Machinekit,
            firmware: true,
            reset_e: false,
        };
        retract_move(&mut b, fw, -80_000, 1800);
        retract_move(&mut b, fw, 80_000, 1800);
        assert_eq!(String::from_utf8(b).unwrap(), "G22 ; retract\nG23 ; unretract\n");
        let mut b = Vec::new();
        let mw = Retraction {
            flavor: GcodeFlavor::MakerWare,
            firmware: false,
            reset_e: false,
        };
        retract_move(&mut b, mw, -80_000, 1800);
        retract_move(&mut b, mw, 80_000, 1800);
        assert_eq!(
            String::from_utf8(b).unwrap(),
            "G1 E-0.8 F1800\nM103 ; extruder off\nM101 ; extruder on\nG1 E0.8 F1800\n"
        );
    }

    /// The nozzle wipe of a row from `from` to `to` with a 0.8 mm retraction, 1 mm of E per mm of row.
    fn nozzle_wipe_text(from: (f64, f64), to: (f64, f64), spiral: Option<(u32, f64)>, angle: f64) -> String {
        let w = NozzleWipe {
            style: Retraction {
                flavor: GcodeFlavor::Bambu,
                firmware: false,
                reset_e: false,
            },
            retract: e_units(0.8),
            retract_feed: 1800,
            row_feed: 1782,
            spiral,
            angle,
            travel_lines: "M204 S500\n".into(),
            print_lines: "M204 S1500\n".into(),
            reheat: Some("M104 T0 S220 N0 ;Wipe tower reheat before wipe\n".into()),
        };
        let pts = [Point::from_mm(from.0, from.1), Point::from_mm(to.0, to.1)];
        let mut b = Vec::new();
        let (e, end) = write_nozzle_wipe(&mut b, Point::new(0, 0), &w, &pts, &|len| e_units(len));
        assert_eq!(end, pts[1]);
        assert_eq!(
            e,
            e_units(pts[0].dist_mm(pts[1])),
            "the row extrudes what it would without the wipe"
        );
        String::from_utf8(b).unwrap()
    }

    #[test]
    fn a_nozzle_wipe_prints_3_mm_then_travels_back_and_forward_slowly() {
        // A row toward lower X, as the first row of a later layer.
        assert_eq!(
            nozzle_wipe_text((45.645, 212.785), (25.645, 212.785), None, 0.0),
            "G1 X42.645 Y212.785 E3\nG1 E-0.8 F1800\nM204 S500\nG1 X47.145 F600\nG1 X42.645 F240\n\
             G1 E0.8 F1800\nM104 T0 S220 N0 ;Wipe tower reheat before wipe\nM204 S1500\n\
             G1 X25.645 Y212.785 E17 F1782\n"
        );
    }

    #[test]
    fn a_row_shorter_than_3_mm_is_printed_whole_before_the_wipe() {
        // The travels are 1.5 times the row: 3 mm back, 3 mm forward to the row's end.
        assert_eq!(
            nozzle_wipe_text((10.0, 5.0), (12.0, 5.0), None, 0.0),
            "G1 X12 Y5 E2\nG1 E-0.8 F1800\nM204 S500\nG1 X9 F600\nG1 X12 F240\nG1 E0.8 F1800\n\
             M104 T0 S220 N0 ;Wipe tower reheat before wipe\nM204 S1500\n"
        );
    }

    #[test]
    fn flat_ironing_spirals_round_the_row_start() {
        // 4 mm2 at a 0.5 mm bead is two loops.
        assert_eq!(spiral_loops(4.0, 0.5), (2, 0.5));
        assert_eq!(spiral_loops(0.0, 0.5).0, 0);
        let text = nozzle_wipe_text(
            (62.484, 236.33),
            (84.484, 236.33),
            Some(spiral_loops(4.0, 0.5)),
            0.0,
        );
        assert_eq!(
            text,
            "G1 X65.484 Y236.33 E3\nG1 E-0.8 F1800\nM204 S500\nG1 X60.984 F600\nG1 X62.484 F240\n\
             G1 X62.984 F600\nG1 Y236.83\nG1 X61.984\nG1 Y235.83\nG1 X63.484\nG1 Y237.33\nG1 X61.484\n\
             G1 Y235.33\nG1 X65.484 Y236.33 F1782\nG1 E0.8 F1800\nM104 T0 S220 N0 ;Wipe tower reheat before wipe\n\
             M204 S1500\nG1 X84.484 Y236.33 E19 F1782\n"
        );
        // No area, no spiral: the move forward to the row start and the way back stay.
        let none = nozzle_wipe_text(
            (62.484, 236.33),
            (84.484, 236.33),
            Some(spiral_loops(0.0, 0.5)),
            0.0,
        );
        assert!(
            none.contains("G1 X60.984 F600\nG1 X62.484 F240\nG1 X65.484 F1782\nG1 E0.8"),
            "{none}"
        );
    }

    #[test]
    fn the_spiral_follows_a_turned_tower() {
        // Turned a quarter turn the tower's X runs along the plate's Y: the first spiral move goes +Y.
        let text = nozzle_wipe_text((10.0, 10.0), (10.0, 30.0), Some((1, 0.5)), 90.0);
        let spiral: Vec<&str> = text
            .lines()
            .skip_while(|l| !l.ends_with("F240"))
            .skip(1)
            .take(4)
            .collect();
        assert_eq!(
            spiral,
            ["G1 Y10.5 F600", "G1 X9.5", "G1 Y9.5", "G1 X10.5"],
            "{text}"
        );
    }

    #[test]
    fn the_reheat_skips_the_first_layer_and_a_filament_that_does_not_cool() {
        let mut c = PrintConfig {
            nozzle_temperature: vec![220.0, 230.0],
            ..PrintConfig::default()
        };
        c.raw
            .insert("filament_cooling_before_tower".into(), serde_json::json!([10, 0]));
        assert_eq!(tower_reheat(&c, 1, 0, 0), None);
        assert_eq!(
            tower_reheat(&c, 1, 3, 1).as_deref(),
            Some("M104 T1 S220 N0 ;Wipe tower reheat before wipe\n")
        );
        assert_eq!(tower_reheat(&c, 2, 3, 0), None);
    }

    /// E per mm of a 100 mm path of `feature`, 0.5 wide at flow 1, alone on the third layer (0.2 mm) of a block
    /// sliced at filament flow ratio 0.9 and print flow ratio 0.95.
    fn e_per_mm_of(feature: Feature) -> f64 {
        let (out, config) = block_layers(&serde_json::json!({
            "filament_flow_ratio": ["0.9"], "print_flow_ratio": "0.95", "use_relative_e_distances": true,
            "layer_height": 0.2, "initial_layer_print_height": 0.2, "brim_width": 0, "skirt_loops": 0,
        }));
        let mut l = out.layers[2].clone();
        assert!((l.height - 0.2).abs() < 1e-6, "{}", l.height);
        l.points = vec![Point::from_mm(110.0, 120.0), Point::from_mm(210.0, 120.0)];
        l.zs.clear();
        l.flows.clear();
        l.paths = vec![crate::output::PathInfo {
            start: 0,
            end: 2,
            tool: 1,
            feature,
            speed_mm_s: 50.0,
            width_mm: 0.5,
            flow: 1.0,
            dz: 0.0,
            overhang_fan: false,
            owner: crate::preview::OBJECT_NONE,
            tower_wipe: false,
            tower_hop: false,
            slow_span: false,
        }];
        let shared = Shared::new(&out, &config);
        let chunk = emit_layer(&l, &out, &config, config.gcode_flavor, false, &[], &shared);
        let text = String::from_utf8(chunk.bytes).unwrap();
        let line = text
            .lines()
            .find(|s| s.starts_with("G1 X210") && s.contains(" E"))
            .unwrap_or_else(|| panic!("{text}"));
        let e: f64 = line
            .split_whitespace()
            .find_map(|w| w.strip_prefix('E'))
            .and_then(|v| v.parse().ok())
            .unwrap();
        e / 100.0
    }

    #[test]
    fn a_tower_path_extrudes_the_plain_bead_and_a_wall_its_flow_ratios() {
        let tower = e_per_mm_of(Feature::PrimeTower);
        assert!((tower - 0.038_006).abs() < 2e-6, "tower {tower}");
        let wall = e_per_mm_of(Feature::OuterWall);
        assert!((wall - 0.032_495).abs() < 2e-6, "outer wall {wall}");
    }

    /// Layer `index`: one straight `feature` path `mm` long at `speed`, at 0.2 mm layers.
    fn line_layer(index: u32, feature: Feature, mm: f64, speed: f32) -> LayerPaths {
        let y = 10.0 + f64::from(index);
        #[allow(clippy::cast_precision_loss, reason = "a small layer index")]
        let z = 0.2 * (index + 1) as f32;
        LayerPaths {
            index,
            local: index,
            z,
            height: 0.2,
            start_tool: 1,
            points: vec![Point::from_mm(10.0, y), Point::from_mm(10.0 + mm, y)],
            paths: vec![crate::output::PathInfo {
                start: 0,
                end: 2,
                tool: 1,
                feature,
                speed_mm_s: speed,
                width_mm: 0.42,
                flow: 1.0,
                dz: 0.0,
                overhang_fan: false,
                owner: crate::preview::OBJECT_NONE,
                tower_wipe: false,
                tower_hop: false,
                slow_span: false,
            }],
            ..LayerPaths::default()
        }
    }

    /// A support-only layer (60 mm of support at 60 mm/s, 1 s) and the object layer after it (240 mm of inner wall
    /// at 80 mm/s, 3 s), each slowed on its own for a 10 s layer time at `min_speed`, then settled: the two
    /// layers' speeds and their summed time in the cooling model.
    fn settled_support_pair(min_speed: f64) -> (f32, f32, f64) {
        let cfg = PrintConfig {
            slow_down_for_layer_cooling: true,
            slow_down_layer_time: 10.0,
            slow_down_min_speed: min_speed,
            ..PrintConfig::default()
        };
        let mut layers = vec![
            line_layer(4, Feature::Support, 60.0, 60.0),
            line_layer(5, Feature::InnerWall, 240.0, 80.0),
        ];
        for l in &mut layers {
            crate::paths::cool(l, &cfg);
        }
        let mut out = SliceOutput {
            layers,
            tool_count: 1,
            ..SliceOutput::default()
        };
        settle_cooling(&mut out, &cfg, (None, None));
        let speed = |k: usize| {
            out.layers
                .get(k)
                .and_then(|l| l.paths.first())
                .map_or(0.0, |p| p.speed_mm_s)
        };
        let time: f64 = out
            .layers
            .iter()
            .map(|l| crate::paths::cooling_time(l, &cfg) + f64::from(l.cooling_extra_s))
            .sum();
        (speed(0), speed(1), time)
    }

    #[test]
    fn a_support_only_layer_slows_with_the_object_layer_after_it() {
        // U3: one feed for both, 30 mm/s, and 10 s between them (each slowed to 10 s alone: 6 and 24 mm/s).
        let (support, wall, time) = settled_support_pair(5.0);
        assert!(
            (support - wall).abs() < 0.005 * wall,
            "support {support}, wall {wall}"
        );
        assert!((28.0..32.0).contains(&wall), "support {support}, wall {wall}");
        assert!((time - 10.0).abs() < 0.3, "{time} s");
    }

    #[test]
    fn a_support_and_object_unit_stops_at_the_minimum_speed() {
        // U4: the minimum speed holds both at 40 mm/s, 7.5 s, short of the target.
        let (support, wall, time) = settled_support_pair(40.0);
        assert!(
            (support - 40.0).abs() < 1e-3 && (wall - 40.0).abs() < 1e-3,
            "support {support}, wall {wall}"
        );
        assert!((time - 7.5).abs() < 0.3, "{time} s");
    }
}
