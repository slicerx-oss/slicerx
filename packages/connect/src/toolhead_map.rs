// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! Filament choices for a four-tool printer, without printer side effects.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod color;

const MAP_HEADER: &str = "; slicerx_toolhead_map = ";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreparedToolheadMap {
    pub version: u8,
    pub source_sha256: String,
    pub needs: Vec<ToolheadNeed>,
    pub selected: BTreeMap<u8, u8>,
    pub selected_heads: Vec<LoadedToolhead>,
}

impl PreparedToolheadMap {
    pub fn matches_loaded(&self, heads: &[LoadedToolhead]) -> bool {
        if self.selected_heads.is_empty() {
            return heads.is_empty();
        }
        let selected: BTreeSet<_> = self.selected.values().copied().collect();
        self.selected_heads.len() == selected.len()
            && selected.iter().all(|tool| {
                let original = self.selected_heads.iter().find(|head| head.tool == *tool);
                let current = heads.iter().find(|head| head.tool == *tool);
                original.is_some() && original == current
            })
    }
}

/// The mapping carried by a prepared file. The start operation must establish an identity firmware map.
pub fn prepared_map(data: &[u8]) -> Result<Option<PreparedToolheadMap>, String> {
    let first = data.split(|b| *b == b'\n').next().unwrap_or_default();
    if !first.starts_with(MAP_HEADER.as_bytes()) {
        return Ok(None);
    }
    if first.len() > 16_384 {
        return Err("The toolhead mapping header is too large".to_owned());
    }
    let text = std::str::from_utf8(first).map_err(|_| "Invalid toolhead mapping header")?;
    let map: PreparedToolheadMap = serde_json::from_str(text.trim_start_matches(MAP_HEADER))
        .map_err(|_| "Invalid toolhead mapping header")?;
    if map.version != 1
        || map.source_sha256.len() != 64
        || !map.source_sha256.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("Unsupported toolhead mapping header".to_owned());
    }
    Ok(Some(map))
}

/// Rewrites a copy for the selected physical tools. Nothing is uploaded or started.
pub fn prepare_toolhead_file(
    mut file: crate::JobFile,
    needs: &[ToolheadNeed],
    heads: &[LoadedToolhead],
    selected: &BTreeMap<u8, u8>,
) -> Result<(crate::JobFile, ToolheadPlan), String> {
    if file.kind != crate::JobKind::Gcode {
        return Err("Toolhead mapping requires a plain G-code file".to_owned());
    }
    if file.data.len() > 512 * 1024 * 1024 {
        return Err("The G-code file is too large to prepare".to_owned());
    }
    let text = std::str::from_utf8(&file.data).map_err(|_| "Toolhead mapping requires UTF-8 G-code")?;
    if text.contains(MAP_HEADER) {
        return Err("This file is already mapped; prepare again from the original file".to_owned());
    }
    let source_sha256 = crate::types::hex(&Sha256::digest(&file.data));
    if source_sha256 != file.sha256.to_ascii_lowercase() {
        return Err("The source file hash does not match its bytes".to_owned());
    }
    let mut plan = plan_toolheads(needs, heads, selected)?;
    if selected.len() != needs.len() || !plan.ready {
        return Err("Choose a loaded toolhead for every job filament before preparing the file".to_owned());
    }
    let rewrite = rewrite_text(text, selected).map_err(|refusal| refusal.to_string())?;
    plan.changed_lines = rewrite.counts.changed_lines;
    let declared: BTreeSet<_> = needs.iter().map(|need| need.tool).collect();
    let moved: BTreeSet<_> = rewrite
        .used
        .difference(&rewrite.passed_through)
        .copied()
        .collect();
    if moved != declared {
        return Err("The declared job filaments do not match the G-code tool selections".to_owned());
    }
    let map = PreparedToolheadMap {
        version: 1,
        source_sha256,
        needs: needs.to_vec(),
        selected: selected.clone(),
        selected_heads: heads
            .iter()
            .filter(|head| selected.values().any(|tool| *tool == head.tool))
            .cloned()
            .collect(),
    };
    let header = serde_json::to_string(&map).map_err(|_| "Could not encode toolhead mapping")?;
    file.data = format!("{MAP_HEADER}{header}\n{}", rewrite.body).into_bytes();
    file.sha256 = crate::types::hex(&Sha256::digest(&file.data));
    Ok((file, plan))
}

/// How many references an offline remap changed, by kind. A reference already naming its target is not counted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemapCounts {
    /// Lines whose text changed.
    pub changed_lines: usize,
    /// Tool selections (`T<n>`).
    pub tool_changes: usize,
    /// Indexed temperature and pressure advance parameters (`T<n>` on M104, M109, M116 and M900), and Klipper's
    /// `HEATER=extruder<n>` and `SENSOR=extruder<n>`.
    pub temperatures: usize,
    /// `INDEX=` on `SM_PRINT_PREEXTRUDE_FILAMENT`.
    pub preextrude_indexes: usize,
    /// `INDEX=` on `SM_PRINT_FLOW_CALIBRATE`.
    pub flow_calibrate_indexes: usize,
    /// `EXTRUDER=extruder<n>` names.
    pub extruder_names: usize,
}

/// Why a remap was refused, with the 1-based line when one line caused it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemapRefusal {
    pub line: Option<usize>,
    pub reason: String,
}

impl RemapCounts {
    /// The count a rewritten word adds to, by the word's own kind.
    fn of(&mut self, command: &str, word_index: usize, word: &str) -> &mut usize {
        if word.starts_with("EXTRUDER=") {
            &mut self.extruder_names
        } else if word.starts_with("INDEX=") && command == "SM_PRINT_PREEXTRUDE_FILAMENT" {
            &mut self.preextrude_indexes
        } else if word.starts_with("INDEX=") {
            &mut self.flow_calibrate_indexes
        } else if word_index == 0 {
            &mut self.tool_changes
        } else {
            &mut self.temperatures
        }
    }
}

impl std::fmt::Display for RemapRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.line {
            Some(line) => write!(f, "Line {line}: {}", self.reason),
            None => f.write_str(&self.reason),
        }
    }
}

impl std::error::Error for RemapRefusal {}

impl From<String> for RemapRefusal {
    fn from(reason: String) -> Self {
        Self { line: None, reason }
    }
}

/// A G-code file with its logical tools moved to other physical toolheads.
#[derive(Debug, Clone)]
pub struct Remapped {
    pub data: Vec<u8>,
    pub source_sha256: String,
    pub sha256: String,
    pub counts: RemapCounts,
    /// The logical tools the file selects.
    pub used: BTreeSet<u8>,
    /// Tools the file selects but never extrudes with that the map leaves out: their references stay as written.
    pub passed_through: BTreeSet<u8>,
}

/// Rewrites a sliced U1 file for a map of logical tool to physical toolhead, with the same rewrite and refusals as a
/// prepared send, and without a printer: no spool data, no mapping header, nothing uploaded. A map that sends every
/// tool to itself returns the bytes unchanged. A tool the file selects but never extrudes with (a start G-code that
/// heats and selects T0 for the bed check on a plate that prints nothing in filament 1) may be left out of the map:
/// it stays as written, so that step runs on the head the file names. A tool that extrudes must be in the map.
pub fn remap_gcode(data: &[u8], selected: &BTreeMap<u8, u8>) -> Result<Remapped, RemapRefusal> {
    if selected.is_empty() {
        return Err("Map at least one tool".to_owned().into());
    }
    if selected.iter().any(|(tool, head)| *tool >= 32 || *head > 3) {
        return Err("Map tools 0 to 31 onto toolheads 0 to 3".to_owned().into());
    }
    if data.len() > 512 * 1024 * 1024 {
        return Err("The G-code file is too large to prepare".to_owned().into());
    }
    let text = std::str::from_utf8(data).map_err(|_| "Toolhead mapping requires UTF-8 G-code".to_owned())?;
    if text.contains(MAP_HEADER) {
        return Err(
            "This file is already mapped; prepare again from the original file"
                .to_owned()
                .into(),
        );
    }
    let rewrite = rewrite_text(text, selected)?;
    let data = rewrite.body.into_bytes();
    Ok(Remapped {
        source_sha256: crate::types::hex(&Sha256::digest(text.as_bytes())),
        sha256: crate::types::hex(&Sha256::digest(&data)),
        data,
        counts: rewrite.counts,
        used: rewrite.used,
        passed_through: rewrite.passed_through,
    })
}

struct Rewrite {
    body: String,
    counts: RemapCounts,
    used: BTreeSet<u8>,
    passed_through: BTreeSet<u8>,
}

/// What the rewrite of one line reads and adds to.
struct Pass<'a> {
    selected: &'a BTreeMap<u8, u8>,
    extruding: &'a BTreeSet<u8>,
    used: BTreeSet<u8>,
    passed_through: BTreeSet<u8>,
    counts: RemapCounts,
}

fn rewrite_text(text: &str, selected: &BTreeMap<u8, u8>) -> Result<Rewrite, RemapRefusal> {
    let extruding = extruding_tools(text);
    let mut pass = Pass {
        selected,
        extruding: &extruding,
        used: BTreeSet::new(),
        passed_through: BTreeSet::new(),
        counts: RemapCounts::default(),
    };
    let mut body = String::with_capacity(text.len());
    for (line_no, line) in text.split_inclusive('\n').enumerate() {
        let rewritten = rewrite_line(line, &mut pass).map_err(|reason| RemapRefusal {
            line: Some(line_no + 1),
            reason,
        })?;
        pass.counts.changed_lines += usize::from(rewritten != line);
        body.push_str(&rewritten);
    }
    Ok(Rewrite {
        body,
        counts: pass.counts,
        used: pass.used,
        passed_through: pass.passed_through,
    })
}

/// The logical tools that push filament: a move with a positive E (relative, past the last E when absolute, either one
/// before the file sets M82 or M83) while the tool is selected, or a pre-extrude or flow calibration naming it by
/// `INDEX=`. Anything that might extrude counts, so a doubtful tool is held to the map. A selection by physical head
/// (`A0`) ends the logical tool until the next one.
fn extruding_tools(text: &str) -> BTreeSet<u8> {
    let mut extruding = BTreeSet::new();
    let mut tool: Option<u8> = None;
    let mut relative: Option<bool> = None;
    let mut e = 0.0_f64;
    let number = |word: &str, prefix: &str| word.strip_prefix(prefix).and_then(|n| n.parse::<f64>().ok());
    for line in text.lines() {
        let code = line.split_once(';').map_or(line, |(code, _)| code);
        let mut words = code.split_whitespace();
        let Some(command) = words.next() else { continue };
        match command {
            "M82" => relative = Some(false),
            "M83" => relative = Some(true),
            "G92" => {
                if let Some(v) = words.find_map(|w| number(w, "E")) {
                    e = v;
                }
            }
            "G0" | "G1" | "G2" | "G3" => {
                if let Some(v) = words.find_map(|w| number(w, "E")) {
                    let pushed = match relative {
                        Some(true) => v > 0.0,
                        Some(false) => v > e,
                        None => v > 0.0 || v > e,
                    };
                    if relative != Some(true) {
                        e = v;
                    }
                    if let Some(tool) = tool.filter(|_| pushed) {
                        extruding.insert(tool);
                    }
                }
            }
            "SM_PRINT_PREEXTRUDE_FILAMENT" | "SM_PRINT_FLOW_CALIBRATE" => {
                if let Some(index) = words.find_map(|w| w.strip_prefix("INDEX=")?.parse().ok()) {
                    extruding.insert(index);
                }
            }
            _ => {
                if let Some(index) = command.strip_prefix('T').and_then(|n| n.parse::<u8>().ok()) {
                    tool = (!words.any(|w| w == "A0")).then_some(index);
                }
            }
        }
    }
    extruding
}

/// The physical toolhead for a logical tool. A tool that never extrudes and that the map leaves out stays as written,
/// when it names one of the U1's four toolheads.
fn mapped(index: &str, pass: &mut Pass) -> Result<u8, String> {
    let index: u8 = index.parse().map_err(|_| "Invalid tool index")?;
    if let Some(head) = pass.selected.get(&index) {
        return Ok(*head);
    }
    if index <= 3 && !pass.extruding.contains(&index) {
        pass.passed_through.insert(index);
        return Ok(index);
    }
    Err(format!("Tool {index} has no selected loaded toolhead"))
}

fn checked_tool_command(code: &str, command: &str) -> Result<bool, String> {
    if code.contains(['{', '}', '*'])
        || (command.starts_with('N')
            && command
                .get(1..2)
                .is_some_and(|s| s.bytes().all(|b| b.is_ascii_digit())))
    {
        return Err("Resolve templates and remove line numbers/checksums before toolhead mapping".to_owned());
    }
    if ["M104", "M109", "M116", "M900"]
        .iter()
        .any(|prefix| command.starts_with(prefix) && command != *prefix)
    {
        return Err(
            "Separate indexed temperature commands and parameters with spaces before mapping".to_owned(),
        );
    }
    let upper = command.to_ascii_uppercase();
    if upper != command
        && (upper.starts_with('T')
            || upper.starts_with("SET_PRINT_EXTRUDER_MAP")
            || matches!(
                upper.as_str(),
                "M104"
                    | "M109"
                    | "M116"
                    | "M900"
                    | "SET_PRESSURE_ADVANCE"
                    | "SM_PRINT_PREEXTRUDE_FILAMENT"
                    | "SM_PRINT_FLOW_CALIBRATE"
                    | "SET_PRINT_TASK_PARAMETERS"
                    | "LOAD_PRINT_TASK_CONFIG"
                    | "RESET_PRINT_TASK_CONFIG"
                    | "SET_PRINT_USED_EXTRUDERS"
            ))
    {
        return Err("Use uppercase tool commands before mapping".to_owned());
    }
    let tool_command = command.starts_with('T')
        && command
            .get(1..)
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
    if command.starts_with('T')
        && !tool_command
        && command
            .get(1..2)
            .is_some_and(|s| s.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err("Separate tool commands and parameters with spaces before mapping".to_owned());
    }
    Ok(tool_command)
}

fn physical_tool_reference(words: &[&str], command: &str, tool_command: bool) -> Result<bool, String> {
    if !tool_command && !matches!(command, "M104" | "M109" | "M116" | "M900") {
        return Ok(false);
    }
    let mut flags = words.iter().skip(1).filter(|word| word.starts_with(['A', 'a']));
    let first = flags.next();
    if flags.next().is_some() {
        return Err("Use only one tool addressing flag".to_owned());
    }
    match first.copied() {
        Some("A0") => Ok(true),
        None | Some("A1") => Ok(false),
        _ => Err("Use A0 or A1 for tool addressing before mapping".to_owned()),
    }
}

/// The parameter and the tool index of a word that names an extruder the way Klipper does: `EXTRUDER=extruder1`, and
/// as a heater or its sensor `HEATER=extruder1` and `SENSOR=extruder1`. The first extruder has no index.
fn klipper_extruder(word: &str) -> Option<(&str, &str)> {
    let (name, value) = word.split_once('=')?;
    let index = value.strip_prefix("extruder")?;
    let heater = matches!(name, "HEATER" | "SENSOR") && index.bytes().all(|b| b.is_ascii_digit());
    (name == "EXTRUDER" || heater).then_some((name, index))
}

fn lowercase_tool_parameter(word: &str, command: &str, tool_command: bool) -> bool {
    ["INDEX=", "TOOL=", "EXTRUDER="].iter().any(|prefix| {
        word.get(..prefix.len())
            .is_some_and(|name| name.eq_ignore_ascii_case(prefix) && name != *prefix)
    }) || word.split_once('=').is_some_and(|(name, value)| {
        ["HEATER", "SENSOR"]
            .iter()
            .any(|p| name.eq_ignore_ascii_case(p) && name != *p)
            && value.starts_with("extruder")
    }) || ((tool_command || matches!(command, "M104" | "M109" | "M116" | "M900"))
        && word.starts_with(['t', 'a']))
}

fn rewrite_line(line: &str, pass: &mut Pass) -> Result<String, String> {
    let code = line.split_once(';').map_or(line, |(code, _)| code);
    let words: Vec<_> = code.split_whitespace().collect();
    let Some(command) = words.first().copied() else {
        return Ok(line.to_owned());
    };
    let tool_command = checked_tool_command(code, command)?;
    let physical = physical_tool_reference(&words, command, tool_command)?;
    let mut replacements: Vec<(usize, usize, String)> = Vec::new();
    let mut cursor = 0;
    for (word_index, word) in words.iter().enumerate() {
        if word_index > 0 && lowercase_tool_parameter(word, command, tool_command) {
            return Err("Use uppercase tool parameter names before mapping".to_owned());
        }
        let start = code
            .get(cursor..)
            .and_then(|s| s.find(word))
            .map(|n| cursor + n)
            .ok_or("Invalid G-code token")?;
        cursor = start + word.len();
        let replacement = if word_index == 0 && tool_command && !physical {
            let index = word.get(1..).ok_or("Invalid tool selection")?;
            let logical: u8 = index.parse().map_err(|_| "Invalid tool selection")?;
            pass.used.insert(logical);
            Some(format!("T{}", mapped(index, pass)?))
        } else if word_index > 0
            && matches!(command, "M104" | "M109" | "M116" | "M900")
            && word.starts_with('T')
            && !physical
        {
            Some(format!(
                "T{}",
                mapped(word.get(1..).ok_or("Invalid indexed temperature")?, pass)?
            ))
        } else if matches!(
            command,
            "SM_PRINT_PREEXTRUDE_FILAMENT" | "SM_PRINT_FLOW_CALIBRATE"
        ) && word.starts_with("INDEX=")
        {
            Some(format!(
                "INDEX={}",
                mapped(word.trim_start_matches("INDEX="), pass)?
            ))
        } else if let Some((name, index)) = klipper_extruder(word) {
            let target = mapped(if index.is_empty() { "0" } else { index }, pass)?;
            Some(if target == 0 {
                format!("{name}=extruder")
            } else {
                format!("{name}=extruder{target}")
            })
        } else {
            if word_index > 0
                && word.starts_with('T')
                && word
                    .get(1..)
                    .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                && !matches!(command, "M104" | "M109" | "M116" | "M900")
            {
                return Err(format!(
                    "Indexed tool parameter in {command} is not supported for mapping"
                ));
            }
            if matches!(command, "M104" | "M109" | "M116" | "M900")
                && word.contains('T')
                && !word.starts_with('T')
            {
                return Err("Separate indexed temperature parameters with spaces before mapping".to_owned());
            }
            if word_index > 0
                && (word.starts_with("TOOL=") || word.starts_with("INDEX=") || word.starts_with("EXTRUDER="))
                && !matches!(
                    command,
                    "SM_PRINT_EXTRUDER_PREHEAT" | "SM_PRINT_AUTO_FEED" | "SM_PRINT_FLOW_CALIBRATE"
                )
            {
                return Err(format!(
                    "Tool reference in {command} is not supported for mapping"
                ));
            }
            None
        };
        if let Some(replacement) = replacement.filter(|r| r != word) {
            *pass.counts.of(command, word_index, word) += 1;
            replacements.push((start, cursor, replacement));
        }
    }
    if command.starts_with("SET_PRINT_EXTRUDER_MAP")
        || command == "SET_PRINT_TASK_PARAMETERS"
        || command == "LOAD_PRINT_TASK_CONFIG"
        || command == "RESET_PRINT_TASK_CONFIG"
        || command == "SET_PRINT_USED_EXTRUDERS"
    {
        return Err("Embedded firmware mapping changes cannot be remapped".to_owned());
    }
    let mut result = line.to_owned();
    for (start, end, text) in replacements.into_iter().rev() {
        result.replace_range(start..end, &text);
    }
    Ok(result)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolheadNeed {
    pub tool: u8,
    pub material: String,
    pub color: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LoadedToolhead {
    pub tool: u8,
    pub loaded: bool,
    pub material: Option<String>,
    pub color: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolheadMatch {
    Match,
    Selected,
    ChoiceRequired,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolheadAssignment {
    pub tool: u8,
    pub physical_tool: Option<u8>,
    pub alternatives: Vec<u8>,
    pub status: ToolheadMatch,
    pub reason: String,
    pub color_mismatch: bool,
    pub material_mismatch: bool,
    pub empty: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolheadPlan {
    pub ready: bool,
    pub assignments: Vec<ToolheadAssignment>,
    pub toolheads: Vec<LoadedToolhead>,
    pub head_data_available: bool,
    pub requires_confirmation: bool,
    pub changed_lines: usize,
}

fn material_key(s: &str) -> String {
    let mut key = s
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_uppercase();
    // finish and speed labels do not change the base polymer; fiber blends stay distinct.
    for suffix in [" HIGH SPEED", " SNAPSPEED", " MATTE", " SILK", " MARBLE"] {
        if let Some(base) = key.strip_suffix(suffix) {
            key = base.to_owned();
            break;
        }
    }
    key
}

fn rgb(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().strip_prefix('#').unwrap_or(s.trim());
    if s.len() != 6 || !s.is_ascii() {
        return None;
    }
    Some([
        u8::from_str_radix(s.get(..2)?, 16).ok()?,
        u8::from_str_radix(s.get(2..4)?, 16).ok()?,
        u8::from_str_radix(s.get(4..6)?, 16).ok()?,
    ])
}

fn validate_inputs(
    needs: &[ToolheadNeed],
    heads: &[LoadedToolhead],
    selected: &BTreeMap<u8, u8>,
) -> Result<(), String> {
    if needs.is_empty() || needs.len() > 32 {
        return Err("Provide between one and 32 job filaments".to_owned());
    }
    let mut tools = BTreeSet::new();
    for need in needs {
        let material = material_key(&need.material);
        if need.tool >= 32 || !tools.insert(need.tool) {
            return Err("Job filament tool indices must be unique and between 0 and 31".to_owned());
        }
        if material.is_empty() || material == "NONE" || rgb(&need.color).is_none() {
            return Err(format!(
                "Filament {} needs a known material and six-digit color",
                need.tool + 1
            ));
        }
    }
    let physical: BTreeSet<_> = heads.iter().map(|head| head.tool).collect();
    if !heads.is_empty() && (heads.len() != 4 || physical != BTreeSet::from([0, 1, 2, 3])) {
        return Err("The printer must report all four U1 toolheads".to_owned());
    }
    if selected
        .iter()
        .any(|(tool, head)| !tools.contains(tool) || *head > 3)
    {
        return Err("The selection names an unknown job filament or toolhead".to_owned());
    }
    Ok(())
}

fn color_distance(need: &ToolheadNeed, head: &LoadedToolhead) -> f64 {
    rgb(&need.color)
        .zip(head.color.as_deref().and_then(rgb))
        .map_or(f64::INFINITY, |(left, right)| color::distance(left, right))
}

fn material_matches(need: &ToolheadNeed, head: &LoadedToolhead) -> bool {
    head.material
        .as_deref()
        .is_some_and(|material| material_key(material) == material_key(&need.material))
}

fn proposed_heads(
    needs: &[ToolheadNeed],
    heads: &[LoadedToolhead],
    selected: &BTreeMap<u8, u8>,
) -> BTreeMap<u8, u8> {
    let mut choices = selected.clone();
    let mut occupied: BTreeSet<_> = selected.values().copied().collect();
    let mut ranked = Vec::new();
    for (need_index, need) in needs.iter().enumerate() {
        for (head_index, head) in heads.iter().enumerate().filter(|(_, head)| head.loaded) {
            let distance = color_distance(need, head);
            let bucket = ((distance * 10.0).round() / 10.0).round();
            ranked.push((
                bucket,
                !material_matches(need, head),
                head_index,
                need_index,
                need.tool,
                head.tool,
            ));
        }
    }
    ranked.sort_by(|left, right| {
        left.0
            .total_cmp(&right.0)
            .then(left.1.cmp(&right.1))
            .then(left.2.cmp(&right.2))
            .then(left.3.cmp(&right.3))
    });
    for allow_reuse in [false, true] {
        for &(_, _, _, _, tool, physical) in &ranked {
            if choices.contains_key(&tool) || (!allow_reuse && occupied.contains(&physical)) {
                continue;
            }
            choices.insert(tool, physical);
            occupied.insert(physical);
        }
    }
    choices
}
fn assignment(
    need: &ToolheadNeed,
    heads: &[LoadedToolhead],
    chosen: Option<u8>,
    explicit: bool,
) -> ToolheadAssignment {
    let head = chosen.and_then(|tool| heads.iter().find(|head| head.tool == tool));
    let color_mismatch = head.is_none_or(|head| color_distance(need, head) > 2.0);
    let material_mismatch = head.is_none_or(|head| !material_matches(need, head));
    let empty = !heads.is_empty() && head.is_none_or(|head| !head.loaded);
    let mismatch = color_mismatch || material_mismatch || empty;
    let status = if chosen.is_none() {
        ToolheadMatch::Unavailable
    } else if explicit {
        ToolheadMatch::Selected
    } else if mismatch {
        ToolheadMatch::ChoiceRequired
    } else {
        ToolheadMatch::Match
    };
    let mut reasons = Vec::new();
    if heads.is_empty() {
        reasons.push("Spool info unavailable".to_owned());
    } else {
        if empty {
            reasons.push("The selected toolhead is empty".to_owned());
        }
        if color_mismatch {
            reasons.push("Color differs from the print filament".to_owned());
        }
        if material_mismatch {
            reasons.push(format!("Material differs from {}", need.material));
        }
    }
    if reasons.is_empty() {
        reasons.push("Material and color match".to_owned());
    }
    ToolheadAssignment {
        tool: need.tool,
        physical_tool: chosen,
        alternatives: vec![0, 1, 2, 3],
        status,
        reason: reasons.join("; "),
        color_mismatch,
        material_mismatch,
        empty,
    }
}

/// Suggest choices or validate explicit selections. This never changes a printer or file.
pub fn plan_toolheads(
    needs: &[ToolheadNeed],
    heads: &[LoadedToolhead],
    selected: &BTreeMap<u8, u8>,
) -> Result<ToolheadPlan, String> {
    validate_inputs(needs, heads, selected)?;
    let proposed = proposed_heads(needs, heads, selected);
    let assignments: Vec<_> = needs
        .iter()
        .map(|need| {
            let explicit = selected.get(&need.tool).copied();
            let chosen = proposed.get(&need.tool).copied();
            assignment(need, heads, chosen, explicit.is_some())
        })
        .collect();
    Ok(ToolheadPlan {
        ready: assignments
            .iter()
            .all(|a| matches!(a.status, ToolheadMatch::Match | ToolheadMatch::Selected)),
        requires_confirmation: needs.len() > 1
            || assignments
                .iter()
                .any(|a| a.color_mismatch || a.material_mismatch || a.empty),
        head_data_available: !heads.is_empty(),
        changed_lines: 0,
        assignments,
        toolheads: heads.to_vec(),
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    fn heads() -> Vec<LoadedToolhead> {
        ["#ff0000", "#00ff00", "#0000ff", "#000000"]
            .into_iter()
            .enumerate()
            .map(|(tool, color)| LoadedToolhead {
                tool: u8::try_from(tool).unwrap(),
                loaded: true,
                material: Some("PLA".to_owned()),
                color: Some(color.to_owned()),
            })
            .collect()
    }
    fn need(tool: u8, material: &str, color: &str) -> ToolheadNeed {
        ToolheadNeed {
            tool,
            material: material.to_owned(),
            color: color.to_owned(),
        }
    }

    fn file(text: &str) -> crate::JobFile {
        crate::JobFile {
            name: "job.gcode".to_owned(),
            kind: crate::JobKind::Gcode,
            data: text.as_bytes().to_vec(),
            sha256: crate::types::hex(&Sha256::digest(text.as_bytes())),
        }
    }

    #[test]
    fn owner_color_match_precedes_material_match() {
        let mut loaded = heads();
        loaded[0].material = Some("PETG".into());
        let plan = plan_toolheads(&[need(0, "PLA", "ff0000")], &loaded, &BTreeMap::new()).unwrap();
        assert_eq!(plan.assignments[0].physical_tool, Some(0));
        assert_eq!(plan.assignments[0].status, ToolheadMatch::ChoiceRequired);
    }

    #[test]
    fn owner_global_proposals_reserve_the_closest_spool_for_later_filaments() {
        let needs = [need(0, "PLA", "00fa00"), need(1, "PLA", "00ff00")];
        let plan = plan_toolheads(&needs, &heads(), &BTreeMap::new()).unwrap();
        assert_eq!(plan.assignments[1].physical_tool, Some(1));
        assert_ne!(plan.assignments[0].physical_tool, Some(1));
        let explicit = plan_toolheads(&needs, &heads(), &BTreeMap::from([(0, 1)])).unwrap();
        assert_eq!(explicit.assignments[0].physical_tool, Some(1));
        assert_ne!(explicit.assignments[1].physical_tool, Some(1));
    }

    #[test]
    fn owner_proposals_use_spares_before_reusing_a_head() {
        let needs = [need(0, "PLA", "ff0000"), need(1, "PLA", "ff0000")];
        let plan = plan_toolheads(&needs, &heads(), &BTreeMap::new()).unwrap();
        assert_ne!(
            plan.assignments[0].physical_tool,
            plan.assignments[1].physical_tool
        );
    }

    #[test]
    fn owner_perceptually_matching_color_counts_as_exact() {
        let plan = plan_toolheads(&[need(0, "PLA", "fe0000")], &heads(), &BTreeMap::new()).unwrap();
        assert_eq!(plan.assignments[0].physical_tool, Some(0));
        assert_eq!(plan.assignments[0].status, ToolheadMatch::Match);
    }

    #[test]
    fn owner_no_spool_data_allows_manual_tool_choices() {
        let needs = [need(0, "PLA", "ff0000"), need(1, "PLA", "00ff00")];
        let plan = plan_toolheads(&needs, &[], &BTreeMap::from([(0, 3), (1, 2)])).unwrap();
        assert!(plan.ready);
        assert_eq!(plan.assignments[0].physical_tool, Some(3));
    }

    #[test]
    fn owner_m116_tool_reference_changes_only_in_the_send_copy() {
        let source = file("T0\nM116 T0 ; M116 T0 stays a comment\n");
        let original = source.data.clone();
        let (prepared, plan) = prepare_toolhead_file(
            source.clone(),
            &[need(0, "PLA", "ff0000")],
            &heads(),
            &BTreeMap::from([(0, 3)]),
        )
        .unwrap();
        assert_eq!(source.data, original);
        assert_eq!(plan.changed_lines, 2);
        assert!(
            std::str::from_utf8(&prepared.data)
                .unwrap()
                .ends_with("T3\nM116 T3 ; M116 T0 stays a comment\n")
        );
    }

    #[test]
    fn preparation_swaps_all_job_references_and_preserves_physical_setup_and_comments() {
        let text = "M104 T0 S220\r\nM104 S0 T0 A0\r\nT0 ; T1 stays a comment\r\nG1 X10 E1\r\nT1\r\nM109 T1 S225\r\nSM_PRINT_PREEXTRUDE_FILAMENT INDEX=1\r\nSET_PRESSURE_ADVANCE EXTRUDER=extruder1 ADVANCE=0.02\r\nSM_PRINT_AUTO_FEED EXTRUDER=0\r\n";
        let needs = [need(0, "PLA", "ff0000"), need(1, "PLA", "00ff00")];
        let (prepared, _) =
            prepare_toolhead_file(file(text), &needs, &heads(), &BTreeMap::from([(0, 1), (1, 0)])).unwrap();
        let result = std::str::from_utf8(&prepared.data).unwrap();
        assert!(result.ends_with("M104 T1 S220\r\nM104 S0 T0 A0\r\nT1 ; T1 stays a comment\r\nG1 X10 E1\r\nT0\r\nM109 T0 S225\r\nSM_PRINT_PREEXTRUDE_FILAMENT INDEX=0\r\nSET_PRESSURE_ADVANCE EXTRUDER=extruder ADVANCE=0.02\r\nSM_PRINT_AUTO_FEED EXTRUDER=0\r\n"));
        assert_eq!(
            prepared.sha256,
            crate::types::hex(&Sha256::digest(&prepared.data))
        );
        let proof = prepared_map(&prepared.data).unwrap().unwrap();
        assert_eq!(proof.selected, BTreeMap::from([(0, 1), (1, 0)]));
        assert!(prepare_toolhead_file(prepared, &needs, &heads(), &proof.selected).is_err());
    }

    #[test]
    fn prepared_choices_detect_changed_spools_but_ignore_unused_heads() {
        let needs = [need(0, "PLA", "ff0000")];
        let (output, _) =
            prepare_toolhead_file(file("T0\n"), &needs, &heads(), &BTreeMap::from([(0, 1)])).unwrap();
        let proof = prepared_map(&output.data).unwrap().unwrap();
        let mut loaded = heads();
        assert!(proof.matches_loaded(&loaded));
        loaded[3].color = Some("#ffffff".into());
        assert!(proof.matches_loaded(&loaded));
        loaded[1].color = Some("#ffffff".into());
        assert!(!proof.matches_loaded(&loaded));
        loaded[1] = heads()[1].clone();
        loaded[1].material = Some("PETG".into());
        assert!(!proof.matches_loaded(&loaded));
    }

    #[test]
    fn stock_u1_startup_can_map_all_four_tools_without_changing_physical_calibration() {
        let source = include_str!("../tests/fixtures/u1-toolhead-startup.gcode");
        let needs = (0..4).map(|tool| need(tool, "PLA", "ff0000")).collect::<Vec<_>>();
        let selected = BTreeMap::from([(0, 3), (1, 2), (2, 1), (3, 0)]);
        let (output, _) = prepare_toolhead_file(file(source), &needs, &heads(), &selected).unwrap();
        let text = std::str::from_utf8(&output.data).unwrap();
        assert!(text.contains("M104 T3 S140"));
        assert!(text.contains("SM_PRINT_EXTRUDER_PREHEAT EXTRUDER=1 TEMP=140"));
        assert!(text.contains("SM_PRINT_AUTO_FEED EXTRUDER=0"));
        assert!(text.contains("M104 S0 T0 A0"));
        assert!(text.contains("SET_PRESSURE_ADVANCE ADVANCE=0.02 EXTRUDER=extruder2"));
        assert_eq!(prepared_map(&output.data).unwrap().unwrap().selected, selected);
    }

    #[test]
    fn preparation_refuses_unreviewed_partial_or_ambiguous_files() {
        let needs = [need(0, "PLA", "ff0000")];
        let selected = BTreeMap::from([(0, 1)]);
        for text in [
            "T0\nT1\nG1 X1 E1\n",
            "T0\nCUSTOM TOOL=0\n",
            "T0\nM104S220T0\n",
            "T0\nSET_PRINT_EXTRUDER_MAP CONFIG_EXTRUDER=0 MAP_EXTRUDER=1\n",
            "T0\nset_print_extruder_map CONFIG_EXTRUDER=0 MAP_EXTRUDER=1\n",
            "T0\nset_print_used_extruders EXTRUDERS=1\n",
            "T0\nreset_print_task_config\n",
            "T0\nload_print_task_config\n",
            "T0\nset_print_task_parameters\n",
            "T0\nM104 S220T0\n",
            "t0\n",
            "T0\nM104 t0 S220\n",
            "T0\nSM_PRINT_PREEXTRUDE_FILAMENT index=0\n",
            "T0\nSM_PRINT_PREEXTRUDE_FILAMENT InDeX=0\n",
            "T0 a0\n",
            "T0 A00\n",
            "T0 A0 A1\n",
            "T0\nSET_PRESSURE_ADVANCE ExTrUdEr=extruder ADVANCE=0.02\n",
            "T0\nCUSTOM T0\n",
            "T0\nM104 T{tool}\n",
        ] {
            assert!(
                prepare_toolhead_file(file(text), &needs, &heads(), &selected).is_err(),
                "{text}"
            );
        }
        assert!(prepare_toolhead_file(file("T0\n"), &needs, &heads(), &BTreeMap::new()).is_err());
        let mut wrong = file("T0\n");
        wrong.sha256 = "0".repeat(64);
        assert!(prepare_toolhead_file(wrong, &needs, &heads(), &selected).is_err());
    }
    #[test]
    fn offline_remap_moves_each_preextrude_index_with_its_tool_and_keeps_comments() {
        let source = include_str!("../tests/fixtures/u1-four-filament.gcode");
        let map = BTreeMap::from([(0, 2), (1, 3), (2, 0), (3, 1)]);
        let out = remap_gcode(source.as_bytes(), &map).unwrap();
        let text = std::str::from_utf8(&out.data).unwrap();
        assert!(!text.contains(MAP_HEADER));
        assert_eq!(out.sha256, crate::types::hex(&Sha256::digest(&out.data)));
        assert_eq!(
            out.source_sha256,
            crate::types::hex(&Sha256::digest(source.as_bytes()))
        );
        assert_eq!(out.used, BTreeSet::from([0, 1, 2, 3]));
        let mut tool = None;
        let mut preextrude = 0;
        for (old, new) in source.lines().zip(text.lines()) {
            assert_eq!(old.split_once(';').map(|c| c.1), new.split_once(';').map(|c| c.1));
            let words: Vec<_> = new.split(';').next().unwrap().split_whitespace().collect();
            match words.as_slice() {
                [t] if t.starts_with('T') => tool = t[1..].parse::<u8>().ok(),
                ["SM_PRINT_PREEXTRUDE_FILAMENT", index] => {
                    assert_eq!(
                        index.strip_prefix("INDEX=").unwrap().parse::<u8>().ok(),
                        tool,
                        "{new}"
                    );
                    preextrude += 1;
                }
                _ => {}
            }
        }
        assert!(preextrude >= 3);
        assert_eq!(out.counts.preextrude_indexes, preextrude);
        assert!(out.counts.tool_changes >= 4 && out.counts.temperatures >= 4);
        assert_eq!(out.counts.extruder_names, 0);
        // The physical setup at the start stays as sliced.
        assert!(text.contains("M104 S0 T0 A0\nM104 S0 T1 A0\n"));
        assert!(text.contains("SM_PRINT_AUTO_FEED EXTRUDER=0\n"));

        let same = remap_gcode(
            source.as_bytes(),
            &BTreeMap::from([(0, 0), (1, 1), (2, 2), (3, 3)]),
        )
        .unwrap();
        assert_eq!(same.data, source.as_bytes());
        assert_eq!(same.counts, RemapCounts::default());
        assert_eq!(same.sha256, same.source_sha256);
    }

    #[test]
    fn offline_remap_refuses_what_a_prepared_send_refuses() {
        let selected = BTreeMap::from([(0, 1)]);
        for (text, line) in [
            ("T0\nT1\nG1 X1 E1\n", 2),
            ("T0\nCUSTOM TOOL=0\n", 2),
            ("T0\nM104S220T0\n", 2),
            ("T0\nSET_PRINT_EXTRUDER_MAP CONFIG_EXTRUDER=0 MAP_EXTRUDER=1\n", 2),
            ("T0\nset_print_used_extruders EXTRUDERS=1\n", 2),
            ("T0\nM104 S220T0\n", 2),
            ("t0\n", 1),
            ("T0\nSM_PRINT_PREEXTRUDE_FILAMENT InDeX=0\n", 2),
            ("T0 A00\n", 1),
            ("T0 A0 A1\n", 1),
            ("T0\nCUSTOM T0\n", 2),
            ("T0\nM104 T{tool}\n", 2),
        ] {
            let refusal = remap_gcode(text.as_bytes(), &selected).unwrap_err();
            assert_eq!(refusal.line, Some(line), "{text}");
            let prepared =
                prepare_toolhead_file(file(text), &[need(0, "PLA", "ff0000")], &heads(), &selected);
            assert_eq!(prepared.unwrap_err(), refusal.to_string(), "{text}");
        }
        for (data, map) in [
            (&b"T0\n"[..], BTreeMap::new()),
            (b"T0\n", BTreeMap::from([(0, 4)])),
            (b"T0\n", BTreeMap::from([(32, 0)])),
            (b"T0 \xff\n", BTreeMap::from([(0, 1)])),
            (b"; slicerx_toolhead_map = {}\nT0\n", BTreeMap::from([(0, 1)])),
        ] {
            assert_eq!(remap_gcode(data, &map).unwrap_err().line, None);
        }
    }

    #[test]
    fn a_tool_selected_for_the_bed_check_but_never_printed_stays_as_written() {
        // A real U1 slice of two boxes in filaments 2 and 4; filament 1 prints 0 g, and the bed check heats and
        // selects T0 the way a start G-code with a fixed T0 writes it.
        let source = include_str!("../tests/fixtures/u1-skip-filament-1.gcode");
        let map = BTreeMap::from([(1, 0), (3, 2)]);
        let out = remap_gcode(source.as_bytes(), &map).unwrap();
        let text = std::str::from_utf8(&out.data).unwrap();
        assert_eq!(out.used, BTreeSet::from([0, 1, 3]));
        assert_eq!(out.passed_through, BTreeSet::from([0]));
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines[117], "M104 T0 S140");
        assert_eq!(lines[122], "T0");
        let mut tool = None;
        let mut preextrude = 0;
        for (old, new) in source.lines().zip(text.lines()).skip(123) {
            let old_words: Vec<_> = old.split(';').next().unwrap().split_whitespace().collect();
            let new_words: Vec<_> = new.split(';').next().unwrap().split_whitespace().collect();
            match (old_words.as_slice(), new_words.as_slice()) {
                ([o], [n]) if o.starts_with('T') && o[1..].bytes().all(|b| b.is_ascii_digit()) => {
                    let to = map[&o[1..].parse::<u8>().unwrap()];
                    assert_eq!(*n, format!("T{to}"), "{old}");
                    tool = Some(to);
                }
                (_, ["SM_PRINT_PREEXTRUDE_FILAMENT", index]) => {
                    assert_eq!(index.strip_prefix("INDEX=").unwrap().parse::<u8>().ok(), tool);
                    preextrude += 1;
                }
                _ => {}
            }
        }
        assert_eq!(preextrude, 2);
        assert_eq!(out.counts.preextrude_indexes, 2);
        // The physical setup at the start stays as sliced.
        assert!(text.contains("M104 S0 T0 A0\nM104 S0 T1 A0\n"));
        // Only lines naming a printing tool change: the bed check, auto feed and flow calibration stay as written.
        for (old, new) in source.lines().zip(text.lines()) {
            let code = old.split(';').next().unwrap();
            let printing = code
                .split_whitespace()
                .any(|w| ["T1", "T3", "INDEX=1", "INDEX=3"].contains(&w));
            if !printing {
                assert_eq!(old, new);
            }
        }

        // Filling the tools it leaves out with themselves, a workaround for older builds, writes the same file.
        let filled = remap_gcode(
            source.as_bytes(),
            &BTreeMap::from([(0, 0), (1, 0), (2, 2), (3, 2)]),
        )
        .unwrap();
        assert_eq!(filled.data, out.data);
        assert!(filled.passed_through.is_empty());

        // A prepared send takes the same file with the two filaments it prints as the job's.
        let needs = [need(1, "PLA", "00ff00"), need(3, "PLA", "ffff00")];
        let (prepared, _) = prepare_toolhead_file(file(source), &needs, &heads(), &map).unwrap();
        assert!(prepared.data.ends_with(&out.data));

        // A tool that prints is still held to the map: filament 2 left out is refused where the file first names it.
        let refusal = remap_gcode(source.as_bytes(), &BTreeMap::from([(3, 2)])).unwrap_err();
        assert_eq!(refusal.reason, "Tool 1 has no selected loaded toolhead");
        assert_eq!(
            lines[refusal.line.unwrap() - 1].split_whitespace().next(),
            Some("M104")
        );
    }

    #[test]
    fn klipper_heater_names_move_with_their_tool() {
        let map = BTreeMap::from([(0, 2), (1, 0)]);
        let source = "T0\nSET_HEATER_TEMPERATURE HEATER=extruder1 TARGET=220\n\
                      TEMPERATURE_WAIT SENSOR=extruder MINIMUM=215\n\
                      SET_HEATER_TEMPERATURE HEATER=heater_bed TARGET=60\n\
                      SET_HEATER_TEMPERATURE HEATER=extruder3 TARGET=0\nG1 X1 E1\nT1\nG1 X2 E1\n";
        let out = remap_gcode(source.as_bytes(), &map).unwrap();
        assert_eq!(
            std::str::from_utf8(&out.data).unwrap(),
            "T2\nSET_HEATER_TEMPERATURE HEATER=extruder TARGET=220\n\
             TEMPERATURE_WAIT SENSOR=extruder2 MINIMUM=215\n\
             SET_HEATER_TEMPERATURE HEATER=heater_bed TARGET=60\n\
             SET_HEATER_TEMPERATURE HEATER=extruder3 TARGET=0\nG1 X1 E1\nT0\nG1 X2 E1\n"
        );
        assert_eq!(out.counts.temperatures, 2);
        // A tool that prints is held to the map here too, and a name in lowercase is refused like the others.
        for text in [
            "T0\nSET_HEATER_TEMPERATURE HEATER=extruder3 TARGET=220\nG1 X1 E1\nT3\nG1 X2 E1\n",
            "T0\nSET_HEATER_TEMPERATURE heater=extruder1 TARGET=220\n",
        ] {
            assert_eq!(
                remap_gcode(text.as_bytes(), &map).unwrap_err().line,
                Some(2),
                "{text}"
            );
        }
    }

    #[test]
    fn only_tools_that_push_filament_must_be_mapped() {
        let map = BTreeMap::from([(0, 1)]);
        for (text, passed) in [
            ("T0\nG1 X1 E1\nT1\nG1 X2\n", &[1][..]),
            ("T1\nM104 T1 S140\nT0\nG1 X1 E1\n", &[1]),
            ("M83\nT0\nG1 X1 E1\nT2\nG1 E-0.8\n", &[2]),
            ("M82\nT1\nG92 E5\nG1 X1 E5\nT0\nG1 X1 E6\n", &[1]),
            ("M83\nT0\nG1 X1 E1\nT3 A0\nG1 X2 E1\nT3\n", &[3]),
        ] {
            let out = remap_gcode(text.as_bytes(), &map).unwrap();
            assert_eq!(out.passed_through, passed.iter().copied().collect(), "{text}");
        }
        // Every form that names a tool stays as written for one that never prints, not only a bare T line.
        let setup = "M104 T2 S140\nM109 T2 S140\nM116 T2\nM900 T2 K0.02\nT2\n\
                     SM_PRINT_AUTO_FEED EXTRUDER=2\nSET_PRESSURE_ADVANCE EXTRUDER=extruder2 ADVANCE=0.02\n";
        let text = format!("{setup}T0\nG1 X1 E1\n");
        let out = remap_gcode(text.as_bytes(), &map).unwrap();
        assert_eq!(out.passed_through, BTreeSet::from([2]));
        assert_eq!(
            std::str::from_utf8(&out.data).unwrap(),
            format!("{setup}T1\nG1 X1 E1\n")
        );
        assert_eq!(out.counts.changed_lines, 1);
        for (text, line) in [
            ("T0\nG1 X1 E1\nT1\nG1 X2 E1\n", 3),
            ("M83\nT0\nT1\nG1 E0.8\n", 3),
            ("M82\nT0\nT1\nG92 E5\nG1 X1 E5.1\n", 3),
            ("T0\nSM_PRINT_PREEXTRUDE_FILAMENT INDEX=2\n", 2),
            ("T0\nSM_PRINT_FLOW_CALIBRATE INDEX=2\n", 2),
            // Past the U1's four toolheads a selection is refused even when it never prints.
            ("T0\nT5\n", 2),
        ] {
            assert_eq!(
                remap_gcode(text.as_bytes(), &map).unwrap_err().line,
                Some(line),
                "{text}"
            );
        }
    }

    #[test]
    fn proposes_swapped_colors_without_changing_slot_numbers() {
        let plan = plan_toolheads(
            &[need(0, "PLA", "#00FF00"), need(1, "PLA", "ff0000")],
            &heads(),
            &BTreeMap::new(),
        )
        .unwrap();
        assert!(plan.ready);
        assert_eq!(
            plan.assignments
                .iter()
                .map(|a| a.physical_tool)
                .collect::<Vec<_>>(),
            [Some(1), Some(0)]
        );
    }
    #[test]
    fn differing_colors_and_materials_require_review_but_allow_explicit_choices() {
        let needs = [need(7, "PLA", "#ffffff")];
        let plan = plan_toolheads(&needs, &heads(), &BTreeMap::new()).unwrap();
        assert!(!plan.ready);
        assert_eq!(plan.assignments[0].status, ToolheadMatch::ChoiceRequired);
        assert!(
            plan_toolheads(&needs, &heads(), &BTreeMap::from([(7, 2)]))
                .unwrap()
                .ready
        );
        let selected =
            plan_toolheads(&[need(7, "PETG", "ffffff")], &heads(), &BTreeMap::from([(7, 2)])).unwrap();
        assert!(selected.ready);
        assert!(selected.requires_confirmation);
        assert!(selected.assignments[0].material_mismatch);
    }
    #[test]
    fn unknown_empty_and_composite_materials_do_not_match_plain_pla() {
        let mut slots = heads();
        slots[0].material = None;
        slots[1].loaded = false;
        slots[2].material = Some("PLA-CF".to_owned());
        slots[3].material = Some("PETG".to_owned());
        let plan = plan_toolheads(&[need(0, "PLA", "ff0000")], &slots, &BTreeMap::new()).unwrap();
        assert!(!plan.ready);
        assert!(plan.assignments[0].material_mismatch);
        assert_eq!(plan.assignments[0].alternatives, [0, 1, 2, 3]);
    }
    #[test]
    fn duplicate_matches_are_deterministic_and_invalid_input_is_refused() {
        let mut slots = heads();
        slots[1].color = Some("#ff0000".to_owned());
        assert!(
            plan_toolheads(&[need(0, "PLA", "ff0000")], &slots, &BTreeMap::new())
                .unwrap()
                .ready
        );
        assert!(plan_toolheads(&[need(0, "PLA", "red")], &slots, &BTreeMap::new()).is_err());
        assert!(
            plan_toolheads(
                &[need(0, "PLA", "ff0000"), need(0, "PLA", "ff0000")],
                &slots,
                &BTreeMap::new()
            )
            .is_err()
        );
        assert!(plan_toolheads(&[need(0, "PLA", "ff0000")], &slots[..3], &BTreeMap::new()).is_err());
    }
}
