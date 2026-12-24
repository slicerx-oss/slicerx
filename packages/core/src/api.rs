// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! The embedding API: the only part of `sx-core` covered by semver
//! (`packages/core/CHANGELOG.md`). Everything else is internal.
//!
//! Two ways in:
//!
//! - Typed: [`load_mesh`], then [`slice`] or [`slice_range`] on a [`Plate`],
//!   then [`emit_gcode`] and [`preview_buffers`].
//! - JSON: a [`SliceRequest`] (the `SliceRequest` shape from
//!   `packages/contracts/src/slice.ts`) through [`run_request`], which returns
//!   a [`SliceReport`] (the contract's `SliceResult` plus `schemaVersion`) and
//!   the G-code and SXPV bytes. The `sx` CLI, `sx-ffi` and `sx-wasm` all use
//!   this path.
//!
//! ```no_run
//! # fn main() -> sx_core::api::Result<()> {
//! use sx_core::api;
//! let mesh = std::sync::Arc::new(api::load_mesh(&std::fs::read("part.stl")?, "part.stl")?);
//! let req: api::SliceRequest = serde_json::from_str(
//!     r#"{"plate":{"objects":[{"mesh":"part"}]},"config":{"layer_height":0.2}}"#,
//! ).map_err(|e| api::Error::Config { key: "(request)", reason: e.to_string() })?;
//! let run = api::run_request(&req, &|_id: &str| Ok(mesh.clone()))?;
//! println!("{} layers, {} bytes of G-code", run.report.layer_count, run.gcode.len());
//! # Ok(()) }
//! ```

use crate::platform::Timer;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

pub use crate::config::{GcodeFlavor, InfillPattern, PrintConfig};
pub use crate::error::{Error, Result};
pub use crate::gcode::{EmitOptions, GcodeStats, emit_gcode, emit_gcode_with};
pub use crate::mesh::{Mesh, MeshPart, Placement};
pub use crate::nozzles::{auto_map_refusal, tower_one_height};
pub use crate::output::{
    Feature, LayerPaths, PathInfo, SliceOutput, SliceWarning, Stage, StageMicros, WarningCode,
};
pub use crate::plate::{Bed, Plate, PlateObject};
pub use crate::preview::{preview_buffers, stitch as stitch_preview};
pub use crate::project_split::{ProjectFiles, ProjectPlate, SplitProjects, split_projects};
pub use crate::session::{HeightRange, SliceSession};
pub use crate::session_key::{SESSION_FREE_KEYS, SHELL_FREE_KEYS, session_key};
pub use crate::threemf::{ProjectMetadata, metadata as project_metadata};
pub use crate::validate::{GcodeReport, validate_gcode};
pub use crate::{Cancellable, NoProgress, Progress, SliceEngine, SliceOptions, SxEngine, slice, slice_range};

/// Version of the request and result JSON. Readers reject versions they do not know.
pub const SCHEMA_VERSION: u32 = 1;

/// Loads a model (STL, the benchmark JSON, or the raw parts format), picking
/// the format from the file name and the bytes.
pub fn load_mesh(bytes: &[u8], file_name: &str) -> Result<Mesh> {
    Mesh::load(bytes, file_name)
}

/// Each plate of a 3MF project as its own mesh, `(plate number, mesh)`.
/// Bambu and Orca projects list plates in their metadata; a plain 3MF is one
/// plate. [`load_mesh`] returns the first plate.
pub fn load_3mf_plates(bytes: &[u8], file_name: &str) -> Result<Vec<(u32, Mesh)>> {
    crate::threemf::load_plates(bytes, file_name)
}

/// The memory available to the slices of this process, bytes, as the host reads it (`None`: unknown). Give it before the
/// first slice; without it the engine reads the system's own figure where it can (Linux, macOS). The guards that keep a
/// big slice within a share of it read it ([`crate::paint`]'s painted-layer grids).
pub fn set_available_memory(bytes: Option<u64>) {
    crate::memory::set_available(bytes);
}

/// Every plate of a 3MF project with each build item as a mesh of its own, named after its object.
pub fn load_3mf_plate_objects(bytes: &[u8], file_name: &str) -> Result<Vec<(u32, Vec<Mesh>)>> {
    crate::threemf::load_plate_objects(bytes, file_name)
}

/// The build items of plate `plate` of a 3MF project (its first plate when `None`) and that plate's number, `None`
/// when the file has no such plate. Each printable build item is a mesh of its own, with its parts, cuts, modifiers and
/// support volumes, named after its object (`Object_<n>`, the item's place in the build, for an object without a
/// name): one object of the plate, so one label in the G-code and one body for the collision check. Two items of one
/// object are two meshes of the same parts in the object's space, each with its item's transform as its placement
/// ([`Mesh::placement`]), which the plate object takes. `sx slice <file.3mf>` makes its plate of them
/// ([`Plate::items_on`]), and a request's 3MF without a transform becomes one object per item, placed by
/// [`crate::plate::items_transforms`], both as [`load_3mf_placement`] says.
pub fn load_3mf_items(bytes: &[u8], file_name: &str, plate: Option<u32>) -> Result<Option<(u32, Vec<Mesh>)>> {
    crate::threemf::load_plate_items(bytes, file_name, plate)
}

/// Where the build items of plate `plate` of a 3MF go on the bed, as the app places them: a slicer's project (it carries
/// its print settings) keeps them where the file puts them, moved from the plate's place in the project to the bed; any
/// other 3MF has them centered as one group. `layout` is the bed's width and depth, for a project that names no
/// printable area.
pub fn load_3mf_placement(
    bytes: &[u8],
    file_name: &str,
    plate: u32,
    layout: [f32; 2],
) -> Result<crate::plate::ItemsPlacement> {
    crate::threemf::plate_placement(bytes, file_name, plate, layout)
}

/// Which entry of a project's per-plate lists (`wipe_tower_x`, `wipe_tower_y`) belongs to plate `plate` of a 3MF, from
/// 0, as Bambu Studio and Orca keep one tower spot per plate: the plate's place in the file, when the file numbers its
/// plates 1, 2, 3 and so on in its order (or names none and `plate` is 1). `None` when the numbering leaves it open.
pub fn load_3mf_plate_index(bytes: &[u8], file_name: &str, plate: u32) -> Result<Option<usize>> {
    crate::threemf::plate_list_index(bytes, file_name, plate)
}

/// The plate type plate `plate` of a 3MF project names for itself in `Metadata/model_settings.config`, as
/// the engine names it in `curr_bed_type` (one of the plate table's names, in any letter case). `None` when the plate
/// names none, names "Default Plate" (the project's or the printer's plate then counts), or names a plate type the
/// engine does not know.
pub fn load_3mf_plate_bed_type(bytes: &[u8], file_name: &str, plate: u32) -> Result<Option<String>> {
    let own = crate::threemf::plate_bed_type(bytes, file_name, plate)?;
    Ok(own.and_then(|v| {
        crate::preflight::PLATES
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(&v))
            .map(|(name, _)| (*name).to_owned())
    }))
}

/// What a project's prime tower spot came to for one of its plates ([`keep_plate_tower`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlateTower {
    /// The settings do not set both `wipe_tower_x` and `wipe_tower_y`.
    Unset,
    /// The plate's own spot, one number each.
    Kept,
    /// The settings hold one spot per plate, but which one is this plate's is not certain: left as they are.
    Unsure,
}

/// A project's prime tower spot for one of its plates, kept as the app keeps an opened project's: `wipe_tower_x` and
/// `wipe_tower_y` (one entry per plate in a project, or one number) become the plate's own entry, entry `index`
/// ([`load_3mf_plate_index`]). With `keep`, `prime_tower_auto_position` then goes off so the tower stands there, unless
/// the settings set it themselves (`auto_set`). An unsure spot changes nothing: the engine places the tower, as it does
/// for a project without a spot.
pub fn keep_plate_tower(
    settings: &mut serde_json::Map<String, serde_json::Value>,
    index: Option<usize>,
    keep: bool,
    auto_set: bool,
) -> PlateTower {
    const KEYS: [&str; 2] = ["wipe_tower_x", "wipe_tower_y"];
    let picked = KEYS.map(|k| match settings.get(k) {
        Some(serde_json::Value::Array(a)) => index.and_then(|i| a.get(i)).cloned(),
        other => other.cloned(),
    });
    if KEYS.iter().any(|k| !settings.contains_key(*k)) {
        return PlateTower::Unset;
    }
    let [Some(x), Some(y)] = picked else {
        return PlateTower::Unsure;
    };
    settings.insert(KEYS[0].to_owned(), x);
    settings.insert(KEYS[1].to_owned(), y);
    if keep && !auto_set {
        settings.insert(
            "prime_tower_auto_position".to_owned(),
            serde_json::Value::Bool(false),
        );
    }
    PlateTower::Kept
}

/// A plate's number and its build items, as [`load_3mf_items`] gives them.
pub type PlateItems = (u32, Vec<Mesh>);

/// [`load_3mf_items`], and how many plates of the project have something to print (read in the same pass), so a
/// caller that slices the first plate by default can say the project has more.
pub fn load_3mf_items_counted(
    bytes: &[u8],
    file_name: &str,
    plate: Option<u32>,
) -> Result<(Option<PlateItems>, usize)> {
    crate::threemf::load_plate_items_counted(bytes, file_name, plate)
}

/// True when [`load_mesh`] reads the file as a 3MF project (by its name, or a ZIP of another name), whose build items
/// [`load_3mf_items`] gives.
pub fn is_3mf(bytes: &[u8], file_name: &str) -> bool {
    Mesh::is_3mf(bytes, file_name)
}

/// The pause, color change and custom G-code marks a project file sets on plate `plate` (1-based), as the
/// `layerGcode` option takes them. Empty when the file has none.
pub fn load_3mf_layer_gcode(bytes: &[u8], plate: u32) -> Vec<LayerGcodeSpec> {
    crate::threemf::project_layer_marks(bytes, plate)
}

/// What a project file sets on the layers of plate `plate` (1-based): its pause, color change and custom G-code marks
/// ([`load_3mf_layer_gcode`]), its tool changes by height, as the `toolChanges` option takes them, and a
/// [`WarningCode::ToolChangeSkipped`] note for each tool change the project keeps for a plate of several filaments,
/// which does not apply.
pub fn load_3mf_marks(bytes: &[u8], plate: u32) -> ProjectMarks {
    crate::threemf::project_marks(bytes, plate)
}

/// What [`load_3mf_marks`] reads.
#[derive(Debug, Clone, Default)]
pub struct ProjectMarks {
    /// The pause, color change and custom G-code marks, as `layerGcode` takes them.
    pub gcode: Vec<LayerGcodeSpec>,
    /// The tool changes, as `toolChanges` takes them.
    pub tool_changes: Vec<ToolChangeSpec>,
    /// A note for each tool change left out.
    pub skipped: Vec<SliceWarning>,
}

/// The note for a tool change that does not apply, and why.
pub(crate) fn tool_change_skipped(c: &ToolChangeSpec, why: &str) -> SliceWarning {
    let at = match (c.z_mm, c.layer) {
        (Some(z), _) => format!(" at {} mm", (z * 1000.0).round() / 1000.0),
        (None, Some(l)) => format!(" on layer {}", u64::from(l) + 1),
        (None, None) => String::new(),
    };
    SliceWarning {
        code: WarningCode::ToolChangeSkipped,
        message: format!("Tool change{at} to filament {} skipped: {why}.", c.filament),
        layer: None,
    }
}

/// The plate printed with the tool changes `changes` (a project's tool changes by height, or a request's
/// `toolChanges`): from the first layer whose top reaches a change's height, every object prints in the change's
/// filament instead of the one below, as a normal tool change with the printer's change G-code and, with the prime
/// tower on, a tower up to the last change. A change applies only where the plate prints one filament, by layer;
/// otherwise, and for a change above the top of the print, the slice goes on without it and says so with a
/// [`WarningCode::ToolChangeSkipped`] note. A change to the filament already printing changes nothing. Several
/// apply in height order, and of several on one layer the last one stays.
///
/// `session` is the plate without them, and `rebuild` builds it again with height ranges added (the changes become
/// the per-feature filaments of every feature from their layers up).
///
/// # Errors
/// [`Error::Config`] for a change without exactly one of a layer and a height, with a negative height, or with a
/// filament outside 1 to 64; else what `rebuild` gives.
pub fn with_tool_changes(
    mut session: SliceSession,
    config: &PrintConfig,
    changes: &[ToolChangeSpec],
    rebuild: impl FnOnce(&[HeightRange]) -> Result<SliceSession>,
) -> Result<SliceSession> {
    let bad = |i: usize, reason: &str| Error::Config {
        key: "options.toolChanges",
        reason: format!("entry {i} {reason}"),
    };
    let tops = session.layer_tops();
    // (layer, filament) by layer, the last change of a layer kept.
    let mut at: BTreeMap<u32, (u8, usize)> = BTreeMap::new();
    let mut notes: Vec<SliceWarning> = Vec::new();
    for (i, c) in changes.iter().enumerate() {
        let filament = u8::try_from(c.filament)
            .ok()
            .filter(|f| (1..=64).contains(f))
            .ok_or_else(|| bad(i, "needs a filament from 1 to 64"))?;
        let layer = match (c.layer, c.z_mm) {
            (Some(l), None) => ((l as usize) < tops.len()).then_some(l),
            (None, Some(z)) if z.is_finite() && z >= 0.0 => tops
                .iter()
                .position(|&t| f64::from(t) >= z - 1e-4)
                .and_then(|p| u32::try_from(p).ok()),
            (None, Some(_)) => return Err(bad(i, "needs a zMm of 0 or more")),
            _ => return Err(bad(i, "needs one of layer and zMm")),
        };
        match layer {
            Some(l) => {
                at.insert(l, (filament, i));
            }
            None => notes.push(tool_change_skipped(c, "it is above the top of the print")),
        }
    }
    let slots = session.plate_slots();
    let whole = if config.print_by_object() {
        Some("the plate prints object by object".to_owned())
    } else {
        (slots.len() > 1).then(|| format!("the plate already prints {} filaments", slots.len()))
    };
    if let Some(why) = whole {
        for (_, i) in at.values() {
            if let Some(c) = changes.get(*i) {
                notes.push(tool_change_skipped(c, &why));
            }
        }
        for n in notes {
            session.push_warning(n);
        }
        return Ok(session);
    }
    let top = tops.last().map_or(0.0, |&t| f64::from(t)) + 1.0;
    let mut current = slots.first().copied().unwrap_or(1);
    let mut ranges: Vec<HeightRange> = Vec::new();
    for (&l, &(filament, _)) in &at {
        if filament == current {
            continue;
        }
        let Some(floor) = session.layer_floor(l) else {
            continue;
        };
        let settings: serde_json::Map<String, serde_json::Value> = crate::session::FEATURE_KEYS
            .iter()
            .map(|k| ((*k).to_owned(), serde_json::Value::from(filament)))
            .collect();
        ranges.push(HeightRange {
            z_from_mm: floor,
            z_to_mm: top,
            settings: serde_json::Value::Object(settings),
            objects: Vec::new(),
        });
        current = filament;
    }
    let mut out = if ranges.is_empty() {
        session
    } else {
        rebuild(&ranges)?
    };
    for n in notes {
        out.push_warning(n);
    }
    Ok(out)
}

/// [`load_3mf_plate_objects`] with the engine's own 3MF reader, for the format corpus while the readers are
/// compared.
#[doc(hidden)]
pub fn load_3mf_plate_objects_legacy(bytes: &[u8], file_name: &str) -> Result<Vec<(u32, Vec<Mesh>)>> {
    crate::threemf::load_plate_objects_legacy(bytes, file_name)
}

/// A slice request, mirroring `SliceRequest` in `packages/contracts/src/slice.ts`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SliceRequest {
    /// Optional; when present it must be [`SCHEMA_VERSION`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    pub plate: PlateSpec,
    /// A `PrintConfig` object with Orca keys. Missing keys use the defaults.
    #[serde(default)]
    pub config: serde_json::Value,
    #[serde(default)]
    pub options: RequestOptions,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlateSpec {
    /// Defaults to a 256 x 256 x 250 mm bed. It starts at the front left corner of the config's `printable_area`, so
    /// an object without a transform is centered on that area (135.5, 136 for the Snapmaker U1's 270 mm bed from 0.5,
    /// 1), not on half the bed's size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bed: Option<BedSpec>,
    /// Where a 3MF plate's build items go: centered on the bed as a whole (the default), or kept where the file puts
    /// them. With [`PlatePlacement::Keep`] the plate is refused when a part lands off the printable area.
    #[serde(default, skip_serializing_if = "PlatePlacement::is_center")]
    pub placement: PlatePlacement,
    /// What [`PlatePlacement::Arrange`] keeps between objects and whether it turns them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrange: Option<ArrangeSpec>,
    pub objects: Vec<ObjectSpec>,
}

/// What a request asks of the arrange (`plate.arrange`, with [`PlatePlacement::Arrange`]).
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArrangeSpec {
    /// The spacing between objects and from the bed edge, mm; 6 when unset. Printing by object the objects keep the
    /// extruder clearance apart whatever this says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spacing_mm: Option<f64>,
    /// Whether an object may turn about Z where that packs better; on when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotate: Option<bool>,
    /// The turn step while turning, degrees (1 to 90); 10 when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_deg: Option<f64>,
    /// How long the nest searches for a fuller layout: `quick`, `normal` (when unset) or `thorough`. Counted work, not
    /// time, so the same plate gives the same layout on any machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<ArrangeEffort>,
    /// The ids of objects that stay where they are: the others are packed round them, and kept clear of them by the
    /// same spacing (by object, the same clearance). An id the plate does not have is refused.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keep: Vec<String>,
    /// Whether the objects with no room are laid out on new, empty plates as well, in the same call
    /// ([`crate::arrange::Arrangement::plates`]): each plate as an arrange of the objects still left lays it out. A
    /// slice slices this plate only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub new_plates: bool,
}

/// How long an arrange searches ([`ArrangeSpec::effort`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ArrangeEffort {
    Quick,
    #[default]
    Normal,
    Thorough,
}

impl ArrangeEffort {
    /// The work the nest may spend after its first layout, in sx-geom's units (the app's arrange efforts).
    #[must_use]
    pub fn budget(self) -> f64 {
        match self {
            Self::Quick => 1.5e6,
            Self::Normal => 6.0e6,
            Self::Thorough => 24.0e6,
        }
    }
}

/// Where the build items of a 3MF plate given without a transform go ([`PlateSpec::placement`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PlatePlacement {
    /// The plate centered on the bed as a whole, each item keeping its place to the others; a slicer's project keeps
    /// its items where the project puts them. A mesh without a transform is centered.
    #[default]
    Center,
    /// Each item where the file's build transform puts it, from the front left corner of the printable area, with no
    /// recentering. A mesh file has no placement of its own (an STL or OBJ), so it is centered as with
    /// [`PlatePlacement::Center`]. A part that lands off the printable area refuses the plate ([`build_plate`]).
    Keep,
    /// Every object of the plate packed on the printer's bed before the slice ([`arrange_request`]), its own transform
    /// kept but for a turn about Z and its place: off the printer's keep-out zones, the extruder clearance apart when the
    /// plate prints by object, and the spacing apart by layer. [`build_plate`] refuses a plate still marked so: the
    /// arrange gives each object its transform and sets the placement back to [`PlatePlacement::Center`].
    Arrange,
}

impl PlatePlacement {
    /// True for the default, [`PlatePlacement::Center`].
    #[must_use]
    pub fn is_center(&self) -> bool {
        *self == Self::Center
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BedSpec {
    pub width_mm: f32,
    pub depth_mm: f32,
    pub height_mm: f32,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectSpec {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// Mesh reference (a string or a number), resolved by the caller.
    pub mesh: serde_json::Value,
    /// 4x4 column-major transform in mm. When absent the mesh is centered on
    /// the bed and set down on z = 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<Vec<f64>>,
    /// Part name to filament slot.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub slot_overrides: BTreeMap<String, u8>,
    /// Setting overrides for single parts of the mesh, by part name: a part with settings prints its own
    /// area with them, as a modifier shaped like the part would.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub part_settings: BTreeMap<String, BTreeMap<String, serde_json::Value>>,
    /// Negative parts and support blockers and enforcers, as meshes in the same space
    /// as `mesh`. They take the object's transform unless they carry their own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub volumes: Vec<VolumeSpec>,
    /// Setting overrides for this object, setting keys. Objects may differ: each one whose settings differ from the
    /// others' is sliced with its own.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub settings: BTreeMap<String, serde_json::Value>,
    /// Painted brim ears for `brim_type` = `painted`: x, y, z in the space of `mesh` (z at or under the
    /// bed after the transform), and the radius of the ear head, mm each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub brim_points: Vec<[f32; 4]>,
}

/// A volume of an object that is not printed: a cut, or a support region.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VolumeSpec {
    #[serde(default)]
    pub name: String,
    /// `negative`, `support_blocker`, `support_enforcer` or `modifier`.
    pub role: String,
    pub mesh: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<Vec<f64>>,
    /// For a modifier: Orca key overrides that apply to the object inside the volume
    /// (walls, infill density and pattern, speeds and flow).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub settings: BTreeMap<String, serde_json::Value>,
}

/// G-code written at the start of a layer.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerGcodeSpec {
    /// 0-based layer. Give this or `zMm`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<u32>,
    /// A height in mm: the G-code goes at the start of the first layer whose top reaches it, on the layers the
    /// engine plans (so a plate whose layer plan the host cannot predict needs no second slice). Give this or `layer`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z_mm: Option<f64>,
    /// `pause`, `color_change` or `custom`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gcode: Option<String>,
}

/// A tool change at a height: from there up the plate prints in another filament ([`with_tool_changes`]).
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolChangeSpec {
    /// 0-based layer. Give this or `zMm`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<u32>,
    /// A height in mm: the change happens at the start of the first layer whose top reaches it. Give this or `layer`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z_mm: Option<f64>,
    /// The filament the print changes to, 1-based.
    pub filament: u32,
}

/// `{ "mode": "declare", "zMm": 12.4 }`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeZ {
    pub mode: String,
    pub z_mm: f64,
}

/// Settings that apply between two heights (`RangeOverride` in the geometry
/// package's calibration output).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeightRangeSpec {
    pub z_from_mm: f64,
    pub z_to_mm: f64,
    pub settings: serde_json::Value,
    /// Ids of the plate objects the range applies to; absent or empty for every object.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<String>,
}

impl ObjectSpec {
    /// The mesh reference as a string (`12` and `"12"` are the same mesh).
    pub fn mesh_ref(&self) -> String {
        match &self.mesh {
            serde_json::Value::String(s) => s.clone(),
            other => other.to_string(),
        }
    }
}

/// An image for the thumbnails: `width` by `height` pixels of RGBA, base64 encoded.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThumbnailInput {
    pub width: u32,
    pub height: u32,
    pub rgba: String,
}

/// The encoding of a slice's SXPV preview.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PreviewFormat {
    /// The fixed-size records every SXPV reader reads.
    #[default]
    V1,
    /// The layer-ordered varint encoding that expands back into the same v1 bytes.
    V2,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestOptions {
    /// Read the config a key at a time: a value the engine cannot use leaves only that setting at its default and is
    /// listed (`configReport.invalid`), and the keys this engine never reads are listed too (`notApplied`), with a
    /// warning per kind. Off by default: hosts that send a whole resolved profile would see every key the engine has no
    /// use for, and a refused value names its key so the host can drop it. `sx` turns it on unless the request says
    /// otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_report: Option<bool>,
    /// Refuse the slice when the config sets a key this engine never reads or a value it cannot use, instead of
    /// slicing without them (the report lists them either way).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strict: Option<bool>,
    /// The engine: `sx`, the only one, and the default. `orca` is still read so old requests get a clear refusal
    /// (the Orca engine is not available) rather than an unknown value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    /// Overrides the config's `gcode_flavor`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flavor: Option<String>,
    /// Layer ranges to slice separately and join; the output is identical for any value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shards: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emit_gcode: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emit_preview: Option<bool>,
    /// The preview's encoding: `v1` (the default) or `v2`, the same toolpaths in about a fifth of the bytes, in
    /// layer order (`preview_v2`). Readers that know only v1 refuse v2, so a host asks for it only when its reader
    /// expands it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_format: Option<PreviewFormat>,
    /// sleipnir: the top of every layer in mm, first entry is the first
    /// layer's top. Entries strictly ascend, each layer is 0.04 to 0.8 mm
    /// thick, and the last reaches the top of the plate. Replaces
    /// `layer_height` and `initial_layer_print_height`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_tops_mm: Option<Vec<f64>>,
    /// With `layerTopsMm`: the tops are exact, a plate's own layer heights set by hand or a sliced job's own layers
    /// for a resume. Layers keep them on a multi-color plate too, where sleipnir's tops give way to fixed layers
    /// wherever two or more filaments print. A Z shrinkage compensation stretches them above the first layer, inside
    /// the printer's layer height limits, unless `layerTopsSliced` says they are a sliced job's layers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_tops_exact: Option<bool>,
    /// With `layerTopsExact`: the tops are a sliced job's own layers (its `layerZ`, sent back for a resume), already
    /// stretched by any Z shrinkage compensation, so they are kept exactly as given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_tops_sliced: Option<bool>,
    /// Resume a print at this layer (0-based). The plate is sliced whole and
    /// G-code is written only from this layer, after a start sequence that
    /// heats, homes X and Y but not Z, and draws no purge line. The preview
    /// still holds every layer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_from_layer: Option<u32>,
    /// With `resumeFromLayer`: declare the nozzle's Z instead of leaving it
    /// as the printer has it. Writes `G92 Z<zMm>` after homing X and Y, and the
    /// result carries a `manual_step` warning: the nozzle must be at that height
    /// by hand first. Off unless set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_z: Option<ResumeZ>,
    /// G-code at the start of layers: a pause, a color change or the person's own
    /// commands. `kind` is `pause`, `color_change` or `custom` (then `gcode`). A color
    /// change writes the printer's pause, so the filament is swapped by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_gcode: Option<Vec<LayerGcodeSpec>>,
    /// Tool changes at heights: from each one's layer up, the plate prints in its filament, through the printer's
    /// change G-code. Only for a plate that prints one filament, by layer; otherwise the result notes each one skipped
    /// (`tool_change_skipped`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_changes: Option<Vec<ToolChangeSpec>>,
    /// The moment of slicing as Unix seconds, for the date variables (`year`, `month`, `day`, `hour`, `minute`,
    /// `second`) of custom G-code; with `nowOffsetMinutes`, local time's offset from UTC. Without it native
    /// builds read the clock (UTC) and WASM builds read 1970, so the host should send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now_offset_minutes: Option<i32>,
    /// Limits of the target printer (hotend, bed and chamber temperatures, C).
    /// Settings above them are lowered and reported; unknown limits use wide fallbacks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_limits: Option<crate::gcode_lint::Limits>,
    /// The image for the G-code thumbnails, raw RGBA as base64. Without one the
    /// native build draws the toolpaths itself; a host that renders its own passes it here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<ThumbnailInput>,
    /// The custom G-code in `config` is the person's own, not from an imported
    /// file or a tool call. Off by default: imported text gets the strict linter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trusted_gcode: Option<bool>,
    /// Custom G-code keys of `config` whose text the native caller found to be the printer maker's stock text
    /// (`sx` checks them against the stock fingerprints): linted as trusted even when the rest is not. Never read
    /// from the request JSON, so a request cannot claim it.
    #[serde(skip)]
    pub stock_gcode_keys: Vec<String>,
    /// Setting overrides by height. Only wall count, temperature, flow,
    /// pressure advance, speeds, retraction and the per-feature filaments can
    /// change by height. A range's `layer_height` plans the plate's layers
    /// instead, when every printed object has the same ones and the request
    /// sends no layer tops and turns sleipnir off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_ranges: Option<Vec<HeightRangeSpec>>,
    /// The plate's name, number (from 1) and the project's name, for `filename_format`
    /// (`{plate_name}`, `{plate_number}`, `{model_name}`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plate_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plate_number: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_name: Option<String>,
    /// The cloud service only: the plates of the request's 3MF projects to slice, from 1, each a slice of its own with
    /// its own result. Without it a project slices its first plate. The engine and `sx slice --request` never read it
    /// (`sx` refuses a request that sets it: name one plate as `file.3mf#N` there).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plates: Option<Vec<u32>>,
    /// The printer profile id the plate is sliced for (`bambu-h2d`): heimdall's collision check takes the head,
    /// gantry and tool changer of that printer, else of the settings' `printer_model`, else a generic head.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printer_id: Option<String>,
    /// Fill the keys `config` lacks that the app that wrote the project file the plate names reads its own way, as
    /// `sx slice <project.3mf>` does (`fromApp` in engine-choices.json, [`apply_project_defaults`]): a Bambu Studio
    /// project gets the rib tower, 500 mm/s2 first layer travel and internal bridges at the bridge speed. Off by
    /// default, so a config is taken as given. The host that reads the project file applies it (`sx` does).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_defaults: Option<bool>,
}

/// What `filename_format` reads from a request besides the settings.
pub fn name_info(req: &SliceRequest) -> crate::outname::NameInfo {
    crate::outname::NameInfo {
        objects: req.plate.objects.iter().map(|o| o.name.clone()).collect(),
        plate_name: req.options.plate_name.clone().unwrap_or_default(),
        plate_number: req.options.plate_number.unwrap_or(1),
        model_name: req.options.model_name.clone().unwrap_or_default(),
    }
}

/// Totals, mirroring `SliceStats` in the contract.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportStats {
    pub time_s: f64,
    /// Seconds of `time_s` before the first layer: heating, homing, leveling and the purge line. The layers' own
    /// times (`layerTimeS`) add up to the rest. Zero when the file's simulation was not run.
    #[serde(default)]
    pub prepare_s: f64,
    pub filament_mm: Vec<f64>,
    pub filament_g: Vec<f64>,
    pub cost: f64,
    pub tool_changes: u32,
}

/// The result JSON: the contract's `SliceResult` minus the host's id, plus
/// `schemaVersion` and output sizes and hashes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SliceReport {
    pub schema_version: u32,
    pub engine: String,
    pub layer_count: u32,
    pub layer_z: Vec<f32>,
    pub layer_time_s: Vec<f32>,
    pub stats: ReportStats,
    pub stage_micros: StageMicros,
    pub wall_ms: f64,
    pub warnings: Vec<SliceWarning>,
    pub gcode_bytes: u64,
    /// Lowercase hex SHA-256 of the G-code, or empty when G-code was not emitted.
    pub gcode_sha256: String,
    /// `bgcode` when the profile asks for binary G-code (`binary_gcode`); absent for plain text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gcode_format: Option<String>,
    /// The file name `filename_format` gives the G-code; absent when G-code was not emitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    pub preview_bytes: u64,
    /// Where the prime tower stands, its size and why, when the plate has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prime_tower: Option<crate::output::TowerPlacement>,
    /// The chamber cooling mode the G-code reads (`chamber_cooling_mode`) and where it came from; absent when no
    /// G-code reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chamber_cooling: Option<crate::chamber::ChamberCooling>,
    /// What variable layer heights cost in tool changes and purge against fixed layers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vary_layer_cost: Option<crate::output::VaryLayerCost>,
    /// The filament map the print uses, on a printer with two extruders fed by their own AMS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filament_map: Option<FilamentMapReport>,
    /// By object: every place the head, gantry or tool changer would meet a printed object, in print order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collisions: Vec<crate::collide::Collision>,
    /// Fixes for the collisions, with what they cost.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collision_fixes: Vec<crate::collide::CollisionFix>,
    /// The plate the collisions are on, for a client that draws them; present only with collisions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collision_plate: Option<CollisionPlate>,
    /// What the request's config set that this slice did not use; absent when it used everything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_report: Option<ConfigReport>,
    /// The filaments each object's features printed with, one entry per plate object in plate order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub feature_filaments: Vec<FeatureFilaments>,
}

/// The plate as the collision check saw it, in the machine's coordinates as the collisions are, mm: the printable area,
/// each plate object's footprint and the keep-out zones. The slice report's `collisionPlate`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollisionPlate {
    /// The printable area's outline.
    pub bed: Vec<[f64; 2]>,
    /// Every plate object, under the id the collisions name it by.
    pub objects: Vec<CollisionPlateObject>,
    /// The zones the printer keeps clear.
    pub zones: Vec<CollisionPlateZone>,
}

/// One plate object of a [`CollisionPlate`]: its id, its name and the convex hull of its outline from above,
/// counterclockwise.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollisionPlateObject {
    pub id: String,
    pub name: String,
    pub hull: Vec<[f64; 2]>,
}

/// One keep-out zone of a [`CollisionPlate`], by the id a collision names it with (`exclusion-area`,
/// `wrap-check-zone`), and its outline.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollisionPlateZone {
    pub id: String,
    pub outline: Vec<[f64; 2]>,
}

/// The plate `collisions` are on ([`CollisionPlate`]), or `None` when there are none. Positions to 0.01 mm.
fn collision_plate(
    session: &SliceSession,
    config: &PrintConfig,
    collisions: &[crate::collide::Collision],
) -> Option<CollisionPlate> {
    if collisions.is_empty() {
        return None;
    }
    let mm = |p: &[f64; 2]| p.map(|v| (v * 100.0).round() / 100.0 + 0.0);
    Some(CollisionPlate {
        bed: config.printable_area.iter().map(mm).collect(),
        objects: session
            .footprints()
            .iter()
            .map(|f| CollisionPlateObject {
                id: f.id.clone(),
                name: f.name.clone(),
                hull: f.hull.iter().map(mm).collect(),
            })
            .collect(),
        zones: crate::collide::plate::zones(config)
            .into_iter()
            .map(|(kind, outline)| CollisionPlateZone {
                id: crate::collide::plate::zone_id(kind).to_owned(),
                outline: outline.iter().map(mm).collect(),
            })
            .collect(),
    })
}

/// The filaments one object's features printed with, read from the sliced paths: what the slice resolved each
/// feature to after the plate's, the object's, its parts' and modifiers' settings, height ranges and paint.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeatureFilaments {
    /// The object's id in the request.
    pub object: String,
    pub name: String,
    /// Each feature the object printed, by its name ([`Feature::key`]: `outerWall`, `sparseInfill`, `support` and
    /// the rest), with the filament slots its paths printed with, 1-based and ascending. A feature a height range
    /// or a modifier moves to another filament lists both.
    pub features: BTreeMap<String, Vec<u8>>,
    /// The size of the nozzle the object printed with, mm, on a printer whose nozzles are of different sizes; absent
    /// when they are all one size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nozzle_mm: Option<f64>,
}

/// The filaments each object's features print with, gathered from the sliced paths range by range.
#[derive(Default)]
struct FeatureUse {
    objects: Vec<(String, String)>,
    /// Per object, per feature (its SXPV id), a bit per filament: bit `t` of word `t / 64` is slot `t + 1`.
    used: Vec<[[u64; 4]; Feature::ALL.len()]>,
}

impl FeatureUse {
    fn add(&mut self, out: &SliceOutput) {
        if self.objects.is_empty() {
            self.objects = out
                .objects
                .iter()
                .map(|o| (o.id.clone(), o.name.clone()))
                .collect();
            self.used = vec![[[0; 4]; Feature::ALL.len()]; self.objects.len()];
        }
        for p in out.layers.iter().flat_map(|l| &l.paths) {
            // Paths of no single object (skirt, prime tower, a shared brim) have an owner past the objects.
            let Some(t) = p.tool.checked_sub(1) else {
                continue;
            };
            let bits = self
                .used
                .get_mut(usize::from(p.owner))
                .and_then(|o| o.get_mut(usize::from(p.feature.preview_id())))
                .and_then(|f| f.get_mut(usize::from(t / 64)));
            if let Some(word) = bits {
                *word |= 1 << (t % 64);
            }
        }
    }

    fn report(&self, config: &PrintConfig) -> Vec<FeatureFilaments> {
        let sized = crate::nozzles::per_nozzle(config);
        self.objects
            .iter()
            .zip(&self.used)
            .map(|((id, name), used)| FeatureFilaments {
                object: id.clone(),
                name: name.clone(),
                nozzle_mm: sized
                    .then(|| {
                        // An object prints with one nozzle size: any filament it printed with names it.
                        let slot = (0..=254u8).find(|&t| {
                            used.iter().any(|words| {
                                words
                                    .get(usize::from(t / 64))
                                    .is_some_and(|w| w >> (t % 64) & 1 == 1)
                            })
                        })?;
                        Some(crate::nozzles::nozzle_of_slot(config, slot + 1).mm)
                    })
                    .flatten(),
                features: Feature::ALL
                    .iter()
                    .zip(used)
                    .filter_map(|(f, words)| {
                        let slots: Vec<u8> = (0..=254u8)
                            .filter(|&t| {
                                words
                                    .get(usize::from(t / 64))
                                    .is_some_and(|w| w >> (t % 64) & 1 == 1)
                            })
                            .map(|t| t + 1)
                            .collect();
                        (!slots.is_empty()).then(|| (f.key().to_owned(), slots))
                    })
                    .collect(),
            })
            .collect()
    }
}

/// The filaments each object's features printed with in one shard's layers. A browser slice splits the plate into
/// layer ranges and the page joins the shards' reports, each feature's slots unioned.
pub fn shard_feature_filaments(out: &SliceOutput, config: &PrintConfig) -> Vec<FeatureFilaments> {
    let mut used = FeatureUse::default();
    used.add(out);
    used.report(config)
}

/// What a request's config set that the slice did not use.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigReport {
    /// Keys this engine never reads, sorted; listed with `options.configReport` or `options.strict`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_applied: Vec<String>,
    /// Values the engine could not use, in the order found; those settings kept their defaults.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub invalid: Vec<crate::config::ConfigIssue>,
    /// Our engine choices a project's settings did not change, kept over what the project inherited.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<KeptChoice>,
    /// Which wall generator the slice runs and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub walls: Option<WallsNote>,
    /// Notes on the config as a whole, each also in the result's `warnings`: `no_machine_profile` when it carries no
    /// printer settings at all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<SliceWarning>,
}

/// The `no_machine_profile` warning's text.
pub const NO_MACHINE_PROFILE: &str = "No printer settings given; times and motion use engine defaults. Send the printer's printable_area and machine_max_ keys in config (slicerx_get_profile with a machine: profile, or sx project-settings for a project).";

/// A key of the printer's own settings: its bed (`printable_area`, or the older `bed_shape`) or its
/// motion limits (`machine_max_*`, `machine_min_*`).
fn is_machine_key(key: &str) -> bool {
    matches!(key, "printable_area" | "bed_shape")
        || key.starts_with("machine_max_")
        || key.starts_with("machine_min_")
}

/// Whether a request carries any printer settings, in its config or an object's settings. Without them the slice runs
/// on the engine's defaults, which no real printer has.
fn carries_machine_settings(req: &SliceRequest) -> bool {
    req.config
        .as_object()
        .is_some_and(|m| m.keys().any(|k| is_machine_key(k)))
        || req
            .plate
            .objects
            .iter()
            .any(|o| o.settings.keys().any(|k| is_machine_key(k)))
}

static APP_NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Sets the app's name in the notes people read (kept engine choices, wall notes): `SlicerX`, or a white-label
/// edition's own `brand.name`. Once, at start.
pub fn set_app_name(name: &str) {
    let _ = APP_NAME.set(name.to_owned());
}

/// The app's name in notes: `SlicerX` unless the program that runs the engine set its own.
pub fn app_name() -> &'static str {
    APP_NAME.get().map_or("SlicerX", String::as_str)
}

/// One of our engine choices a project kept, and the note that says so.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeptChoice {
    pub key: String,
    pub note: String,
}

/// A project's own print settings (`Metadata/project_settings.config`), as a config: the file's values, keys a file
/// may never set (scripts, credentials) left out, our engine choices (`packages/settings/engine-choices.json`) kept
/// where the project did not change them, and our defaults for keys it does not set, as the app and the MCP server
/// open a project. A `PrusaSlicer` project's are what its `Metadata/Slic3r_PE.config` may set, in our keys, with no
/// engine choices or defaults added, as the app opens one on the current printer.
#[derive(Debug, Clone, Default)]
pub struct ProjectConfig {
    pub settings: serde_json::Map<String, serde_json::Value>,
    /// The engine choices kept over a different value the project inherited.
    pub kept: Vec<KeptChoice>,
    /// Keys left out because a file may never set them.
    pub dropped: Vec<String>,
    /// Which wall generator the project's settings give and why, when they name one or ours is kept.
    pub walls: Option<WallsNote>,
    /// Why the file's `Metadata/project_settings.config` was left out (it is not a JSON object of settings); `settings`
    /// is then empty and the project slices as one without settings.
    pub skipped: Option<String>,
}

/// Our defaults for a project that does not set a key at all (`defaults` in engine-choices.json): key and value. A value
/// the project sets is its own.
fn engine_defaults() -> &'static [(String, serde_json::Value)] {
    use crate::par::Init as _;
    static DEFAULTS: std::sync::OnceLock<Vec<(String, serde_json::Value)>> = std::sync::OnceLock::new();
    DEFAULTS.once(|| {
        let parsed: serde_json::Value =
            serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/engine-choices.json")))
                .unwrap_or_default();
        parsed
            .get("defaults")
            .and_then(serde_json::Value::as_object)
            .map(|m| {
                m.iter()
                    .map(|(k, v)| (k.clone(), v.get("value").cloned().unwrap_or_default()))
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// One row of `fromApp` in engine-choices.json: the key, the value the app reads a missing key as, and the keys that,
/// when the settings have any, leave it out. With `same_as` the app reads the key as that key's value (`value` when
/// the settings lack it too), whatever the settings hold.
struct AppDefault {
    key: String,
    value: serde_json::Value,
    unless_any: Vec<String>,
    same_as: Option<String>,
}

/// `fromApp` in engine-choices.json: by the name the file's app starts with, its rows.
fn app_defaults() -> &'static [(String, Vec<AppDefault>)] {
    use crate::par::Init as _;
    static TABLE: std::sync::OnceLock<Vec<(String, Vec<AppDefault>)>> = std::sync::OnceLock::new();
    TABLE.once(|| {
        let parsed: serde_json::Value =
            serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/engine-choices.json")))
                .unwrap_or_default();
        let Some(apps) = parsed.get("fromApp").and_then(serde_json::Value::as_object) else {
            return Vec::new();
        };
        apps.iter()
            .map(|(app, rows)| {
                let rows = rows
                    .as_object()
                    .map(|m| {
                        m.iter()
                            .map(|(k, v)| AppDefault {
                                key: k.clone(),
                                value: v.get("value").cloned().unwrap_or_default(),
                                unless_any: v
                                    .get("unlessAny")
                                    .and_then(serde_json::Value::as_array)
                                    .map(|a| {
                                        a.iter()
                                            .filter_map(serde_json::Value::as_str)
                                            .map(str::to_owned)
                                            .collect()
                                    })
                                    .unwrap_or_default(),
                                same_as: v
                                    .get("sameAs")
                                    .and_then(serde_json::Value::as_str)
                                    .map(str::to_owned),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                (app.clone(), rows)
            })
            .collect()
    })
}

/// The keys `settings` lacks that `application`, the app that wrote the project (the model's `Application` metadata,
/// `BambuStudio-02.08.02.61`), reads its own way, with the value it reads them as (`fromApp` in engine-choices.json):
/// none for a key the settings have, or when they have any key the row's `unlessAny` names. A row with `sameAs` is
/// that key's value (else the row's) whatever the settings hold: a Bambu Studio project's solid infill direction is
/// its infill direction. Empty for another app or none. The app's project open and the MCP server's project read use
/// the same table (`appMissingKeys`).
pub fn app_missing_keys(
    settings: &serde_json::Map<String, serde_json::Value>,
    application: Option<&str>,
) -> Vec<(String, serde_json::Value)> {
    let Some(application) = application else {
        return Vec::new();
    };
    app_defaults()
        .iter()
        .filter(|(app, _)| application.starts_with(app.as_str()))
        .flat_map(|(_, rows)| rows)
        .filter_map(|row| match &row.same_as {
            Some(from) => Some((row.key.clone(), settings.get(from).unwrap_or(&row.value).clone())),
            None if settings.contains_key(&row.key)
                || row.unless_any.iter().any(|k| settings.contains_key(k)) =>
            {
                None
            }
            None => Some((row.key.clone(), row.value.clone())),
        })
        .collect()
}

/// For a request with `options.projectDefaults`: fills the keys `config` lacks that the app that wrote `project` (a
/// 3MF the request names) reads its own way ([`app_missing_keys`], with the keys it reads as another key's value), as
/// `sx slice <project.3mf>` reads them. A null config becomes an object of those keys; a config that is not an object
/// is left as it is. Returns the keys added, sorted.
pub fn apply_project_defaults(config: &mut serde_json::Value, project: &[u8]) -> Vec<String> {
    let application = crate::threemf::application(project);
    let empty = serde_json::Map::new();
    let have = match config {
        serde_json::Value::Object(m) => &*m,
        serde_json::Value::Null => &empty,
        _ => return Vec::new(),
    };
    let missing = app_missing_keys(have, application.as_deref());
    if missing.is_empty() {
        return Vec::new();
    }
    if config.is_null() {
        *config = serde_json::Value::Object(serde_json::Map::new());
    }
    let mut keys = Vec::with_capacity(missing.len());
    if let Some(m) = config.as_object_mut() {
        for (key, value) in missing {
            keys.push(key.clone());
            m.insert(key, value);
        }
    }
    keys.sort();
    keys
}

/// One of our engine choices (`keeps` in engine-choices.json, empty today): the key, the value we print with, the
/// inherited values it goes over (`over`; every value when the file gives none) and the note.
struct EngineKeep {
    key: String,
    value: serde_json::Value,
    over: Option<Vec<serde_json::Value>>,
    note: String,
}

impl EngineKeep {
    /// Whether the keep goes over `inherited`, the value a project took from its presets: a keep that names the values
    /// it goes over (for walls only classic) leaves any other as the project has it, so inherited arachne walls stay
    /// arachne. A project that does not set the key gets the keep.
    fn goes_over(&self, inherited: Option<&serde_json::Value>) -> bool {
        match (&self.over, inherited) {
            (Some(over), Some(v)) => over.iter().any(|o| same_value(v, o)),
            _ => true,
        }
    }
}

/// Our engine choices.
fn engine_choices() -> &'static [EngineKeep] {
    use crate::par::Init as _;
    static CHOICES: std::sync::OnceLock<Vec<EngineKeep>> = std::sync::OnceLock::new();
    CHOICES.once(|| {
        let parsed: serde_json::Value =
            serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/engine-choices.json")))
                .unwrap_or_default();
        parsed
            .get("keeps")
            .and_then(serde_json::Value::as_object)
            .map(|m| {
                m.iter()
                    .map(|(k, v)| EngineKeep {
                        key: k.clone(),
                        value: v.get("value").cloned().unwrap_or_default(),
                        over: v.get("over").and_then(serde_json::Value::as_array).cloned(),
                        note: v
                            .get("note")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// The same setting value written either way: `true` and `"1"`, `"aegis"` and `["aegis"]`.
fn same_value(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    fn text(v: &serde_json::Value) -> Option<String> {
        match v {
            serde_json::Value::Array(a) if a.len() == 1 => a.first().and_then(text),
            serde_json::Value::Bool(b) => Some(if *b { "1" } else { "0" }.to_owned()),
            serde_json::Value::String(s) => Some(match s.as_str() {
                "true" => "1".to_owned(),
                "false" => "0".to_owned(),
                other => other.to_owned(),
            }),
            serde_json::Value::Number(n) => Some(n.to_string()),
            _ => None,
        }
    }
    a == b || text(a).is_some_and(|t| text(b).as_ref() == Some(&t))
}

/// A project file's own print settings as a config, or `None` when the file has none (a plain 3MF, or an empty
/// settings file). Settings that cannot be read give an empty config with the reason in `skipped`.
pub fn project_config(bytes: &[u8], name: &str) -> Result<Option<ProjectConfig>> {
    let meta = crate::threemf::metadata(bytes, name)?;
    if let Some(why) = meta.settings_skipped {
        return Ok(Some(ProjectConfig {
            skipped: Some(why),
            ..ProjectConfig::default()
        }));
    }
    let Some(serde_json::Value::Object(mut settings)) = meta.project_settings else {
        return Ok(None);
    };
    if meta.settings_from.as_deref() == Some("prusaslicer") {
        // A PrusaSlicer project's print and filament values go on the current printer as they are, as the app opens
        // one: its config lists nothing as changed and names none of our engine choices, and the app adds no engine
        // choices or defaults for it, so neither does the engine.
        let walls = project_walls(&settings, None, None);
        return Ok(Some(ProjectConfig {
            settings,
            walls,
            dropped: meta.dropped_keys,
            ..ProjectConfig::default()
        }));
    }
    // The keys the project lists as changed from its presets; when it does not say, every value is its own.
    let changed: Option<std::collections::HashSet<String>> = settings
        .get("different_settings_to_system")
        .and_then(serde_json::Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(serde_json::Value::as_str)
                .flat_map(|e| e.split(';'))
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .map(str::to_owned)
                .collect()
        });
    let app = crate::threemf::application(bytes);
    // The per-feature filament names a project's own settings leave unread (`crate::config::plate_value`).
    for k in crate::legacy::PLATE_UNREAD {
        settings.remove(k);
    }
    bambu_tower_keys(&mut settings);
    // The app that wrote the file reads some keys its project lacks its own way (`fromApp` in engine-choices.json):
    // a Bambu Studio project without them gets the rib tower, 500 mm/s2 first layer travel and internal bridges at
    // the bridge speed, and its solid infill direction is always its infill direction.
    for (key, value) in app_missing_keys(&settings, app.as_deref()) {
        settings.insert(key, value);
    }
    let walls = project_walls(&settings, changed.as_ref(), app.as_deref());
    let mut kept = Vec::new();
    if let Some(changed) = changed {
        for keep in engine_choices() {
            // Listed as changed, or inherited with a value the keep does not go over: the project's.
            if changed.contains(&keep.key) || !keep.goes_over(settings.get(&keep.key)) {
                continue;
            }
            if settings
                .get(&keep.key)
                .is_some_and(|v| !same_value(v, &keep.value))
            {
                // engine-choices.json says SlicerX; a white-label edition's name goes in its place
                kept.push(KeptChoice {
                    key: keep.key.clone(),
                    note: keep.note.replace("SlicerX", app_name()),
                });
            }
            settings.insert(keep.key.clone(), keep.value.clone());
        }
    }
    for (key, value) in engine_defaults() {
        if !settings.contains_key(key) {
            settings.insert(key.clone(), value.clone());
        }
    }
    Ok(Some(ProjectConfig {
        settings,
        kept,
        dropped: meta.dropped_keys,
        walls,
        skipped: None,
    }))
}

/// Bambu Studio's prime tower keys under the names the engine reads, for a project's settings, a preset, a request's
/// config or an object's own settings: the rib wall switch (`prime_tower_rib_wall`, 1 for the rib wall, 0 for the
/// plain one) as `wipe_tower_wall_type`, and the rib's width, extra length and fillet as `wipe_tower_rib_width`,
/// `wipe_tower_extra_rib_length` and `wipe_tower_fillet_wall`. A key the settings already have under our name keeps
/// its own value.
pub fn bambu_tower_keys(settings: &mut serde_json::Map<String, serde_json::Value>) {
    for (from, to) in BAMBU_TOWER_RENAMES {
        if !settings.contains_key(to)
            && let Some(v) = settings.get(from).cloned()
        {
            settings.insert(to.to_owned(), v);
        }
    }
    if settings.contains_key("wipe_tower_wall_type") {
        return;
    }
    let wall = match settings.get("prime_tower_rib_wall") {
        Some(v) if same_value(v, &serde_json::Value::Bool(true)) => "rib",
        Some(v) if same_value(v, &serde_json::Value::Bool(false)) => "rectangle",
        _ => return,
    };
    settings.insert(
        "wipe_tower_wall_type".to_owned(),
        serde_json::Value::String(wall.to_owned()),
    );
}

/// Bambu Studio's rib sizes and the names the engine reads them by (see [`bambu_tower_keys`]).
const BAMBU_TOWER_RENAMES: [(&str, &str); 3] = [
    ("prime_tower_rib_width", "wipe_tower_rib_width"),
    ("prime_tower_extra_rib_length", "wipe_tower_extra_rib_length"),
    ("prime_tower_fillet_wall", "wipe_tower_fillet_wall"),
];

/// `settings` with Bambu Studio's prime tower keys read as ours ([`bambu_tower_keys`]): for a request's config and
/// an object's own settings from its file. Settings that are not an object, or have none of those keys, come back as
/// they are.
pub fn with_bambu_tower_keys(settings: &serde_json::Value) -> std::borrow::Cow<'_, serde_json::Value> {
    match settings.as_object() {
        Some(m)
            if m.contains_key("prime_tower_rib_wall")
                || BAMBU_TOWER_RENAMES.iter().any(|(from, _)| m.contains_key(*from)) =>
        {
            let mut m = m.clone();
            bambu_tower_keys(&mut m);
            std::borrow::Cow::Owned(serde_json::Value::Object(m))
        }
        _ => std::borrow::Cow::Borrowed(settings),
    }
}

/// A request's own settings for an object or a part, with Bambu Studio's prime tower keys read as ours
/// ([`bambu_tower_keys`]).
fn own_settings(
    settings: &BTreeMap<String, serde_json::Value>,
) -> serde_json::Map<String, serde_json::Value> {
    let mut m = settings.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    bambu_tower_keys(&mut m);
    m
}

/// The walls a project's settings give: the generator the project names, inherited from its presets or its own
/// choice (`different_settings_to_system` lists it), unless an engine choice of ours goes over an inherited one
/// (engine-choices.json `keeps`; none does today). `None` when the project names none.
fn project_walls(
    settings: &serde_json::Map<String, serde_json::Value>,
    changed: Option<&std::collections::HashSet<String>>,
    app: Option<&str>,
) -> Option<WallsNote> {
    let own = WallsNote::named(settings);
    let keep = engine_choices().iter().find(|k| k.key == "wall_generator");
    let ours = keep.and_then(|k| k.value.as_str().map(str::to_owned));
    let inherited = changed.is_some_and(|c| !c.contains("wall_generator"));
    if let (true, Some(ours)) = (inherited, ours)
        && keep.is_some_and(|k| k.goes_over(settings.get("wall_generator")))
    {
        let maker = match app {
            Some(a) if a.starts_with("BambuStudio") => "Bambu's",
            Some(a) if a.starts_with("OrcaSlicer") => "OrcaSlicer's",
            _ => "its preset's",
        };
        let text = match &own {
            None => format!("{ours} walls, kept by {}; the project names none", app_name()),
            Some(o) if *o == ours => format!("{ours} walls, as the project has them"),
            Some(o) => format!(
                "{ours} walls, kept by {}; the project used {maker} default {o}",
                app_name()
            ),
        };
        return Some(WallsNote {
            generator: ours,
            source: "kept".to_owned(),
            text,
        });
    }
    // Inherited walls are the project's as its presets had them.
    own.map(|o| WallsNote {
        text: if inherited {
            format!("{o} walls, as the project has them")
        } else {
            format!("{o} walls, the project's own choice")
        },
        generator: o,
        source: "project".to_owned(),
    })
}

/// Which wall generator a slice runs, where that came from, and the sentence that says so.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WallsNote {
    /// `aegis`, `arachne` or `classic`, as the config names it (when it names none, the engine's default: classic on a
    /// Bambu Lab printer, else aegis).
    pub generator: String,
    /// `request` (the config sent), `default` (the engine's, the config names none), and for a project `kept` (our
    /// engine choice over the one the project inherited), `project` (the project's own) or `config` (`--config`).
    pub source: String,
    pub text: String,
}

impl WallsNote {
    /// The generator `config` names (`wall_generator`, or the older `perimeter_generator`), if any.
    pub fn named(config: &serde_json::Map<String, serde_json::Value>) -> Option<String> {
        ["wall_generator", "perimeter_generator"].iter().find_map(|k| {
            let v = config.get(*k)?;
            let v = v.as_array().and_then(|a| a.first()).unwrap_or(v);
            v.as_str().map(str::to_owned)
        })
    }

    /// The note for a config sent as it is: the generator it names, or the engine's default.
    pub fn of_request(config: &serde_json::Map<String, serde_json::Value>, who: &str) -> Self {
        match Self::named(config) {
            Some(g) => Self {
                text: format!("{g} walls, set by {who}"),
                generator: g,
                source: "request".to_owned(),
            },
            None => Self::engine_default(config, who),
        }
    }

    /// The note for the engine's default walls, for a config whose layers name no generator: classic on a Bambu Lab
    /// printer (`config`'s `printer_model`), else aegis ([`crate::config::default_wall_generator`]).
    pub fn engine_default(config: &serde_json::Map<String, serde_json::Value>, who: &str) -> Self {
        let g = crate::config::default_wall_generator(config);
        Self {
            text: format!("{g} walls, the engine's default ({who} names no wall_generator)"),
            generator: g,
            source: "default".to_owned(),
        }
    }
}

/// How many keys a warning names before it counts the rest.
const REPORT_NAMES: usize = 10;

fn names_capped(names: &[String]) -> String {
    let shown = names
        .iter()
        .take(REPORT_NAMES)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    match names.len().saturating_sub(REPORT_NAMES) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

impl ConfigReport {
    /// Nothing went unused (kept engine choices are not counted: they are what we print with).
    pub fn is_empty(&self) -> bool {
        self.not_applied.is_empty() && self.invalid.is_empty()
    }

    /// Adds `other`'s keys, each key once.
    pub fn merge(&mut self, other: Self) {
        for k in other.not_applied {
            if !self.not_applied.contains(&k) {
                self.not_applied.push(k);
            }
        }
        self.not_applied.sort();
        self.invalid.extend(other.invalid);
        self.kept.extend(other.kept);
        if other.walls.is_some() {
            self.walls = other.walls;
        }
        for w in other.warnings {
            if !self.warnings.contains(&w) {
                self.warnings.push(w);
            }
        }
    }

    /// One line per kind, the first [`REPORT_NAMES`] keys named and the rest counted.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.invalid.is_empty() {
            let named: Vec<String> = self
                .invalid
                .iter()
                .map(|i| match &i.object {
                    Some(o) => format!("object '{o}': {} ({}: {})", i.key, i.value, i.reason),
                    None => format!("{} ({}: {})", i.key, i.value, i.reason),
                })
                .collect();
            out.push(format!(
                "{} setting{} had a value this engine cannot use and {} skipped: {}",
                self.invalid.len(),
                if self.invalid.len() == 1 { "" } else { "s" },
                if self.invalid.len() == 1 { "was" } else { "were" },
                names_capped(&named)
            ));
        }
        if !self.not_applied.is_empty() {
            out.push(format!(
                "{} setting{} not used by this engine: {}",
                self.not_applied.len(),
                if self.not_applied.len() == 1 {
                    " is"
                } else {
                    "s are"
                },
                names_capped(&self.not_applied)
            ));
        }
        out.extend(self.kept.iter().map(|k| k.note.clone()));
        out
    }
}

/// Which extruder and nozzle print each filament (Bambu Studio's `filament_maps`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilamentMapReport {
    /// The extruder of each filament, 1 the left and 2 the right, as Bambu Studio writes `filament_maps`.
    pub extruders: Vec<u8>,
    /// The nozzle of each filament (0 the left extruder's; the right extruder's from 1, one per rack
    /// hotend on the H2C).
    pub nozzles: Vec<u8>,
    /// True when the engine picked the map, false when the settings gave it (`filament_map_mode`).
    pub auto: bool,
}

impl From<&crate::nozzles::Map> for FilamentMapReport {
    fn from(m: &crate::nozzles::Map) -> Self {
        Self {
            extruders: m.extruder.iter().map(|&e| e + 1).collect(),
            nozzles: m.nozzle.clone(),
            auto: m.auto,
        }
    }
}

/// A finished request: the report and the output bytes.
#[derive(Debug, Clone, Default)]
pub struct SliceRun {
    pub report: SliceReport,
    pub gcode: Vec<u8>,
    pub preview: Vec<u8>,
}

/// The id of the plate's object `i` (from 0) when the request gives it none.
fn unnamed_id(i: usize) -> String {
    format!("object-{}", i + 1)
}

/// Builds the plate for a request, asking `meshes` for each object's mesh.
pub fn build_plate(req: &SliceRequest, meshes: &dyn Fn(&str) -> Result<Arc<Mesh>>) -> Result<Plate> {
    let bed = req.plate.bed.map_or_else(Bed::default, |b| Bed {
        width_mm: b.width_mm,
        depth_mm: b.depth_mm,
        height_mm: b.height_mm,
    });
    // An object without a transform goes to the middle of the bed, which starts where the printable area does.
    let middle = crate::plate::bed_middle(bed, &req.config);
    let differing = settings_differ(req);
    let mut objects = Vec::with_capacity(req.plate.objects.len());
    for (i, o) in req.plate.objects.iter().enumerate() {
        let mesh = meshes(&o.mesh_ref())?;
        let transform = match &o.transform {
            Some(t) => t.as_slice().try_into().map_err(|_| Error::Config {
                key: "plate.objects.transform",
                reason: format!("expected 16 numbers, got {}", t.len()),
            })?,
            None => crate::plate::centered_transform(&mesh, bed, Some(middle)),
        };
        let id = if o.id.is_empty() {
            unnamed_id(i)
        } else {
            o.id.clone()
        };
        let name = if o.name.is_empty() {
            mesh.name.clone()
        } else {
            o.name.clone()
        };
        let slot_overrides = o.slot_overrides.iter().map(|(k, v)| (k.clone(), *v)).collect();
        // The file's part settings, with the request's for a part replacing the file's.
        let mut part_settings: Vec<(String, serde_json::Value)> = mesh
            .part_settings
            .iter()
            .filter(|(k, _)| !o.part_settings.contains_key(k))
            .cloned()
            .collect();
        part_settings.extend(
            o.part_settings
                .iter()
                .map(|(k, v)| (k.clone(), serde_json::Value::Object(own_settings(v)))),
        );
        // The volumes the file marks come first, then the request's own.
        let mut volumes = crate::plate::file_volumes(&mesh);
        volumes.reserve(o.volumes.len());
        for v in &o.volumes {
            let role = match v.role.as_str() {
                "negative" => crate::plate::VolumeRole::Negative,
                "support_blocker" => crate::plate::VolumeRole::SupportBlocker,
                "support_enforcer" => crate::plate::VolumeRole::SupportEnforcer,
                "modifier" => crate::plate::VolumeRole::Modifier,
                other => {
                    return Err(Error::Config {
                        key: "plate.objects.volumes.role",
                        reason: format!(
                            "unknown role {other}; use negative, support_blocker, support_enforcer or modifier"
                        ),
                    });
                }
            };
            let vt = match &v.transform {
                Some(t) => Some(t.as_slice().try_into().map_err(|_| Error::Config {
                    key: "plate.objects.volumes.transform",
                    reason: format!("expected 16 numbers, got {}", t.len()),
                })?),
                None => None,
            };
            let vm = meshes(&match &v.mesh {
                serde_json::Value::String(s) => s.clone(),
                other => other.to_string(),
            })?;
            volumes.push(crate::plate::PlateVolume {
                name: v.name.clone(),
                role,
                mesh: vm,
                transform: vt,
                settings: serde_json::Value::Object(
                    v.settings.iter().map(|(k, x)| (k.clone(), x.clone())).collect(),
                ),
            });
        }
        // The object's settings from its file (Bambu Studio's rib keys read as ours), with the request's over them.
        // Without file settings, as before: the request's own when objects differ (the same ones go into the plate's
        // config).
        let settings = match mesh.settings.as_object().filter(|m| !m.is_empty()) {
            Some(file) => {
                let mut m = file.clone();
                bambu_tower_keys(&mut m);
                m.extend(own_settings(&o.settings));
                serde_json::Value::Object(m)
            }
            None if differing => serde_json::Value::Object(own_settings(&o.settings)),
            None => serde_json::Value::Null,
        };
        objects.push(PlateObject {
            id,
            name,
            mesh,
            transform,
            slot_overrides,
            part_settings,
            volumes,
            brim_points: o.brim_points.clone(),
            settings,
        });
    }
    if objects.is_empty() {
        return Err(Error::EmptyPlate);
    }
    if req.plate.placement == PlatePlacement::Keep {
        check_kept_on_area(&objects, request_area(bed, &req.config))?;
    }
    if req.plate.placement == PlatePlacement::Arrange {
        return Err(Error::Config {
            key: "plate.arrange",
            reason: "the plate is to be arranged before it is sliced (sx slice --request and sx arrange --request \
                     arrange it); this build does not arrange"
                .to_owned(),
        });
    }
    Ok(Plate { bed, objects })
}

/// The printable area of a request, `(min_x, min_y, max_x, max_y)` mm: the config's `printable_area`, else the plate's
/// bed from 0, 0.
fn request_area(bed: Bed, config: &serde_json::Value) -> [f64; 4] {
    config
        .get("printable_area")
        .and_then(crate::config::area_points)
        .filter(|pts| pts.len() >= 3)
        .map_or(
            [0.0, 0.0, f64::from(bed.width_mm), f64::from(bed.depth_mm)],
            |pts| {
                pts.iter().fold(
                    [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY],
                    |r, p| [r[0].min(p[0]), r[1].min(p[1]), r[2].max(p[0]), r[3].max(p[1])],
                )
            },
        )
}

/// A number of mm as a message gives it: one decimal, none when it is whole.
fn mm_text(v: f64) -> String {
    let t = format!("{v:.1}");
    t.strip_suffix(".0").map_or(t.clone(), str::to_owned)
}

/// Refuses a plate placed with [`PlatePlacement::Keep`] when a part of it lands off the printable area `area`, naming each
/// such object and how far it reaches past each edge it crosses. Within 0.05 mm counts as on the area.
fn check_kept_on_area(objects: &[PlateObject], area: [f64; 4]) -> Result<()> {
    const TOL: f64 = 0.05;
    let mut off: Vec<String> = Vec::new();
    for o in objects {
        let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        for part in o.mesh.parts.iter().filter(|p| !p.triangles.is_empty()) {
            for &p in &part.positions {
                let [x, y, _] = o.apply(p);
                b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
            }
        }
        if b[0] > b[2] {
            continue;
        }
        let edges: Vec<String> = [
            (area[0] - b[0], "left"),
            (b[2] - area[2], "right"),
            (area[1] - b[1], "front"),
            (b[3] - area[3], "back"),
        ]
        .into_iter()
        .filter(|(d, _)| *d > TOL)
        .map(|(d, edge)| format!("{} mm past the {edge} edge", mm_text(d)))
        .collect();
        if !edges.is_empty() {
            // The part's own name in its file first: a host may name the object after the file.
            let name = [&o.mesh.name, &o.name, &o.id]
                .into_iter()
                .find(|n| !n.is_empty())
                .map_or("", String::as_str);
            off.push(format!("{name} is {}", edges.join(" and ")));
        }
    }
    if off.is_empty() {
        return Ok(());
    }
    let (it, verb) = if off.len() == 1 {
        ("it", "places it")
    } else {
        ("them", "places them")
    };
    Err(Error::Config {
        key: "plate.placement",
        reason: format!(
            "{} of the printable area (X {} to {}, Y {} to {} mm) where the file {verb}; move {it} in the file or slice with placement \"center\"",
            off.join(", and "),
            mm_text(area[0]),
            mm_text(area[2]),
            mm_text(area[1]),
            mm_text(area[3]),
        ),
    })
}

/// True when the objects carry different setting overrides; each then slices with its own.
fn settings_differ(req: &SliceRequest) -> bool {
    let mut it = req.plate.objects.iter().map(|o| &o.settings);
    it.next().is_some_and(|first| it.any(|s| s != first))
}

/// The overrides every object carries, when they all carry the same and there are any.
fn object_settings(req: &SliceRequest) -> Option<serde_json::Value> {
    if settings_differ(req) {
        return None;
    }
    req.plate
        .objects
        .first()
        .map(|o| &o.settings)
        .filter(|m| !m.is_empty())
        .map(|m| serde_json::Value::Object(own_settings(m)))
}

/// Parses the request's config and applies the flavor override. Settings
/// outside the nozzle and machine limits are lowered (see
/// [`request_config_checked`] for what changed); values no printer can use are an error.
pub fn request_config(req: &SliceRequest) -> Result<PrintConfig> {
    request_config_checked(req).map(|(c, _)| c)
}

/// [`request_config`] plus the preflight's findings (clamps, as warnings).
pub fn request_config_checked(req: &SliceRequest) -> Result<(PrintConfig, Vec<crate::preflight::Issue>)> {
    request_config_report(req).map(|(c, i, _)| (c, i))
}

/// [`request_config_checked`] plus what the config set that the slice will not use. A value the engine cannot use
/// leaves that one setting at its default; with `options.strict` it, or a key the engine never reads, refuses the
/// slice instead.
pub fn request_config_report(
    req: &SliceRequest,
) -> Result<(PrintConfig, Vec<crate::preflight::Issue>, ConfigReport)> {
    if let Some(v) = req.schema_version
        && v != SCHEMA_VERSION
    {
        return Err(Error::Config {
            key: "schemaVersion",
            reason: format!("unsupported version {v}"),
        });
    }
    let strict = req.options.strict.unwrap_or(false);
    let mut config = PrintConfig::default();
    let mut report = ConfigReport::default();
    // With the report asked for, a value the engine cannot use leaves only its own setting at the default and is
    // listed. Without it the config is refused whole, naming the key, as hosts that drop a refused key and slice
    // again (the app, with the profile's value back) expect. The browser build never lists (its host leaves both
    // options off), so the report's code stays out of the WebAssembly module and its size budget.
    let listed = cfg!(not(target_arch = "wasm32")) && (strict || req.options.config_report.unwrap_or(false));
    // A hand-written config may name the prime tower's rib keys as Bambu Studio does.
    let given = with_bambu_tower_keys(&req.config);
    if !given.is_null() {
        if listed {
            config.gaps_follow_layer_height(&given, |key| given.get(key).is_some());
            report.invalid = config.apply_value_lenient(&crate::config::plate_value(&given))?;
            if !given.as_object().is_some_and(crate::config::names_wall_generator) {
                config.stock_walls();
            }
        } else {
            config = PrintConfig::from_value(&given)?;
        }
    }
    if listed && let Some(map) = given.as_object() {
        report.walls = Some(WallsNote::of_request(map, "the request"));
        let placeholders = crate::config::placeholder_keys(map);
        report.not_applied = map
            .keys()
            .filter(|k| !crate::config::is_used_key(k) && !placeholders.contains(k.as_str()))
            .cloned()
            .collect();
        report.not_applied.sort();
    }
    // A request with no printer settings slices on the engine's defaults; said here so a time is not read as one for
    // the printer. A warning only: the slice goes on, and strict does not refuse it.
    if listed && !carries_machine_settings(req) {
        report.warnings.push(SliceWarning {
            code: WarningCode::NoMachineProfile,
            message: NO_MACHINE_PROFILE.to_owned(),
            layer: None,
        });
    }
    // The objects' shared settings go over the config the same way: with the report a value the engine cannot use
    // leaves that setting as the config has it and is listed; without it the value refuses the config, naming its key.
    if let Some(over) = object_settings(req) {
        if listed {
            report.invalid.extend(config.apply_value_lenient(&over)?);
        } else {
            config.apply_value(&over)?;
            config.check()?;
        }
    }
    if strict && !report.is_empty() {
        return Err(Error::Config {
            key: "options.strict",
            reason: report.lines().join("; "),
        });
    }
    if let Some(f) = &req.options.flavor {
        config.gcode_flavor = GcodeFlavor::parse(f).ok_or_else(|| Error::Config {
            key: "options.flavor",
            reason: format!("unknown flavor {f}"),
        })?;
    }
    config.now = req
        .options
        .now_unix
        .map(|t| (t, req.options.now_offset_minutes.unwrap_or(0)));
    config.limits = req.options.machine_limits.unwrap_or_default();
    config.untrusted_gcode = !req.options.trusted_gcode.unwrap_or(false);
    config.layer_tops_exact =
        req.options.layer_tops_exact.unwrap_or(false) && req.options.layer_tops_mm.is_some();
    config.layer_tops_sliced = config.layer_tops_exact && req.options.layer_tops_sliced.unwrap_or(false);
    config
        .trusted_gcode_keys
        .clone_from(&req.options.stock_gcode_keys);
    let limits = config.limits;
    let issues = crate::preflight::clamp_config(&mut config, &limits);
    if crate::preflight::blocks(&issues) {
        return Err(Error::Blocked(crate::preflight::blocking_text(&issues)));
    }
    match req.options.engine.as_deref() {
        None | Some("sx") => Ok((config, issues, report)),
        Some("orca") => Err(Error::Unsupported("the orca engine")),
        Some(other) => Err(Error::Config {
            key: "options.engine",
            reason: format!("unknown engine {other}"),
        }),
    }
}

/// Prepares the session for a request: welds the plate and plans layers,
/// honoring `options.layerTopsMm`.
pub fn build_session(req: &SliceRequest, plate: &Plate, config: &PrintConfig) -> Result<SliceSession> {
    build_session_with(req, plate, config, &NoProgress)
}

/// [`build_session`] with progress: [`Stage::Layers`] at [`LAYERS_OBJECTS`] once the plate's objects are cut into
/// layers, before the plate checks that name thin and floating features. Stops with [`Error::Cancelled`] there once
/// `progress` asks.
fn build_session_with(
    req: &SliceRequest,
    plate: &Plate,
    config: &PrintConfig,
    progress: &dyn Progress,
) -> Result<SliceSession> {
    // The session's plan cuts the painted layers, the dearest part of a painted slice: a cancel stops that too.
    let (mut session, planned) = plan_session(req, plate, config, &|| progress.cancelled())?;
    if progress.cancelled() {
        return Err(Error::Cancelled);
    }
    progress.report(Stage::Layers, LAYERS_OBJECTS);
    if planned && let Some(w) = smart_layer_warning(plate) {
        session.push_warning(w);
    }
    set_collision_check(&mut session, plate, config, req.options.printer_id.as_deref());
    for k in req.plate.objects.iter().flat_map(|o| o.settings.keys()) {
        if !crate::config::is_object_key(k) {
            session.push_warning(SliceWarning {
                code: WarningCode::UnsupportedSetting,
                message: format!("{k} is not applied by this engine (object setting)"),
                layer: None,
            });
        }
    }
    // Features too thin for the walls are named, with the setting that would keep them.
    for w in session.thin_warnings(config) {
        session.push_warning(w);
    }
    // With support off, regions that cannot print without it are named.
    if !config.enable_support {
        for w in session.floating_warnings(config) {
            session.push_warning(w);
        }
    }
    if let Some(z) = &req.options.resume_z {
        if z.mode != "declare"
            || !z.z_mm.is_finite()
            || z.z_mm < 0.0
            || req.options.resume_from_layer.is_none_or(|r| r == 0)
        {
            return Err(Error::Config {
                key: "options.resumeZ",
                reason: "needs mode \"declare\", a zMm of 0 or more, and resumeFromLayer above 0".to_owned(),
            });
        }
        session.push_warning(SliceWarning {
            code: WarningCode::ManualStep,
            message: format!(
                "The G-code declares the nozzle at Z{:.3} (G92 Z). Move the nozzle to that height by hand before starting.",
                z.z_mm
            ),
            layer: None,
        });
    }
    if let Some(r) = req.options.resume_from_layer
        && r >= session.layer_count()
    {
        return Err(Error::Config {
            key: "options.resumeFromLayer",
            reason: format!(
                "layer {r} is past the last layer ({})",
                session.layer_count().saturating_sub(1)
            ),
        });
    }
    Ok(session)
}

/// The session of `plate` with its layers planned as a slice of `req` plans them: the request's layer tops, else
/// sleipnir's when its config asks for smart layer heights, else the height ranges', with the request's tool changes
/// on top ([`with_tool_changes`]). True with it when sleipnir planned them. Ends with [`Error::Cancelled`] once `stop`
/// says so while the painted layers are cut.
fn plan_session(
    req: &SliceRequest,
    plate: &Plate,
    config: &PrintConfig,
    stop: crate::paint::Stop<'_>,
) -> Result<(SliceSession, bool)> {
    let ranges: Vec<HeightRange> = req
        .options
        .height_ranges
        .iter()
        .flatten()
        .map(|r| HeightRange {
            z_from_mm: r.z_from_mm,
            z_to_mm: r.z_to_mm,
            settings: r.settings.clone(),
            objects: r.objects.clone(),
        })
        .collect();
    #[cfg(feature = "sleipnir")]
    let smart = crate::sleipnir::requested(&req.config);
    #[cfg(feature = "sleipnir")]
    let planned = match (&req.options.layer_tops_mm, smart) {
        (None, Some(mode)) => crate::sleipnir::plan(plate, config, mode),
        _ => None,
    };
    #[cfg(not(feature = "sleipnir"))]
    let (smart, planned): (Option<()>, Option<Vec<f64>>) = (None, None);
    let tops = req.options.layer_tops_mm.as_deref().or(planned.as_deref());
    // With sleipnir on, a plan that fails keeps `layer_height`; the ranges' layer heights plan only with it off.
    let mut session = SliceSession::with_plan(plate, config, tops, &ranges, smart.is_none(), stop)?;
    if let Some(changes) = req.options.tool_changes.as_deref().filter(|c| !c.is_empty()) {
        session = with_tool_changes(session, config, changes, |extra| {
            let all: Vec<HeightRange> = ranges.iter().cloned().chain(extra.iter().cloned()).collect();
            SliceSession::with_plan(plate, config, tops, &all, smart.is_none(), stop)
        })?;
    }
    Ok((session, planned.is_some()))
}

/// The warning for smart layer heights over layer heights objects set for themselves: the plan is one for the whole
/// plate, so an object's own `layer_height` is not used. Names each such object with its height; none when no object
/// sets one.
fn smart_layer_warning(plate: &Plate) -> Option<SliceWarning> {
    let own: Vec<String> = plate
        .objects
        .iter()
        .filter_map(|o| {
            let v = o.settings.get("layer_height")?;
            let h = v
                .as_f64()
                .or_else(|| v.as_str().and_then(|t| t.trim().parse::<f64>().ok()))?;
            Some(format!("{} {h} mm", o.name))
        })
        .collect();
    (!own.is_empty()).then(|| SliceWarning {
        code: WarningCode::UnsupportedSetting,
        message: format!(
            "Smart layer heights replace the layer heights objects set for themselves ({}).",
            own.join(", ")
        ),
        layer: None,
    })
}

/// Gives the session of `plate` what the collision check reads, as every slice of a plate has it: heimdall's model on a
/// by-object plate of two objects or more (the head, gantry and tool changer of the printer profile `printer_id`, else
/// of the settings' `printer_model`, else a generic head), and otherwise, on a plate of several objects or with zones
/// the printer keeps clear, what the report needs to name crossing paths and paths into those zones. [`check_paths`]
/// then checks each layer range's paths, and [`collision_report`] reads the hits.
pub fn set_collision_check(
    session: &mut SliceSession,
    plate: &Plate,
    config: &PrintConfig,
    printer_id: Option<&str>,
) {
    let zones = crate::collide::plate::zones(config);
    let kinds: Vec<u8> = zones.iter().map(|z| z.0).collect();
    if let Some(m) = collide_model(printer_id, plate, config, session, kinds.clone()) {
        session.set_collide(Arc::new(m));
    } else if plate.objects.len() > 1 || !kinds.is_empty() {
        // no model (by layer, or one object): paths may still cross, and print paths may enter a keep-out zone
        #[allow(clippy::cast_possible_truncation, reason = "plate positions in mm")]
        let objects = session
            .footprints()
            .iter()
            .map(|f| crate::collide::MetaObject {
                id: f.id.clone(),
                height: 0.0,
                center: [f.center[0] as f32, f.center[1] as f32],
            })
            .collect();
        session.set_collide_meta(crate::collide::Meta {
            objects,
            zones: kinds,
            ..crate::collide::Meta::default()
        });
    }
}

/// What every slice does to a layer range's paths once they are cut: on a plate printed by layer, a join of a solid
/// surface that would cross another path stays a travel; then, on a session given the check
/// ([`set_collision_check`]), the paths are checked for crossings between objects, paths into keep-out zones and, by
/// object, the head and gantry, into `out.collisions`.
pub fn check_paths(session: &SliceSession, config: &PrintConfig, out: &mut SliceOutput) {
    if !config.print_by_object() {
        crate::collide::plate::drop_crossing_joins(out);
    }
    if session.collide_meta().is_some() {
        let zones = crate::collide::plate::zones(config);
        let found = crate::collide::plate::check(
            out,
            &zones,
            !config.print_by_object(),
            config.nozzle_diameter,
            crate::zoneroute::Router::of(config).as_ref(),
        );
        out.collisions.merge(found);
        // Objects sliced together whose areas overlap print as one region: no paths of theirs cross, and the overlap
        // prints once, so it is a note ([`overlap_notes`]), not a collision.
        if !config.print_by_object() {
            let slices = |i: u32| session.print_layer_slices(i);
            let found = crate::collide::plate::overlaps(out, &slices, config.nozzle_diameter);
            out.overlaps.merge(found);
        }
    }
}

/// The notes for objects sliced together that overlap (`SliceOutput::overlaps`), one per pair with the layers they
/// overlap on: the later object on the plate first, then the one whose part the overlap prints as. `objects` are the
/// plate's footprints (`SliceOutput::objects`).
pub fn overlap_notes(
    overlaps: &crate::collide::Hits,
    objects: &[crate::output::ObjectFootprint],
) -> Vec<SliceWarning> {
    overlaps
        .0
        .iter()
        .map(|h| {
            let name = |i: u32| crate::preflight::name_of(objects, i as usize);
            let layers = if h.last_layer > h.first.layer {
                format!("layers {} to {}", h.first.layer + 1, h.last_layer + 1)
            } else {
                format!("layer {}", h.first.layer + 1)
            };
            SliceWarning {
                code: WarningCode::ObjectsOverlap,
                message: format!(
                    "{} overlaps {} on {layers}; the overlap prints once, as part of {}.",
                    name(h.mover),
                    name(h.obstacle),
                    name(h.obstacle)
                ),
                layer: Some(h.first.layer),
            }
        })
        .collect()
}

/// heimdall's model of a by-object plate with two objects or more: the plate's objects (before any shrinkage
/// compensation, a fraction of a percent the head's 2 mm margin covers), the printer and the session's
/// filament map.
fn collide_model(
    printer_id: Option<&str>,
    plate: &Plate,
    config: &PrintConfig,
    session: &SliceSession,
    zones: Vec<u8>,
) -> Option<crate::collide::Model> {
    if !config.print_by_object() {
        return None;
    }
    let printable: Vec<&PlateObject> = plate
        .objects
        .iter()
        .filter(|o| o.mesh.parts.iter().any(|p| !p.triangles.is_empty()))
        .collect();
    if printable.len() < 2 {
        return None;
    }
    Some(crate::collide::Model::new(
        &printable,
        config,
        printer_id,
        session.filament_map(),
        session.could_print_by_layer(config),
        zones,
    ))
}

/// heimdall's plate check of a request ([`crate::collide::check`]): what a slice of `req` would be refused for on a
/// by-object plate, worked out from the objects' footprints without slicing them. The collisions and fixes are the
/// slice report's own; each comes with how sure it is, and what only the slice can check is listed. Empty where a
/// slice has no collision model to walk either (a plate printed by layer, or with fewer than two objects).
pub fn check_plate(
    req: &SliceRequest,
    meshes: &dyn Fn(&str) -> Result<Arc<Mesh>>,
) -> Result<crate::collide::check::PlateCheck> {
    check_plate_until(req, meshes, &|| false)
}

/// [`check_plate`], ending with [`Error::Cancelled`] once `stop` says so: it is read before the walk, and between
/// objects, bands of layers and moves in it, so a check nobody waits for any more lets go of the pool within one move
/// of each object it is walking. The first stop holds: a `stop` that takes it back later still ends the check, so moves
/// it skipped never pass for a clear plate. A check that is not stopped answers as [`check_plate`] does.
pub fn check_plate_until(
    req: &SliceRequest,
    meshes: &dyn Fn(&str) -> Result<Arc<Mesh>>,
    asked: &(dyn Fn() -> bool + Sync),
) -> Result<crate::collide::check::PlateCheck> {
    check_plate_counted(req, meshes, asked).map(|(check, _)| check)
}

/// [`check_plate_until`] with how much work the check did: how many triangles of the objects' surfaces its walks read.
/// Only a build with debug assertions (the tests') keeps the count; a release build answers 0.
#[doc(hidden)]
pub fn check_plate_counted(
    req: &SliceRequest,
    meshes: &dyn Fn(&str) -> Result<Arc<Mesh>>,
    asked: &(dyn Fn() -> bool + Sync),
) -> Result<(crate::collide::check::PlateCheck, u64)> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let said = AtomicBool::new(false);
    // `asked` is still read every time, so a caller can count the reads.
    let latched = || {
        if asked() {
            said.store(true, Ordering::Relaxed);
        }
        said.load(Ordering::Relaxed)
    };
    let stop: &(dyn Fn() -> bool + Sync) = &latched;
    let timer = crate::platform::Timer::start();
    let (config, issues) = request_config_checked(req)?;
    let mut plate = build_plate(req, meshes)?;
    let (shared, lone_nozzle) = plate_settings_of(&mut plate, &config)?;
    let (config, _) = with_plate_settings(config, issues, &shared, lone_nozzle)?;
    if stop() {
        return Err(Error::Cancelled);
    }
    let (session, _) = plan_session(req, &plate, &config, stop)?;
    if stop() {
        return Err(Error::Cancelled);
    }
    let zones = crate::collide::plate::zones(&config)
        .iter()
        .map(|z| z.0)
        .collect();
    let model = collide_model(
        req.options.printer_id.as_deref(),
        &plate,
        &config,
        &session,
        zones,
    );
    let (mut out, reads) = match model {
        Some(mut model) if !session.is_interleaved() => {
            // The settings a slice runs with: the request's, on the session's filament map.
            let mut run = session.mapped_config(&config);
            if !run.variant_sources.is_empty() {
                let _ = run.to_mut().refresh_variants()?;
            }
            let check = crate::collide::check::run(&session, &mut model, &run, stop)?;
            (check, model.reads())
        }
        _ => (crate::collide::check::PlateCheck::default(), 0),
    };
    out.micros = timer.micros();
    Ok((out, reads))
}

/// Packs every object of a request's plate on the bed ([`PlatePlacement::Arrange`], [`crate::arrange`]) and writes
/// the layout into `req`: each placed object's transform, and the placement back to [`PlatePlacement::Center`]. Objects
/// with no room keep their transforms and are listed in the report's `notFit`, so a host refuses a slice of the plate.
/// Printing by object, the layout gets heimdall's plate check ([`check_plate`]). While the check is sure of a strike,
/// the plate is laid out again (at most [`ARRANGE_RETRIES`] times) with the objects spaced wider by the push the
/// check asks for, and, when two objects or more stand taller than the gantry rod, those in lanes of their own across
/// the bed; the layout with the fewest sure strikes is kept, the first of equals. `meshes` is asked for each mesh once.
#[cfg(feature = "import")]
pub fn arrange_request(
    req: &mut SliceRequest,
    meshes: &dyn Fn(&str) -> Result<Arc<Mesh>>,
) -> Result<crate::arrange::Arrangement> {
    arrange_request_with(req, meshes, &mut |_| {})
}

/// [`arrange_request`], handing `first` the plate's first layout once, before the plate check runs on it (by layer,
/// the layout itself), so a host can show it at once. With [`ArrangeSpec::new_plates`] the objects with no room are
/// then laid out on new, empty plates ([`crate::arrange::Arrangement::plates`]): each as an arrange of the objects
/// still left lays it out, until none is left or no empty bed takes one.
#[cfg(feature = "import")]
pub fn arrange_request_with(
    req: &mut SliceRequest,
    meshes: &dyn Fn(&str) -> Result<Arc<Mesh>>,
    first: &mut dyn FnMut(&crate::arrange::Arrangement),
) -> Result<crate::arrange::Arrangement> {
    let held = std::cell::RefCell::new(std::collections::HashMap::<String, Arc<Mesh>>::new());
    let get = |id: &str| -> Result<Arc<Mesh>> {
        if let Some(m) = held.borrow().get(id) {
            return Ok(m.clone());
        }
        let m = meshes(id)?;
        held.borrow_mut().insert(id.to_owned(), m.clone());
        Ok(m)
    };
    // The report names an object without an id as the plate does, and the lookups below go by that name.
    for (i, o) in req.plate.objects.iter_mut().enumerate() {
        if o.id.is_empty() {
            o.id = unnamed_id(i);
        }
    }
    let spec = req.plate.arrange.clone().unwrap_or_default();
    let mut left = req.clone();
    let mut report = arrange_one(req, &get, first)?;
    if !spec.new_plates {
        return Ok(report);
    }
    let mut rest: Vec<String> = report
        .not_fit
        .iter()
        .filter(|n| n.reason == "no_room")
        .map(|n| n.id.clone())
        .collect();
    let next = ArrangeSpec {
        keep: Vec::new(),
        new_plates: false,
        ..spec
    };
    while !rest.is_empty() {
        left.plate.objects.retain(|o| rest.contains(&o.id));
        left.plate.arrange = Some(next.clone());
        let mut plate = left.clone();
        let r = arrange_one(&mut plate, &get, &mut |_| {})?;
        if r.objects.is_empty() {
            break;
        }
        rest = r
            .not_fit
            .iter()
            .filter(|n| n.reason == "no_room")
            .map(|n| n.id.clone())
            .collect();
        report.plates.push(crate::arrange::PlateLayout {
            objects: r.objects,
            order: r.order,
            check: r.check,
        });
    }
    Ok(report)
}

/// One plate of [`arrange_request_with`].
#[cfg(feature = "import")]
fn arrange_one(
    req: &mut SliceRequest,
    get: &dyn Fn(&str) -> Result<Arc<Mesh>>,
    first: &mut dyn FnMut(&crate::arrange::Arrangement),
) -> Result<crate::arrange::Arrangement> {
    use crate::collide::check::{Certainty, PlateCheck};
    let spec = req.plate.arrange.clone().unwrap_or_default();
    if let Some(id) = spec
        .keep
        .iter()
        .find(|id| !req.plate.objects.iter().any(|o| &o.id == *id))
    {
        return Err(Error::Config {
            key: "plate.arrange.keep",
            reason: format!("the plate has no object {id}"),
        });
    }
    req.plate.placement = PlatePlacement::Center;
    let (config, _) = request_config_checked(req)?;
    let plate = build_plate(req, get)?;
    let set = |req: &mut SliceRequest, transforms: &[[f64; 16]]| {
        for (o, t) in req.plate.objects.iter_mut().zip(transforms) {
            o.transform = Some(t.to_vec());
        }
    };
    let (transforms, report) = crate::arrange::arrange(&plate, &config, &spec, false, 0.0)?;
    set(req, &transforms);
    first(&report);
    if !config.print_by_object() || !report.not_fit.is_empty() {
        return Ok(report);
    }
    // The sure strikes of a check, and the widest push those between objects ask for.
    let sure = |c: &PlateCheck| -> (usize, f64) {
        c.collisions
            .iter()
            .zip(&c.certainty)
            .filter(|(c, s)| c.severity == crate::collide::Severity::Hit && **s == Certainty::Sure)
            .fold((0, 0.0_f64), |(n, push), (c, _)| {
                (n + 1, push.max(f64::from(c.push_mm)))
            })
    };
    // The check of the layout in `req`, and when it is sure of a strike, the check in another print order when that is
    // sure of fewer: the check's own one-click new order when it clears every sure strike, and the order that prints the
    // objects taller than the gantry rod after the low ones their gantry passes over.
    let tall_last = crate::arrange::tall_last(&plate, &config);
    let judge = |req: &SliceRequest| -> Result<(PlateCheck, usize, f64, Vec<String>)> {
        let check = check_plate(req, get)?;
        let (n, push) = sure(&check);
        let sure_ones: Vec<u32> = check
            .collisions
            .iter()
            .zip(&check.certainty)
            .enumerate()
            .filter(|(_, (c, s))| c.severity == crate::collide::Severity::Hit && **s == Certainty::Sure)
            .filter_map(|(i, _)| u32::try_from(i).ok())
            .collect();
        let fix = check.fixes.iter().find_map(|f| {
            (f.kind == crate::collide::report::FixKind::Reorder
                && f.one_click
                && !f.order.is_empty()
                && sure_ones.iter().all(|i| f.clears.contains(i)))
            .then(|| f.order.clone())
        });
        let mut best = (check, n, push, Vec::new());
        if n == 0 {
            return Ok(best);
        }
        let orders = fix.into_iter().chain(tall_last.clone());
        for order in orders {
            let mut again = req.clone();
            in_order(&mut again.plate.objects, &order);
            let other = check_plate(&again, get)?;
            let (m, push_m) = sure(&other);
            if m < best.1 {
                best = (other, m, push_m, order);
            }
        }
        Ok(best)
    };
    let (check, mut strikes, mut push, order) = judge(req)?;
    let mut best = (transforms, report, check, strikes, order);
    let lanes = crate::arrange::has_tall(&plate, &config);
    let mut more = 0.0;
    for _ in 0..ARRANGE_RETRIES {
        if strikes == 0 {
            break;
        }
        more += push.max(1.0) + 1.0;
        let (t, r) = crate::arrange::arrange(&plate, &config, &spec, lanes, more)?;
        if !r.not_fit.is_empty() {
            break;
        }
        set(req, &t);
        let (c, n, p, order) = judge(req)?;
        (strikes, push) = (n, p);
        if strikes < best.3 {
            best = (t, r, c, strikes, order);
        }
    }
    let (transforms, mut report, check, _, order) = best;
    set(req, &transforms);
    if !order.is_empty() {
        in_order(&mut req.plate.objects, &order);
    }
    report.order = order;
    report.check = Some(check);
    Ok(report)
}

/// `objects` in the print order `order` (object ids); objects it does not name keep their places after it.
#[cfg(feature = "import")]
fn in_order(objects: &mut [ObjectSpec], order: &[String]) {
    let rank = |o: &ObjectSpec| order.iter().position(|id| id == &o.id).unwrap_or(order.len());
    objects.sort_by_key(rank);
}

/// How many more layouts [`arrange_request`] tries while the plate check is sure of a strike.
#[cfg(feature = "import")]
const ARRANGE_RETRIES: usize = 3;

/// The collision report of a sliced request: `hits` from its layer ranges, the layers' seconds and the start before
/// them as the finished file reads them. Empty on a plate without a collision model.
pub fn collision_report(
    meta: Option<&crate::collide::Meta>,
    hits: &crate::collide::Hits,
    layer_s: &[f32],
    prepare_s: f64,
) -> crate::collide::report::Report {
    let Some(meta) = meta else {
        return crate::collide::report::Report::default();
    };
    let layer_s: Vec<f64> = layer_s.iter().map(|&t| f64::from(t)).collect();
    crate::collide::report(meta, &hits.0, &layer_s, prepare_s)
}

/// Slices one layer range of a prepared request and writes its G-code to
/// `w`: the range's part of the whole file (the start sequence with the
/// first range, the end with the last), honoring `options.resumeFromLayer`.
/// Ranges of a full split concatenate to the same bytes as one range.
pub fn slice_shard(
    req: &SliceRequest,
    session: &SliceSession,
    config: &PrintConfig,
    layers: Range<u32>,
    progress: &dyn Progress,
    w: &mut impl std::io::Write,
) -> Result<(SliceOutput, GcodeStats)> {
    let out = slice_shard_paths(req, session, config, layers, progress)?;
    let stats = emit_shard(req, session, config, &out, progress, w)?;
    Ok((out, stats))
}

/// The paths of a layer range, with the resume height checked against them ([`slice_shard`] without the G-code).
fn slice_shard_paths(
    req: &SliceRequest,
    session: &SliceSession,
    config: &PrintConfig,
    layers: Range<u32>,
    progress: &dyn Progress,
) -> Result<SliceOutput> {
    let mut out = session.slice_range_with(config, layers, progress)?;
    if progress.cancelled() {
        return Err(Error::Cancelled);
    }
    check_paths(session, config, &mut out);
    if let Some(z) = req.options.resume_z.as_ref().map(|z| z.z_mm)
        && req.options.resume_from_layer.is_some_and(|r| r > 0)
    {
        // An overstated Z sends the nozzle down into the part: the declared height
        // cannot exceed what the printer can reach or what was sliced.
        let cap = config.printable_height.min(f64::from(out.plate_top_z));
        if !z.is_finite() || z < 0.0 || z > cap + 1e-6 {
            return Err(Error::Blocked(format!(
                "the declared Z of {z} mm is outside 0 to {cap:.2} mm (the part and printer height)"
            )));
        }
    }
    Ok(out)
}

/// The G-code of the paths [`slice_shard_paths`] made ([`slice_shard`] after the paths).
fn emit_shard(
    req: &SliceRequest,
    session: &SliceSession,
    config: &PrintConfig,
    out: &SliceOutput,
    progress: &dyn Progress,
    w: &mut impl std::io::Write,
) -> Result<GcodeStats> {
    let opts = EmitOptions {
        resume_from_layer: req.options.resume_from_layer.filter(|&r| r > 0),
        resume_z_mm: req.options.resume_z.as_ref().map(|z| z.z_mm),
        layer_gcode: layer_gcode(req.options.layer_gcode.as_deref().unwrap_or(&[]), session)?,
    };
    progress.report(Stage::Gcode, 0.0);
    let stats = emit_gcode_with(out, config, config.gcode_flavor, &opts, w)?;
    progress.report(Stage::Gcode, 1.0);
    Ok(stats)
}

/// Layer G-code (a request's `layerGcode`, or the marks [`load_3mf_layer_gcode`] reads from a project) on the
/// session's layers, as [`crate::EmitOptions::layer_gcode`] takes it. An entry by height goes on the first layer whose
/// top reaches it (the last layer when none does), and of several by height on one layer the last one stays, as a
/// layer holds one mark; entries by layer index are kept as given and come first. On a plate printed by object, a
/// pause or color change by height goes on each object's first layer that reaches it, so every object stops there.
///
/// # Errors
/// [`Error::Config`] for an entry with neither a layer nor a height, or with a negative height.
pub fn layer_gcode(
    specs: &[LayerGcodeSpec],
    session: &SliceSession,
) -> Result<Vec<crate::gcode::LayerGcode>> {
    let bad = |i: usize, reason: &str| Error::Config {
        key: "options.layerGcode",
        reason: format!("entry {i} {reason}"),
    };
    let tops = if specs.iter().any(|g| g.z_mm.is_some()) {
        session.layer_tops()
    } else {
        Vec::new()
    };
    // Where each object's layers start on a plate printed by object: the next object starts from the bottom again.
    let objects: Vec<usize> = std::iter::once(0)
        .chain(tops.windows(2).enumerate().filter_map(|(i, w)| match w {
            [below, top] if top < below => Some(i + 1),
            _ => None,
        }))
        .chain(std::iter::once(tops.len()))
        .collect();
    let mut out = Vec::with_capacity(specs.len());
    let mut by_height: BTreeMap<u32, crate::gcode::LayerGcode> = BTreeMap::new();
    for (i, g) in specs.iter().enumerate() {
        let make = |layer: u32| crate::gcode::LayerGcode {
            layer,
            kind: g.kind.clone(),
            gcode: g.gcode.clone(),
        };
        match (g.layer, g.z_mm) {
            (Some(l), None) => out.push(make(l)),
            (None, Some(z)) if z.is_finite() && z >= 0.0 => {
                #[allow(clippy::cast_possible_truncation, reason = "layer tops are f32")]
                let reaches = |&t: &f32| t >= (z - 1e-4) as f32;
                let mut at: Vec<usize> = if matches!(g.kind.as_str(), "pause" | "color_change") {
                    objects
                        .windows(2)
                        .filter_map(|w| match w {
                            [from, to] => tops.get(*from..*to)?.iter().position(reaches).map(|i| from + i),
                            _ => None,
                        })
                        .collect()
                } else {
                    tops.iter().position(reaches).into_iter().collect()
                };
                if at.is_empty() {
                    at.push(tops.len().saturating_sub(1));
                }
                for at in at {
                    let at = u32::try_from(at).unwrap_or(u32::MAX);
                    by_height.insert(at, make(at));
                }
            }
            (None, Some(_)) => return Err(bad(i, "needs a zMm of 0 or more")),
            _ => return Err(bad(i, "needs one of layer and zMm")),
        }
    }
    out.extend(by_height.into_values());
    Ok(out)
}

/// Renders a custom G-code template (the placeholder language of start, end,
/// layer change and tool change G-code) with the variables of a sliced plate,
/// at layer `layer` of `out`. For previews of a profile's G-code and for tests.
pub fn render_gcode_template(
    config: &PrintConfig,
    out: &SliceOutput,
    template: &str,
    layer: u32,
) -> std::result::Result<String, String> {
    let mut ctx = crate::customgcode::context(config, out);
    ctx.set_num("layer_num", f64::from(layer));
    let z = out
        .layers
        .iter()
        .find(|l| l.index == layer)
        .map_or(0.0, |l| f64::from(l.z));
    ctx.set_num("layer_z", z);
    crate::template::render(template, &ctx)
}

/// Runs a whole request: plate, slice (in `options.shards` ranges), G-code,
/// preview and the report.
pub fn run_request(req: &SliceRequest, meshes: &dyn Fn(&str) -> Result<Arc<Mesh>>) -> Result<SliceRun> {
    run_request_with(req, meshes, &NoProgress)
}

/// [`run_request`] with progress: [`Stage::Layers`] while the session is prepared ([`prepare_with`]), stage reports
/// from slicing, then [`Stage::Gcode`] and [`Stage::Preview`] as each layer range is written.
/// Fractions are per stage and per range, from 0 to 1.
pub fn run_request_with(
    req: &SliceRequest,
    meshes: &dyn Fn(&str) -> Result<Arc<Mesh>>,
    progress: &dyn Progress,
) -> Result<SliceRun> {
    let timer = Timer::start();
    let prepared = prepare_with(req, meshes, progress)?;
    run_prepared_timed(req, Held::Owned(Box::new(prepared)), progress, &timer)
}

/// The session a run slices: one a host keeps for later runs, or a one-shot run's own, which it sheds once its last
/// layer range is cut ([`SliceSession::shed`]).
enum Held<'a> {
    Kept(&'a Prepared),
    Owned(Box<Prepared>),
}

impl Held<'_> {
    fn get(&self) -> &Prepared {
        match self {
            Held::Kept(p) => p,
            Held::Owned(p) => p,
        }
    }
}

/// A request's plate made into a session ([`build_session`]): the part of a slice a host may keep and slice again
/// with ([`run_prepared`]) while [`session_key`] stays the same.
pub struct Prepared {
    session: SliceSession,
    /// The objects' own settings that are the plate's: a lone object's, or those every object carries alike (see
    /// [`plate_settings_of`]); null otherwise.
    plate_settings: serde_json::Value,
    /// The extruder whose nozzle a lone object prints with when it is not the first one's size.
    lone_nozzle: Option<usize>,
    /// Each object's own settings from its file and the request, by name, with the extruder whose nozzle it prints
    /// with when that is not the first one's size ([`object_setting_issues`]).
    object_settings: Vec<(String, serde_json::Value, Option<usize>)>,
}

impl Prepared {
    /// The prepared session.
    pub fn session(&self) -> &SliceSession {
        &self.session
    }

    /// Lets go of what a later run on this session works out again (the shell rule's entries and the seam plan),
    /// keeping what preparing it built (its parts and layer plan), so a host that keeps it can make room before it
    /// prepares another. A later run gives the same bytes, a little slower than on a whole session and much faster
    /// than on a new one.
    pub fn lighten(&mut self) {
        self.session.lighten();
    }

    /// How much work the collision walks of the slices run on this session have done ([`crate::collide::Work`]). Only
    /// a build with debug assertions (the tests') keeps the counts; a release build answers 0 throughout.
    #[doc(hidden)]
    pub fn collide_work(&self) -> crate::collide::Work {
        self.session
            .collide()
            .map_or_else(crate::collide::Work::default, crate::collide::Model::work)
    }
}

/// Prepares `req`'s session ([`build_plate`], then [`build_session`]).
pub fn prepare(req: &SliceRequest, meshes: &dyn Fn(&str) -> Result<Arc<Mesh>>) -> Result<Prepared> {
    prepare_with(req, meshes, &NoProgress)
}

/// How far into [`Stage::Layers`] a slice is once the plate is built, once its objects are cut into layers, and once
/// its session is ready (the plate checks for thin and floating features are done). The rest of the stage is the
/// whole-object plans worked out before the first contour (see `SliceSession`). Roughly as the time goes on a big
/// model.
const LAYERS_PLATE: f32 = 0.05;
/// See [`LAYERS_PLATE`].
const LAYERS_OBJECTS: f32 = 0.2;
/// See [`LAYERS_PLATE`].
const LAYERS_SESSION: f32 = 0.5;

/// [`prepare`] with progress: [`Stage::Layers`] from 0 as the plate and its session are built, so a host shows a
/// slice moving before its first contour. Stops with [`Error::Cancelled`] between the steps once `progress` asks.
pub fn prepare_with(
    req: &SliceRequest,
    meshes: &dyn Fn(&str) -> Result<Arc<Mesh>>,
    progress: &dyn Progress,
) -> Result<Prepared> {
    progress.report(Stage::Layers, 0.0);
    let (config, issues) = request_config_checked(req)?;
    let mut plate = build_plate(req, meshes)?;
    if progress.cancelled() {
        return Err(Error::Cancelled);
    }
    progress.report(Stage::Layers, LAYERS_PLATE);
    // Each object's own settings, read before any that are the plate's go into its config: a value the engine cannot
    // use is still named with its object.
    let object_settings = plate
        .objects
        .iter()
        .filter(|o| !o.settings.is_null())
        .map(|o| {
            Ok((
                o.name.clone(),
                o.settings.clone(),
                crate::session::object_nozzle(o, &config)?,
            ))
        })
        .collect::<Result<_>>()?;
    let (plate_settings, lone_nozzle) = plate_settings_of(&mut plate, &config)?;
    let (config, _) = with_plate_settings(config, issues, &plate_settings, lone_nozzle)?;
    let session = build_session_with(req, &plate, &config, progress)?;
    if progress.cancelled() {
        return Err(Error::Cancelled);
    }
    progress.report(Stage::Layers, LAYERS_SESSION);
    Ok(Prepared {
        session,
        plate_settings,
        lone_nozzle,
        object_settings,
    })
}

/// The request's config ([`request_config_checked`]) with the objects' own settings that are the plate's
/// ([`plate_settings_of`]: a lone object's, or those every object carries alike, from their project file and the
/// request) over it: they set what the plate prints with, layer heights and support included. Objects whose settings
/// differ each slice with their own (see `SliceSession`).
fn with_plate_settings(
    mut config: PrintConfig,
    mut config_issues: Vec<crate::preflight::Issue>,
    plate_settings: &serde_json::Value,
    lone_nozzle: Option<usize>,
) -> Result<(PrintConfig, Vec<crate::preflight::Issue>)> {
    // A lone object on a nozzle of another size than the first prints the plate with that nozzle's settings.
    if let Some(e) = lone_nozzle {
        config = config.for_nozzle(e)?;
    }
    if !plate_settings.is_null() {
        // As the request's own settings go in: a value the engine cannot use leaves that setting as the config has it.
        config.apply_value_lenient(plate_settings)?;
        let limits = config.limits;
        let issues = crate::preflight::clamp_config(&mut config, &limits);
        if crate::preflight::blocks(&issues) {
            return Err(Error::Blocked(crate::preflight::blocking_text(&issues)));
        }
        config_issues.extend(issues);
    }
    Ok((config, config_issues))
}

/// The objects' own settings that are the plate's, with the extruder whose nozzle a lone object prints with when not
/// the first one's size: a lone object's settings, or the settings every object of the plate carries alike. Those go
/// into the plate's config, as `sx slice` folds the settings a project's objects share into the plate's, and each
/// object's are cleared, so the plate slices as one: one session plans every object's support, keeping it clear of
/// the objects beside it. Null and none when the objects' settings differ (each then slices with its own, see
/// `SliceSession`), when none carries any, or when an object prints with a nozzle of another size than the first
/// (its session takes that nozzle's settings before its own).
fn plate_settings_of(plate: &mut Plate, config: &PrintConfig) -> Result<(serde_json::Value, Option<usize>)> {
    if let [o] = plate.objects.as_slice() {
        return Ok((o.settings.clone(), crate::session::object_nozzle(o, config)?));
    }
    let Some(first) = plate.objects.first().filter(|o| !o.settings.is_null()) else {
        return Ok((serde_json::Value::Null, None));
    };
    if plate.objects.iter().any(|o| o.settings != first.settings) {
        return Ok((serde_json::Value::Null, None));
    }
    for o in &plate.objects {
        if crate::session::object_nozzle(o, config)?.is_some() {
            return Ok((serde_json::Value::Null, None));
        }
    }
    let shared = first.settings.clone();
    for o in &mut plate.objects {
        o.settings = serde_json::Value::Null;
    }
    Ok((shared, None))
}

/// The values in objects' own settings (`(name, settings, nozzle)` each) that the engine cannot use over `config`
/// (over its nozzle's settings when it prints with another size than the first), each with
/// its object's name; each object then slices with the rest of its settings. With `listed` false the first refuses the
/// slice instead, naming the key and the object, as a value in the request's config does ([`request_config_report`]).
pub fn object_setting_issues(
    config: &PrintConfig,
    objects: &[(String, serde_json::Value, Option<usize>)],
    listed: bool,
) -> Result<Vec<crate::config::ConfigIssue>> {
    let mut out = Vec::new();
    for (name, settings, nozzle) in objects {
        let mut c = match nozzle {
            Some(e) => config.for_nozzle(*e)?,
            None => config.clone(),
        };
        if listed {
            for mut issue in c.apply_value_lenient(settings)? {
                issue.object = Some(name.clone());
                out.push(issue);
            }
        } else if let Err(e) = c.apply_value(settings).and_then(|()| c.check()) {
            return Err(match e {
                Error::Config { key, reason } => Error::Config {
                    key,
                    reason: format!("{reason} (object '{name}')"),
                },
                other => other,
            });
        }
    }
    Ok(out)
}

/// [`run_request_with`] on a session prepared before ([`prepare`]), for a request with the same [`session_key`]:
/// the same bytes as a fresh run. The session keeps what slicing works out (shells, bridges, support and the
/// other plans), so a second run on it does less.
pub fn run_prepared(req: &SliceRequest, prepared: &Prepared, progress: &dyn Progress) -> Result<SliceRun> {
    run_prepared_timed(req, Held::Kept(prepared), progress, &Timer::start())
}

fn run_prepared_timed(
    req: &SliceRequest,
    mut held: Held<'_>,
    progress: &dyn Progress,
    timer: &Timer,
) -> Result<SliceRun> {
    if let Held::Owned(p) = &mut held {
        p.session.set_one_shot();
    }
    let (config, config_issues, mut config_report) = request_config_report(req)?;
    // Objects that slice with their own settings: a value the engine cannot use is named with its object.
    let strict = req.options.strict.unwrap_or(false);
    let listed = cfg!(not(target_arch = "wasm32")) && (strict || req.options.config_report.unwrap_or(false));
    for issue in object_setting_issues(&config, &held.get().object_settings, listed)? {
        // A lone object's request settings are listed once, with the config's.
        if !config_report
            .invalid
            .iter()
            .any(|i| i.key == issue.key && i.value == issue.value)
        {
            config_report.invalid.push(issue);
        }
    }
    if strict && !config_report.is_empty() {
        return Err(Error::Config {
            key: "options.strict",
            reason: config_report.lines().join("; "),
        });
    }
    let (mut config, mut config_issues) = with_plate_settings(
        config,
        config_issues,
        &held.get().plate_settings,
        held.get().lone_nozzle,
    )?;
    let session = &held.get().session;
    if !config.variant_sources.is_empty() {
        config = session.mapped_config(&config).into_owned();
        for issue in config.refresh_variants()? {
            if !config_issues.contains(&issue) {
                config_issues.push(issue);
            }
        }
    }
    let n = session.layer_count();
    let shards = req.options.shards.unwrap_or(1).clamp(1, n.max(1));
    let want_gcode = req.options.emit_gcode.unwrap_or(true);
    let want_preview = req.options.emit_preview.unwrap_or(true);
    let mut run = SliceRun::default();
    let mut chunks = Vec::new();
    let mut report = SliceReport {
        schema_version: SCHEMA_VERSION,
        engine: "sx".to_owned(),
        layer_count: n,
        filament_map: session.filament_map().map(FilamentMapReport::from),
        ..SliceReport::default()
    };
    let mut tools = 1usize;
    let (thumb_specs, thumb_skipped) = crate::thumbnail::specs(&config);
    let given = match &req.options.thumbnail {
        Some(t) => Some(
            crate::thumbnail::base64_decode(&t.rgba)
                .and_then(|b| crate::thumbnail::Thumb::new(t.width, t.height, b))
                .ok_or_else(|| Error::Config {
                    key: "options.thumbnail",
                    reason: "expected width, height and RGBA bytes as base64".to_owned(),
                })?,
        ),
        None => None,
    };
    let mut renderer: Option<crate::thumbnail::Renderer> = None;
    let resume_at = req.options.resume_from_layer.filter(|&r| r > 0).unwrap_or(0);
    let mut extras: Vec<(u32, crate::extras::LayerExtras)> = Vec::new();
    let mut hits = crate::collide::Hits::default();
    // The travels the G-code writer wrote into a keep-out zone, over every range, and the plate's object count.
    let mut written_travels = Vec::new();
    let mut plate_objects = 0u32;
    // Objects sliced together that overlap, over every range, and the plate's objects that name them.
    let mut overlaps = crate::collide::Hits::default();
    let mut overlap_objects = Vec::new();
    let mut feature_use = FeatureUse::default();
    let draw = want_gcode && given.is_none() && !thumb_specs.is_empty();
    for s in 0..shards {
        if progress.cancelled() {
            return Err(Error::Cancelled);
        }
        let lo = n * s / shards;
        let hi = n * (s + 1) / shards;
        let mut sink = Vec::new();
        let target: &mut Vec<u8> = if want_gcode { &mut run.gcode } else { &mut sink };
        let before = target.len();
        let mut out = slice_shard_paths(req, &held.get().session, &config, lo..hi, progress)?;
        if s + 1 == shards
            && let Held::Owned(p) = &mut held
        {
            p.session.shed();
        }
        let session = &held.get().session;
        hits.merge(std::mem::take(&mut out.collisions));
        if !out.overlaps.is_empty() {
            overlaps.merge(std::mem::take(&mut out.overlaps));
            overlap_objects.clone_from(&out.objects);
        }
        feature_use.add(&out);
        let drawing = if draw {
            let side = thumb_specs
                .iter()
                .map(|t| t.width.max(t.height))
                .max()
                .unwrap_or(64);
            Some(renderer.get_or_insert_with(|| {
                crate::thumbnail::Renderer::new(
                    out.plate_bounds,
                    out.plate_top_z,
                    side,
                    crate::thumbnail::filament_color(&config),
                )
            }))
        } else {
            None
        };
        // The G-code, the preview and the thumbnail are written from the same paths at the same time.
        let (stats, preview) = crate::par::join(
            || emit_shard(req, session, &config, &out, progress, &mut *target),
            || {
                crate::par::join(
                    || want_preview.then(|| preview_buffers(&out)),
                    || {
                        if let Some(r) = drawing {
                            r.add(&out);
                        }
                    },
                )
                .0
            },
        );
        let mut stats = stats?;
        written_travels.append(&mut stats.zone_travels);
        plate_objects = u32::try_from(out.objects.len()).unwrap_or(u32::MAX);
        if want_gcode && want_preview {
            let text = String::from_utf8_lossy(target.get(before..).unwrap_or(&[]));
            let parsed = crate::extras::parse(&out, &config, resume_at, &text);
            extras.extend(out.layers.iter().map(|l| l.index).zip(parsed));
        }
        if let Some(p) = preview {
            progress.report(Stage::Preview, 0.0);
            chunks.push(p);
            progress.report(Stage::Preview, 1.0);
        }
        tools = tools.max(stats.filament_mm.len());
        report.stats.filament_mm.resize(tools, 0.0);
        report.stats.filament_g.resize(tools, 0.0);
        for (acc, v) in report.stats.filament_mm.iter_mut().zip(&stats.filament_mm) {
            *acc += v;
        }
        for (acc, v) in report.stats.filament_g.iter_mut().zip(&stats.filament_g) {
            *acc += v;
        }
        report.stats.time_s += stats.time_s;
        report.stats.cost += stats.cost;
        report.stats.tool_changes += stats.tool_changes;
        report.layer_z.extend(out.layers.iter().map(|l| l.z));
        report.layer_time_s.extend(out.layers.iter().map(|l| l.time_s));
        if report.prime_tower.is_none() {
            report.prime_tower = out.prime_tower;
        }
        if report.chamber_cooling.is_none() {
            report.chamber_cooling = out.chamber.take();
        }
        if report.vary_layer_cost.is_none() {
            report.vary_layer_cost = out.vary_layer_cost;
        }
        let m = out.stage_micros;
        let acc = &mut report.stage_micros;
        acc.layers = m.layers;
        acc.contours += m.contours;
        acc.perimeters += m.perimeters;
        acc.surfaces += m.surfaces;
        acc.infill += m.infill;
        acc.paths += m.paths;
        acc.bridges += m.bridges;
        acc.seams += m.seams;
        if s == 0 {
            report.warnings = out.warnings;
        } else {
            for w in out.warnings {
                if !report.warnings.contains(&w) {
                    report.warnings.push(w);
                }
            }
        }
    }
    if let Held::Kept(p) = &held {
        p.session.end_kept_run();
    }
    report.warnings.extend(overlap_notes(&overlaps, &overlap_objects));
    let hardness = crate::preflight::nozzle_hardness(&config, &report.stats.filament_mm);
    for i in config_issues.iter().chain(&hardness) {
        report.warnings.push(SliceWarning {
            code: WarningCode::SafetyLimit,
            message: i.message.clone(),
            layer: None,
        });
    }
    // What the config set that this slice does not use: one warning per kind, and the whole list in the report.
    for line in config_report.lines() {
        report.warnings.push(SliceWarning {
            code: WarningCode::UnsupportedSetting,
            message: line,
            layer: None,
        });
    }
    for w in &config_report.warnings {
        if !report.warnings.contains(w) {
            report.warnings.push(w.clone());
        }
    }
    if !config_report.is_empty() || config_report.walls.is_some() || !config_report.warnings.is_empty() {
        report.config_report = Some(config_report);
    }
    report.feature_filaments = feature_use.report(&config);
    if want_preview {
        let refs: Vec<&[u8]> = chunks.iter().map(Vec::as_slice).collect();
        run.preview = if refs.len() == 1 {
            chunks.pop().unwrap_or_default()
        } else {
            stitch_preview(&refs)?
        };
    }
    let mut gcode_sha = String::new();
    if want_gcode {
        let image = given.or_else(|| renderer.map(crate::thumbnail::Renderer::finish));
        // The raw text grew by doubling: give the slack back before the finished copy is made.
        run.gcode.shrink_to_fit();
        let (finished, timing) = crate::firmware::finalize_timed(&run.gcode, image.as_ref(), Some(&config));
        run.gcode = finished;
        // The whole file's time, as the footer states it (the shards' own sums leave out the joins).
        if let Some(t) = crate::firmware::footer_time(&run.gcode) {
            report.stats.time_s = t;
        }
        // The layers' times as the whole file's simulation reads them, and the start before the first layer, so
        // the preview plays the time the estimate states and not the shards' own per-layer sums.
        if timing.layer_s.len() == report.layer_time_s.len() && !timing.layer_s.is_empty() {
            #[allow(clippy::cast_possible_truncation, reason = "seconds of a layer")]
            let layer_s: Vec<f32> = timing.layer_s.iter().map(|&t| t as f32).collect();
            report.stats.prepare_s = timing.prepare_s;
            if !want_preview || crate::preview::set_layer_times(&mut run.preview, &layer_s) {
                report.layer_time_s = layer_s;
            }
        }
        let binary = crate::firmware::truthy(&config, "binary_gcode");
        match crate::outname::file_name(&config, &name_info(req), &run.gcode, binary) {
            Ok(name) => report.file_name = Some(name),
            Err(e) => report.warnings.push(SliceWarning {
                code: WarningCode::UnsupportedSetting,
                message: e,
                layer: None,
            }),
        }
        let (text, failed) = crate::firmware::substitute(std::mem::take(&mut run.gcode), &config)?;
        run.gcode = text;
        for f in failed {
            report.warnings.push(SliceWarning {
                code: WarningCode::UnsupportedSetting,
                message: format!("G-code substitution {f} was skipped"),
                layer: None,
            });
        }
        // The preview's line numbers come from the text before line numbers or binary encoding, so they
        // are read while the file is finished and hashed.
        let numbered = crate::firmware::truthy(&config, "gcode_add_line_number") && !binary;
        let text = std::mem::take(&mut run.gcode);
        let (lines, (last, sha)) = crate::par::join(
            || {
                (want_preview && !binary)
                    .then(|| crate::extras::finish(extras, resume_at, &String::from_utf8_lossy(&text)))
            },
            || {
                let last = if numbered {
                    Some(crate::firmware::number_lines(&text))
                } else if binary {
                    Some(crate::bgcode::encode(&String::from_utf8_lossy(&text), &config))
                } else {
                    None
                };
                let sha = crate::sha256::hex(last.as_deref().unwrap_or(&text));
                (last, sha)
            },
        );
        // The start G-code's own extrusions (a purge line, an A1's calibration lines) print before the first layer
        // and are drawn with it, where the nozzle lays them. A resume starts at a later layer, so it draws none.
        let mut start = if want_preview && resume_at == 0 {
            crate::startlines::read(
                &String::from_utf8_lossy(&text),
                config.filament_diameter,
                config.nozzle_diameter,
            )
        } else {
            Vec::new()
        };
        crate::startlines::to_plate(&mut start, &config);
        run.preview = crate::preview::with_start(std::mem::take(&mut run.preview), &start);
        if let Some((segs, travels)) = lines {
            let segs = if start.is_empty() {
                segs
            } else {
                let list = if config.nozzle_temperature_initial_layer.is_empty() {
                    &config.nozzle_temperature
                } else {
                    &config.nozzle_temperature_initial_layer
                };
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "temperatures are small"
                )]
                let temp = PrintConfig::per_slot(list, 1, 220.0).round().clamp(0.0, 65535.0) as u16;
                [crate::startlines::extras(&start, temp), segs].concat()
            };
            run.preview = crate::preview::with_extras(std::mem::take(&mut run.preview), &segs, &travels);
        }
        run.gcode = last.unwrap_or(text);
        if binary {
            report.gcode_format = Some("bgcode".to_owned());
        }
        gcode_sha = sha;
    }
    crate::collide::plate::add_written_travels(&mut hits, plate_objects, &written_travels);
    let collisions = collision_report(
        held.get().session.collide_meta_for(&config).as_ref(),
        &hits,
        &report.layer_time_s,
        report.stats.prepare_s,
    );
    report.collisions = collisions.collisions;
    report.collision_fixes = collisions.fixes;
    report.collision_plate = collision_plate(&held.get().session, &config, &report.collisions);
    for skipped in &thumb_skipped {
        report.warnings.push(SliceWarning {
            code: WarningCode::UnsupportedSetting,
            message: format!("Thumbnail {skipped} is not available yet (PNG and QOI are)"),
            layer: None,
        });
    }
    report.gcode_bytes = run.gcode.len() as u64;
    report.gcode_sha256 = gcode_sha;
    if req.options.preview_format == Some(PreviewFormat::V2) && !run.preview.is_empty() {
        run.preview = crate::preview_v2::encode(&run.preview)?;
    }
    report.preview_bytes = run.preview.len() as u64;
    #[allow(
        clippy::cast_precision_loss,
        reason = "wall time in microseconds is far below 2^52"
    )]
    {
        report.wall_ms = timer.micros() as f64 / 1000.0;
    }
    run.report = report;
    Ok(run)
}

/// JSON Schema (draft 2020-12) of [`SliceRequest`].
pub const REQUEST_SCHEMA: &str = r#"{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "https://slicerx.app/schema/slice-request-1.json",
  "title": "SliceRequest",
  "type": "object",
  "required": ["plate"],
  "properties": {
    "schemaVersion": { "const": 1 },
    "plate": {
      "type": "object",
      "required": ["objects"],
      "properties": {
        "bed": {
          "type": "object",
          "required": ["widthMm", "depthMm", "heightMm"],
          "properties": {
            "widthMm": { "type": "number", "exclusiveMinimum": 0 },
            "depthMm": { "type": "number", "exclusiveMinimum": 0 },
            "heightMm": { "type": "number", "exclusiveMinimum": 0 }
          }
        },
        "placement": { "enum": ["center", "keep", "arrange"], "default": "center", "description": "Where a 3MF plate given without a transform goes. center: the plate centered on the bed as a whole (a slicer's project keeps its own positions). keep: each build item where the file's transform puts it, from the front left corner of the printable area, with no recentering; a part that lands off the printable area (config printable_area, else the bed from 0, 0) is refused, naming it and the overhang. A mesh file without a transform (STL, OBJ) is centered under either. arrange: every object of the plate (each build item of a 3MF plate) packed on the bed before the slice, its transform kept but for a turn about Z and its place: off the printer's keep-out zones (bed_exclude_area, head_wrap_detect_zone), the extruder clearance apart printing by object, the spacing apart by layer; the result's arrange gives the layout, and a plate whose objects do not all fit is refused, naming them." },
        "arrange": {
          "type": "object",
          "description": "With placement arrange: the spacing between objects and from the bed edge (spacingMm, 6 by default; by object the extruder clearance applies whatever it says), whether objects may turn about Z (rotate, true by default) and by what step (stepDeg, 10 by default), how long the search runs (effort: quick, normal by default, or thorough; counted work, so the same plate gives the same layout anywhere), and the ids of objects that stay where they are, the others packed round them (keep). newPlates: the objects with no room are laid out on new, empty plates too (the result's plates), each as an arrange of the objects still left would lay it out; a slice slices this plate only.",
          "properties": {
            "spacingMm": { "type": "number", "minimum": 0 },
            "rotate": { "type": "boolean" },
            "stepDeg": { "type": "number", "minimum": 1, "maximum": 90 },
            "effort": { "enum": ["quick", "normal", "thorough"] },
            "keep": { "type": "array", "items": { "type": "string" } },
            "newPlates": { "type": "boolean" }
          }
        },
        "objects": {
          "type": "array",
          "minItems": 1,
          "items": {
            "type": "object",
            "required": ["mesh"],
            "properties": {
              "id": { "type": "string" },
              "name": { "type": "string" },
              "mesh": { "type": ["string", "integer"], "description": "Mesh reference; for the sx CLI a file path or a key of meshes" },
              "transform": { "type": "array", "items": { "type": "number" }, "minItems": 16, "maxItems": 16 },
              "slotOverrides": { "type": "object", "additionalProperties": { "type": "integer", "minimum": 1, "maximum": 255 } },
              "partSettings": { "type": "object", "additionalProperties": { "type": "object" } },
              "volumes": { "type": "array", "items": { "type": "object", "required": ["role", "mesh"], "properties": { "name": { "type": "string" }, "role": { "enum": ["negative", "support_blocker", "support_enforcer"] }, "mesh": { "type": ["string", "integer"] }, "transform": { "type": "array", "items": { "type": "number" }, "minItems": 16, "maxItems": 16 } } }, "description": "Cuts and support regions of this object, in the mesh's space" },
              "settings": { "type": "object", "description": "Orca key overrides for this object. Objects with different ones slice with their own (walls, infill, shells, supports and speeds; temperatures, fans and retraction come from the plate)" }
            }
          }
        }
      }
    },
    "config": { "type": "object", "description": "PrintConfig with Orca key names; missing keys use the defaults" },
    "options": {
      "type": "object",
      "properties": {
        "configReport": { "type": "boolean", "description": "Read the config a key at a time: values the engine cannot use keep their defaults and are listed in configReport.invalid, and keys it never reads in configReport.notApplied, with a warning per kind. Off by default (a bad value refuses the slice, naming the key); sx turns it on" },
        "strict": { "type": "boolean", "description": "Refuse the slice when the config sets a key this engine never reads or a value it cannot use" },
        "engine": { "enum": ["sx", "orca"] },
        "flavor": { "enum": ["marlin2", "klipper", "reprapfirmware", "bambu", "marlin", "reprap", "repetier", "teacup", "makerware", "sailfish", "mach3", "machinekit", "smoothie", "no-extrusion", "griffin", "cheetah"] },
        "shards": { "type": "integer", "minimum": 1 },
        "emitGcode": { "type": "boolean" },
        "emitPreview": { "type": "boolean" },
        "previewFormat": { "enum": ["v1", "v2"], "description": "The SXPV encoding: v1 (the default) or v2, the same toolpaths in about a fifth of the bytes, in layer order, which expands back into the v1 bytes" },
        "layerGcode": { "type": "array", "items": { "type": "object", "required": ["kind"], "oneOf": [{ "required": ["layer"] }, { "required": ["zMm"] }], "properties": { "layer": { "type": "integer", "minimum": 0 }, "zMm": { "type": "number", "minimum": 0, "description": "Placed on the first layer whose top reaches this height" }, "kind": { "enum": ["pause", "color_change", "custom"] }, "gcode": { "type": "string" } } }, "description": "G-code at the start of layers; pause and color_change both write the profile's pause G-code (a color change is a filament swap by hand), on each object at that height when printed by object" },
        "toolChanges": { "type": "array", "items": { "type": "object", "required": ["filament"], "oneOf": [{ "required": ["layer"] }, { "required": ["zMm"] }], "properties": { "layer": { "type": "integer", "minimum": 0 }, "zMm": { "type": "number", "minimum": 0, "description": "The change happens at the start of the first layer whose top reaches this height" }, "filament": { "type": "integer", "minimum": 1, "maximum": 64 } } }, "description": "Tool changes at heights through the printer's change G-code, on a plate that prints one filament by layer; skipped with a tool_change_skipped warning otherwise" },
        "resumeZ": { "type": "object", "required": ["mode", "zMm"], "properties": { "mode": { "const": "declare" }, "zMm": { "type": "number", "minimum": 0 } }, "description": "With resumeFromLayer: write G92 Z after homing X and Y; the nozzle must be at zMm by hand" },
        "resumeFromLayer": { "type": "integer", "minimum": 0, "description": "Write G-code only from this layer (0-based), after a resume start: heat, home X and Y not Z, no purge" },
        "heightRanges": {
          "type": "array",
          "items": {
            "type": "object",
            "required": ["zFromMm", "zToMm", "settings"],
            "properties": {
              "zFromMm": { "type": "number" },
              "zToMm": { "type": "number" },
              "settings": { "type": "object", "description": "Orca keys; wall_loops, nozzle_temperature, filament_flow_ratio, enable_pressure_advance, pressure_advance, speeds, retraction and the per-feature filaments (outer_wall_filament_id and the other *_filament_id keys) only. layer_height plans the plate's layers instead (layers whose bottom lies in the range take it) when every printed object has the same layer heights by height and no layerTopsMm or sleipnir plan is given" },
              "objects": { "type": "array", "items": { "type": "string" }, "description": "Ids of the plate objects the range applies to; absent for every object. Objects printed layer by layer share the nozzle temperature, pressure advance and retraction of a layer" }
            }
          }
        },
        "layerTopsMm": { "type": "array", "items": { "type": "number", "exclusiveMinimum": 0 }, "minItems": 1, "description": "sleipnir: top of every layer in mm, ascending, first entry is the first layer's top" },
        "layerTopsExact": { "type": "boolean", "description": "with layerTopsMm: the tops are exact (a plate's own layer heights, or a sliced job's layers for a resume), kept on multi-color plates (no fixed layers where colors change); unless layerTopsSliced, a Z shrinkage compensation stretches them inside the printer's layer height limits" },
        "layerTopsSliced": { "type": "boolean", "description": "with layerTopsExact: the tops are a sliced job's own layers (its layerZ, for a resume), already stretched by any Z shrinkage compensation, and are kept as given" },
        "plateName": { "type": "string", "description": "For filename_format: {plate_name}" },
        "plateNumber": { "type": "integer", "minimum": 1, "description": "For filename_format: {plate_number}, from 1" },
        "modelName": { "type": "string", "description": "For filename_format: {model_name}, the project's name" },
        "plates": { "type": "array", "items": { "type": "integer", "minimum": 1 }, "minItems": 1, "maxItems": 32, "uniqueItems": true, "description": "Cloud service only: the plates of the request's 3MF projects to slice, each with its own result (the result's plates); without it a project slices its first plate. sx slice --request refuses it: name one plate as file.3mf#N" },
        "printerId": { "type": "string", "description": "Printer profile id (bambu-h2d): the head, gantry and tool changer the collision check uses" },
        "projectDefaults": { "type": "boolean", "description": "sx CLI: fill the keys config lacks that the app that wrote the first project file the plate names reads its own way, as sx slice <project.3mf> does (a Bambu Studio project: wipe_tower_wall_type rib unless prime_tower_rib_wall is set, initial_layer_travel_acceleration 500, internal_bridge_speed 100%). Off by default: config is taken as given" }
      }
    },
    "meshes": { "type": "object", "additionalProperties": { "oneOf": [ { "type": "string" }, { "type": "object", "required": ["file"], "properties": { "file": { "type": "string" }, "paint": { "type": "object", "description": "Paint written over the file's own: { part index: { color | seam | support | fuzzy: { triangle index: paint text } } }, texts as a 3MF's per-triangle paint; an empty text clears a triangle" } } } ] }, "description": "sx CLI only: mesh reference to file path, or to { file, paint }" }
  }
}
"#;

/// JSON Schema (draft 2020-12) of [`SliceReport`].
pub const RESULT_SCHEMA: &str = r#"{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "https://slicerx.app/schema/slice-result-1.json",
  "title": "SliceReport",
  "type": "object",
  "required": ["schemaVersion", "engine", "layerCount", "layerZ", "layerTimeS", "stats", "stageMicros", "wallMs", "warnings", "gcodeBytes", "gcodeSha256", "previewBytes"],
  "properties": {
    "schemaVersion": { "const": 1 },
    "engine": { "enum": ["sx", "orca"] },
    "script_reviews": {
      "type": "array", "description": "Native CLI stock-script reviews for an explicitly selected printer and firmware",
      "items": {
        "type": "object", "required": ["key", "schemaVersion", "decision", "reason", "identity", "source", "stockVersion", "fingerprint", "ignored"],
        "properties": {
          "key": { "type": "string" }, "slot": { "type": "integer", "minimum": 0 },
          "schemaVersion": { "const": 1 }, "decision": { "enum": ["exact", "cosmetic", "review"] },
          "reason": { "type": "string" },
          "identity": { "type": ["object", "null"], "properties": { "model": { "type": "string" }, "firmware": { "type": "string" } }, "required": ["model", "firmware"] },
          "source": { "type": ["string", "null"] }, "stockVersion": { "type": ["string", "null"] }, "fingerprint": { "type": ["string", "null"] },
          "ignored": { "type": "array", "items": { "type": "string" } }
        }
      }
    },
    "projectPlates": {
      "type": "array", "description": "sx CLI and the cloud service: each project the request names without a plate (#N, or the cloud's options.plates) that has more than one plate; the plate sliced is its first",
      "items": {
        "type": "object", "required": ["file", "plates", "sliced", "text"],
        "properties": { "file": { "type": "string" }, "plates": { "type": "integer", "minimum": 2 }, "sliced": { "type": "integer", "minimum": 1 }, "text": { "type": "string" } }
      }
    },
    "collisionPlate": {
      "type": "object", "description": "Present only with collisions: the plate they are on, mm in the machine's coordinates as the collisions are: the printable area, each plate object by the id the collisions name it with and the convex hull of its outline from above, and the keep-out zones",
      "required": ["bed", "objects", "zones"],
      "properties": {
        "bed": { "type": "array", "items": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 } },
        "objects": { "type": "array", "items": { "type": "object", "required": ["id", "name", "hull"], "properties": { "id": { "type": "string" }, "name": { "type": "string" }, "hull": { "type": "array", "items": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 } } } } },
        "zones": { "type": "array", "items": { "type": "object", "required": ["id", "outline"], "properties": { "id": { "enum": ["exclusion-area", "wrap-check-zone"] }, "outline": { "type": "array", "items": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 } } } } }
      }
    },
    "layerCount": { "type": "integer", "minimum": 0 },
    "layerZ": { "type": "array", "items": { "type": "number" } },
    "layerTimeS": { "type": "array", "items": { "type": "number" } },
    "stats": {
      "type": "object",
      "required": ["timeS", "filamentMm", "filamentG", "cost", "toolChanges"],
      "properties": {
        "timeS": { "type": "number" },
        "prepareS": { "type": "number", "description": "Seconds of timeS before the first layer (heating, homing, the purge line); layerTimeS adds up to the rest" },
        "filamentMm": { "type": "array", "items": { "type": "number" } },
        "filamentG": { "type": "array", "items": { "type": "number" } },
        "cost": { "type": "number" },
        "toolChanges": { "type": "integer" }
      }
    },
    "stageMicros": { "type": "object", "additionalProperties": { "type": "integer" } },
    "wallMs": { "type": "number" },
    "warnings": {
      "type": "array",
      "items": {
        "type": "object",
        "required": ["code", "message"],
        "properties": {
          "code": { "enum": ["open_edges", "thin_wall", "floating_region", "long_bridge", "outside_bed", "unsupported_setting", "manual_step", "safety_limit", "objects_overlap", "tool_change_skipped", "no_machine_profile"] },
          "message": { "type": "string" },
          "layer": { "type": "integer" }
        }
      }
    },
    "configReport": {
      "type": "object",
      "description": "What the config set that the slice did not use; absent when it used everything",
      "properties": {
        "notApplied": { "type": "array", "items": { "type": "string" }, "description": "Keys this engine never reads (with options.configReport or strict)" },
        "invalid": {
          "type": "array",
          "description": "Values the engine could not use; those settings kept their defaults",
          "items": {
            "type": "object",
            "required": ["key", "value", "reason"],
            "properties": { "key": { "type": "string" }, "value": {}, "reason": { "type": "string" }, "object": { "type": "string", "description": "The object whose own settings carry the value, on a plate whose objects have settings of their own" } }
          }
        },
        "warnings": {
          "type": "array",
          "description": "Notes on the config as a whole, each also in warnings: no_machine_profile when it carries no printer settings (no printable_area or bed_shape, no machine_max_ or machine_min_ keys), so times and motion use engine defaults",
          "items": {
            "type": "object",
            "required": ["code", "message"],
            "properties": { "code": { "type": "string" }, "message": { "type": "string" } }
          }
        }
      }
    },
    "gcodeBytes": { "type": "integer" },
    "gcodeSha256": { "type": "string" },
    "fileName": { "type": "string", "description": "The G-code's file name from filename_format" },
    "chamberCooling": {
      "type": "object",
      "description": "The chamber cooling mode the G-code reads (chamber_cooling_mode); absent when no G-code reads it",
      "required": ["mode", "source", "text"],
      "properties": {
        "mode": { "type": "integer", "description": "0 keep warm (internal circulation), 1 weak cooling, 2 strong cooling (external circulation)" },
        "source": { "enum": ["config", "derived"], "description": "config: the settings sent set it; derived: from the filaments the plate prints" },
        "filaments": { "type": "array", "items": { "type": "string" }, "description": "With derived: the filament_type of each filament the plate prints, in slot order" },
        "text": { "type": "string" }
      }
    },
    "previewBytes": { "type": "integer" },
    "filamentMap": {
      "type": "object",
      "description": "The extruder and nozzle of each filament on a printer with two extruders fed by their own AMS",
      "required": ["extruders", "nozzles", "auto"],
      "properties": {
        "extruders": { "type": "array", "items": { "type": "integer", "minimum": 1 } },
        "nozzles": { "type": "array", "items": { "type": "integer", "minimum": 0 } },
        "auto": { "type": "boolean" }
      }
    },
    "featureFilaments": {
      "type": "array",
      "description": "The filaments each object's features printed with, read from the sliced paths, one entry per plate object",
      "items": {
        "type": "object",
        "required": ["object", "name", "features"],
        "properties": {
          "object": { "type": "string", "description": "The object's id in the request" },
          "name": { "type": "string" },
          "features": {
            "type": "object",
            "description": "Each feature the object printed (outerWall, sparseInfill, support and the rest) with its filament slots, 1-based and ascending",
            "additionalProperties": { "type": "array", "items": { "type": "integer", "minimum": 1 } }
          }
        }
      }
    }
  }
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    /// A project's tower spot for one plate: the plate's own entry of the per-plate lists, auto placement off with
    /// `keep` unless the settings set it themselves. One number is every plate's spot. A list with no entry for the
    /// plate, or a plate whose entry is not certain, leaves the settings as they are, and so do settings with one of
    /// the two keys only.
    #[test]
    fn a_plate_keeps_its_own_entry_of_the_project_tower_spot() {
        use serde_json::{Value, json};
        let lists = || {
            json!({"wipe_tower_x": ["30", "180", "200"], "wipe_tower_y": ["200", "30", "180"]})
                .as_object()
                .unwrap()
                .clone()
        };
        let mut s = lists();
        assert_eq!(keep_plate_tower(&mut s, Some(1), true, false), PlateTower::Kept);
        assert_eq!(
            Value::Object(s),
            json!({"wipe_tower_x": "180", "wipe_tower_y": "30", "prime_tower_auto_position": false})
        );
        // the settings' own switch stays, on or off
        let mut s = lists();
        s.insert("prime_tower_auto_position".to_owned(), json!(true));
        assert_eq!(keep_plate_tower(&mut s, Some(2), true, true), PlateTower::Kept);
        assert_eq!(
            Value::Object(s),
            json!({"wipe_tower_x": "200", "wipe_tower_y": "180", "prime_tower_auto_position": true})
        );
        // without keep only the lists are read
        let mut s = lists();
        assert_eq!(keep_plate_tower(&mut s, Some(0), false, false), PlateTower::Kept);
        assert_eq!(
            Value::Object(s),
            json!({"wipe_tower_x": "30", "wipe_tower_y": "200"})
        );
        // one number each is every plate's
        let mut s = json!({"wipe_tower_x": 15, "wipe_tower_y": 220})
            .as_object()
            .unwrap()
            .clone();
        assert_eq!(keep_plate_tower(&mut s, None, true, false), PlateTower::Kept);
        assert_eq!(s["wipe_tower_x"], json!(15));
        assert_eq!(s["prime_tower_auto_position"], json!(false));
        // not certain, or no entry for the plate: nothing changes
        for index in [None, Some(3)] {
            let mut s = lists();
            assert_eq!(keep_plate_tower(&mut s, index, true, false), PlateTower::Unsure);
            assert_eq!(s, lists());
        }
        // one key only
        let mut s = json!({"wipe_tower_x": ["30"]}).as_object().unwrap().clone();
        assert_eq!(keep_plate_tower(&mut s, Some(0), true, false), PlateTower::Unset);
        assert_eq!(Value::Object(s), json!({"wipe_tower_x": ["30"]}));
    }

    /// A request's own object and part settings read Bambu Studio's prime tower keys as ours, and a key under our
    /// own name keeps its value.
    #[test]
    fn a_requests_object_and_part_settings_read_bambu_tower_keys() {
        let req: SliceRequest = serde_json::from_value(serde_json::json!({
            "plate": {"objects": [{
                "id": "c",
                "mesh": "c",
                "settings": {"prime_tower_rib_wall": 1, "prime_tower_rib_width": 4, "wipe_tower_fillet_wall": 0,
                    "prime_tower_fillet_wall": 1},
                "partSettings": {"cube": {"prime_tower_rib_wall": 0, "prime_tower_extra_rib_length": 5}},
            }]},
        }))
        .unwrap();
        let plate = build_plate(&req, &|_| Ok(cube())).unwrap();
        let part = &plate.objects[0]
            .part_settings
            .iter()
            .find(|(n, _)| n == "cube")
            .unwrap()
            .1;
        assert_eq!(part["wipe_tower_wall_type"], "rectangle");
        assert_eq!(part["wipe_tower_extra_rib_length"], 5);
        // One object's own settings are the plate's.
        let over = object_settings(&req).unwrap();
        assert_eq!(over["wipe_tower_wall_type"], "rib");
        assert_eq!(over["wipe_tower_rib_width"], 4);
        assert_eq!(over["wipe_tower_fillet_wall"], 0);
    }

    /// A request's tool changes are part of the session [`plan_session`] plans, so the plate check plans the session
    /// the slice prints: a cube on filament 2 with a change at 5 mm to filament 4 holds filament 4 (T3) once its first
    /// 25 layers are printed, and filament 2 before that.
    #[test]
    fn the_planned_session_has_the_requests_tool_changes() {
        let req: SliceRequest = serde_json::from_value(serde_json::json!({
            "plate": {"objects": [{"id": "c", "mesh": "c"}]},
            "config": {
                "filament_colour": ["#FFFFFF", "#FF0000", "#00A0FF", "#202020", "#F0C000"],
                "layer_height": "0.2",
                "initial_layer_print_height": "0.2",
            },
            "options": {"toolChanges": [{"zMm": 5.0, "filament": 4}]},
        }))
        .unwrap();
        let mut mesh = (*cube()).clone();
        mesh.parts[0].slot = 2;
        let mesh = Arc::new(mesh);
        let (config, issues) = request_config_checked(&req).unwrap();
        let plate = build_plate(&req, &|_| Ok(mesh.clone())).unwrap();
        let lone = plate.objects[0].settings.clone();
        let (config, _) = with_plate_settings(config, issues, &lone, None).unwrap();
        let (session, _) = plan_session(&req, &plate, &config, crate::paint::GO_ON).unwrap();
        assert_eq!(session.layer_tops().len(), 50);
        assert_eq!((session.tool_after(24), session.tool_after(25)), (2, 4));
        assert!(
            check_plate(&req, &|_| Ok(mesh.clone()))
                .unwrap()
                .collisions
                .is_empty()
        );
    }

    /// An object without a transform goes to the middle of the printable area: on the Snapmaker U1 (area 0.5, 1 to
    /// 270.5, 271) a 270 mm bed's middle is 135.5, 136; where the area starts at 0, 0 it is half the bed.
    #[test]
    fn an_object_without_a_transform_is_centered_on_the_printable_area() {
        use serde_json::{Value, json};
        let middle = |config: Value| {
            let req: SliceRequest = serde_json::from_value(serde_json::json!({
                "plate": {"bed": {"widthMm": 270, "depthMm": 270, "heightMm": 270}, "objects": [{"id": "c", "mesh": "c"}]},
                "config": config,
            }))
            .unwrap();
            let t = build_plate(&req, &|_| Ok(cube())).unwrap().objects[0].transform;
            // the 10 mm cube's middle
            [t[12] + 5.0, t[13] + 5.0]
        };
        for (config, want) in [
            (
                json!({"printable_area": ["0.5x1", "270.5x1", "270.5x271", "0.5x271"]}),
                [135.5, 136.0],
            ),
            (
                json!({"printable_area": ["0x0", "270x0", "270x270", "0x270"]}),
                [135.0, 135.0],
            ),
            (json!({}), [135.0, 135.0]),
        ] {
            let got = middle(config.clone());
            assert!(
                (got[0] - want[0]).abs() < 1e-4 && (got[1] - want[1]).abs() < 1e-4,
                "{config}: {got:?}, want {want:?}"
            );
        }
    }

    fn cube() -> Arc<Mesh> {
        let positions = vec![
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [10.0, 10.0, 0.0],
            [0.0, 10.0, 0.0],
            [0.0, 0.0, 10.0],
            [10.0, 0.0, 10.0],
            [10.0, 10.0, 10.0],
            [0.0, 10.0, 10.0],
        ];
        let triangles = vec![
            [0, 2, 1],
            [0, 3, 2],
            [4, 5, 6],
            [4, 6, 7],
            [0, 1, 5],
            [0, 5, 4],
            [1, 2, 6],
            [1, 6, 5],
            [2, 3, 7],
            [2, 7, 6],
            [3, 0, 4],
            [3, 4, 7],
        ];
        let part = MeshPart {
            name: "cube".into(),
            slot: 1,
            color: None,
            positions,
            triangles,
            paint: Vec::new(),
            support_paint: Vec::new(),
            seam_paint: Vec::new(),
            fuzzy_paint: Vec::new(),
            paint_texts: Vec::new(),
        };
        Arc::new(Mesh {
            name: "cube".into(),
            parts: vec![part],
            ..Mesh::default()
        })
    }

    #[test]
    fn json_request_round_trip() {
        let req: SliceRequest = serde_json::from_str(
            r#"{"schemaVersion":1,"plate":{"objects":[{"mesh":7}]},"config":{"layer_height":0.2},"options":{"shards":3}}"#,
        )
        .unwrap();
        let mesh = cube();
        let run = run_request(&req, &|id: &str| {
            assert_eq!(id, "7");
            Ok(mesh.clone())
        })
        .unwrap();
        assert_eq!(run.report.layer_count, 50);
        assert_eq!(run.report.layer_z.len(), 50);
        assert_eq!(run.report.gcode_sha256.len(), 64);
        let one: SliceRequest = serde_json::from_str(r#"{"plate":{"objects":[{"mesh":7}]}}"#).unwrap();
        let single = run_request(&one, &|_: &str| Ok(mesh.clone())).unwrap();
        assert_eq!(single.gcode, run.gcode);
        assert_eq!(single.preview, run.preview);
        let json = serde_json::to_string(&run.report).unwrap();
        let back: SliceReport = serde_json::from_str(&json).unwrap();
        assert_eq!(back.layer_count, run.report.layer_count);
        assert_eq!(back.gcode_sha256, run.report.gcode_sha256);
        assert_eq!(back.layer_z, run.report.layer_z);
    }

    #[test]
    fn filament_mass_and_cost() {
        let mesh = cube();
        let run = |config: &str| {
            let body = format!(r#"{{"plate":{{"objects":[{{"mesh":1}}]}},"config":{config}}}"#);
            let req: SliceRequest = serde_json::from_str(&body).unwrap();
            run_request(&req, &|_: &str| Ok(mesh.clone()))
                .unwrap()
                .report
                .stats
        };
        let area = std::f64::consts::PI * 0.875 * 0.875;
        let s = run(
            r#"{"filament_diameter":[1.75],"filament_density":[1.0],"filament_cost":[20],"line_width":0}"#,
        );
        let mm = s.filament_mm[0];
        assert!(mm > 100.0);
        assert!((s.filament_g[0] - mm * area / 1000.0).abs() < 1e-9);
        assert!((s.cost - s.filament_g[0] / 1000.0 * 20.0).abs() < 1e-9);
        // The settings defaults leave density and cost at 0 until a filament is chosen.
        let d = run(r#"{"filament_density":[0.0],"filament_cost":[0.0],"line_width":"0"}"#);
        assert!((d.filament_g[0] - d.filament_mm[0] * area / 1000.0 * 1.24).abs() < 1e-9);
        assert!(d.cost.abs() < 1e-12);
    }

    #[test]
    fn progress_reaches_every_stage() {
        struct Log(std::sync::Mutex<Vec<(Stage, f32)>>);
        impl Progress for Log {
            fn report(&self, stage: Stage, fraction: f32) {
                if let Ok(mut v) = self.0.lock() {
                    v.push((stage, fraction));
                }
            }
        }
        let mesh = cube();
        let req: SliceRequest =
            serde_json::from_str(r#"{"plate":{"objects":[{"mesh":1}]},"options":{"shards":2}}"#).unwrap();
        let log = Log(std::sync::Mutex::new(Vec::new()));
        run_request_with(&req, &|_: &str| Ok(mesh.clone()), &log).unwrap();
        let seen = log.0.into_inner().unwrap();
        for stage in [Stage::Contours, Stage::Paths, Stage::Gcode, Stage::Preview] {
            assert_eq!(
                seen.iter()
                    .filter(|(s, f)| *s == stage && (*f - 1.0).abs() < f32::EPSILON)
                    .count(),
                2,
                "{stage:?}"
            );
        }
    }

    #[test]
    fn the_layers_stage_moves_before_the_first_contour() {
        struct Log(std::sync::Mutex<Vec<(Stage, f32)>>);
        impl Progress for Log {
            fn report(&self, stage: Stage, fraction: f32) {
                if let Ok(mut v) = self.0.lock() {
                    v.push((stage, fraction));
                }
            }
        }
        let mesh = cube();
        let req: SliceRequest = serde_json::from_str(r#"{"plate":{"objects":[{"mesh":1}]}}"#).unwrap();
        let log = Log(std::sync::Mutex::new(Vec::new()));
        run_request_with(&req, &|_: &str| Ok(mesh.clone()), &log).unwrap();
        let seen = log.0.into_inner().unwrap();
        let first_contour = seen.iter().position(|(s, _)| *s == Stage::Contours).unwrap();
        let layers: Vec<f32> = seen[..first_contour]
            .iter()
            .map(|(s, f)| {
                assert_eq!(
                    *s,
                    Stage::Layers,
                    "only the layers stage before the first contour"
                );
                *f
            })
            .collect();
        // Preparing the session, then the plans: 0, the plate, its objects, the session, the plans, in that order.
        // The seam plan's layers are cut on several threads, so their reports may come in out of order.
        // Exactly the constants reported, so compared bit for bit.
        let at = |f: f32| layers.iter().position(|x| x.to_bits() == f.to_bits());
        let marks: Vec<Option<usize>> = [
            0.0,
            LAYERS_PLATE,
            LAYERS_OBJECTS,
            LAYERS_SESSION,
            crate::session::LAYERS_PLANS,
            crate::session::LAYERS_LATE_PLANS,
            crate::session::LAYERS_SEAM_PLAN,
        ]
        .into_iter()
        .map(at)
        .collect();
        assert!(marks.iter().all(Option::is_some), "{layers:?}");
        assert!(marks.windows(2).all(|w| w[0] < w[1]), "{layers:?}");
        assert!(layers.iter().all(|f| (0.0..1.0).contains(f)), "{layers:?}");
        // The cube's layers are cut for the seam plan, each moving the bar.
        let cut = layers
            .iter()
            .filter(|f| **f > crate::session::LAYERS_LATE_PLANS && **f < crate::session::LAYERS_SEAM_PLAN)
            .count();
        assert!(cut >= 10, "{layers:?}");
        // A session prepared before reports only the plans.
        let prepared = prepare(&req, &|_: &str| Ok(mesh.clone())).unwrap();
        let log = Log(std::sync::Mutex::new(Vec::new()));
        run_prepared(&req, &prepared, &log).unwrap();
        let seen = log.0.into_inner().unwrap();
        assert_eq!(seen.first().map(|(s, _)| *s), Some(Stage::Layers));
        assert!(
            seen.iter()
                .take_while(|(s, _)| *s == Stage::Layers)
                .all(|(_, f)| *f > LAYERS_SESSION)
        );
    }

    /// A speed is in the settings tag of the shell rule's entries, so each new value of it adds a set of them to a kept
    /// session. Only the last two runs' tags stay, and every run still writes a fresh session's bytes.
    #[test]
    fn a_kept_sessions_shell_entries_stay_bounded_over_speed_edits() {
        let mesh = cube();
        let meshes = |_: &str| Ok(mesh.clone());
        let req_at = |speed: u32| -> SliceRequest {
            serde_json::from_value(serde_json::json!({
                "plate": {"objects": [{"mesh": 1}]},
                "config": {"outer_wall_speed": [speed], "top_shell_layers": 4, "bottom_shell_layers": 4},
            }))
            .unwrap()
        };
        let prepared = prepare(&req_at(50), &meshes).unwrap();
        let mut after = Vec::new();
        for speed in [50, 40, 50, 30, 35, 45, 25, 30] {
            let req = req_at(speed);
            let kept = run_prepared(&req, &prepared, &NoProgress).unwrap();
            let fresh = run_request(&req, &meshes).unwrap();
            assert!(
                kept.gcode == fresh.gcode && kept.preview == fresh.preview,
                "outer wall speed {speed}: a kept session gives other bytes"
            );
            after.push(prepared.session.cache_tagged_entries());
        }
        let one = after[0];
        assert!(one > 0, "the cube's layers read the shell rule's entries");
        // 50, 40 and back to 50: two values' entries, the same as after 40.
        assert_eq!(after[2], after[1], "{after:?}");
        // Every later run holds at most two values' entries.
        assert!(after.iter().all(|&n| n <= 2 * one), "{after:?}");
        // The entries are not keyed on a speed, so each run finds the first run's and adds none.
        assert!(after.iter().all(|&n| n == one), "{after:?}");
    }

    /// The grown and inset outlines and the slits are what a layer's walls, infill area and bridge facts are worked
    /// out from; a later run finds those, so a kept session lets them go once a run ends. One-shot runs keep theirs
    /// until the session is shed.
    /// A lightened session keeps its parts and plan and slices again to the same bytes, rebuilding the shell rule's
    /// entries and the seam plan.
    #[test]
    fn a_lightened_session_slices_again_to_the_same_bytes() {
        let mesh = cube();
        let meshes = |_: &str| Ok(mesh.clone());
        let req: SliceRequest = serde_json::from_value(serde_json::json!({
            "plate": {"objects": [{"mesh": 1}]},
            "config": {"top_shell_layers": 4, "bottom_shell_layers": 4, "seam_position": "aligned"},
        }))
        .unwrap();
        let mut prepared = prepare(&req, &meshes).unwrap();
        let first = run_prepared(&req, &prepared, &NoProgress).unwrap();
        assert!(prepared.session.cache_tagged_entries() > 0);
        assert!(prepared.session.has_seam_plan());
        prepared.lighten();
        assert_eq!(prepared.session.cache_tagged_entries(), 0);
        assert!(!prepared.session.has_seam_plan());
        let again = run_prepared(&req, &prepared, &NoProgress).unwrap();
        assert!(first.gcode == again.gcode && first.preview == again.preview);
        assert!(prepared.session.cache_tagged_entries() > 0);
    }

    #[test]
    fn a_kept_session_lets_go_of_what_a_later_run_never_asks_for() {
        let mesh = cube();
        let meshes = |_: &str| Ok(mesh.clone());
        let req: SliceRequest = serde_json::from_value(serde_json::json!({
            "plate": {"objects": [{"mesh": 1}]},
            "config": {"top_shell_layers": 4, "bottom_shell_layers": 4},
        }))
        .unwrap();
        let prepared = prepare(&req, &meshes).unwrap();
        let first = run_prepared(&req, &prepared, &NoProgress).unwrap();
        assert_eq!(prepared.session.cache_unread_entries(), 0);
        assert!(prepared.session.cache_tagged_entries() > 0);
        let again = run_prepared(&req, &prepared, &NoProgress).unwrap();
        assert!(first.gcode == again.gcode && first.preview == again.preview);
        assert_eq!(prepared.session.cache_unread_entries(), 0);
    }

    #[test]
    fn a_cancel_while_the_session_is_prepared_stops_there() {
        use std::sync::atomic::{AtomicBool, Ordering};
        /// Asks to stop once the plate is built.
        struct StopAtPlate<'a>(&'a AtomicBool);
        impl Progress for StopAtPlate<'_> {
            fn report(&self, stage: Stage, fraction: f32) {
                if stage == Stage::Layers && fraction > 0.0 {
                    self.0.store(true, Ordering::Relaxed);
                }
            }
        }
        let mesh = cube();
        let req: SliceRequest = serde_json::from_str(r#"{"plate":{"objects":[{"mesh":1}]}}"#).unwrap();
        let flag = AtomicBool::new(false);
        let stop = StopAtPlate(&flag);
        let go = Cancellable {
            progress: &stop,
            flag: &flag,
        };
        assert!(matches!(
            prepare_with(&req, &|_: &str| Ok(mesh.clone()), &go),
            Err(Error::Cancelled)
        ));
        flag.store(false, Ordering::Relaxed);
        assert!(matches!(
            run_request_with(&req, &|_: &str| Ok(mesh.clone()), &go),
            Err(Error::Cancelled)
        ));
    }

    /// A 20 mm box, 10 mm tall, under a roof rising 2 mm to its middle: walls sleipnir prints at full height and a
    /// shallow roof it thins.
    fn house() -> Arc<Mesh> {
        let part = MeshPart {
            name: "house".into(),
            slot: 1,
            color: None,
            positions: vec![
                [0.0, 0.0, 0.0],
                [20.0, 0.0, 0.0],
                [20.0, 20.0, 0.0],
                [0.0, 20.0, 0.0],
                [0.0, 0.0, 10.0],
                [20.0, 0.0, 10.0],
                [20.0, 20.0, 10.0],
                [0.0, 20.0, 10.0],
                [10.0, 10.0, 12.0],
            ],
            triangles: vec![
                [0, 2, 1],
                [0, 3, 2],
                [0, 1, 5],
                [0, 5, 4],
                [1, 2, 6],
                [1, 6, 5],
                [2, 3, 7],
                [2, 7, 6],
                [3, 0, 4],
                [3, 4, 7],
                [4, 5, 8],
                [5, 6, 8],
                [6, 7, 8],
                [7, 4, 8],
            ],
            paint: Vec::new(),
            support_paint: Vec::new(),
            seam_paint: Vec::new(),
            fuzzy_paint: Vec::new(),
            paint_texts: Vec::new(),
        };
        Arc::new(Mesh {
            name: "house".into(),
            parts: vec![part],
            ..Mesh::default()
        })
    }

    fn house_layers(config: &str, options: &str) -> Vec<f32> {
        let mesh = house();
        let body =
            format!(r#"{{"plate":{{"objects":[{{"mesh":1}}]}},"config":{config},"options":{options}}}"#);
        let req: SliceRequest = serde_json::from_str(&body).unwrap();
        run_request(&req, &|_: &str| Ok(mesh.clone()))
            .unwrap()
            .report
            .layer_z
    }

    fn uniform(z: &[f32]) -> bool {
        z.windows(2).all(|w| ((w[1] - w[0]) - 0.2).abs() < 1e-4)
    }

    #[cfg(feature = "sleipnir")]
    #[test]
    fn smart_layer_without_tops_plans_layers() {
        let z = house_layers(r#"{"layer_height":0.2,"smart_layer":"quality"}"#, "{}");
        // Full 0.2 mm layers up the walls, thinner ones on the shallow roof.
        assert!((z[10] - 2.2).abs() < 1e-4, "{z:?}");
        assert!(z.windows(2).any(|w| w[1] - w[0] < 0.19), "{z:?}");
        assert!(z.windows(2).all(|w| w[1] > w[0]), "tops ascend");
        assert!((z.last().unwrap() - 12.0).abs() < 1e-3, "reaches the roof, {z:?}");
    }

    #[cfg(feature = "sleipnir")]
    #[test]
    fn smart_layer_tops_reach_a_model_top_that_f32_rounds_down() {
        // A 10 mm cube stretched to 39.000051 mm: the f64 top is 39.00005102157593, the f32 plate mesh sleipnir
        // plans on tops out at 39.00004959106445, 1.4e-6 mm lower. The plan must count as reaching the top.
        let mesh = cube();
        let body = r#"{"plate":{"objects":[{"mesh":1,"transform":[1,0,0,0,0,1,0,0,0,0,3.9000051021575928,0,100,100,0,1]}]},"config":{"layer_height":0.2,"smart_layer":"quality"},"options":{}}"#;
        let req: SliceRequest = serde_json::from_str(body).unwrap();
        let run = run_request(&req, &|_: &str| Ok(mesh.clone())).unwrap();
        let z = run.report.layer_z;
        assert!((f64::from(*z.last().unwrap()) - 39.0).abs() < 1e-3, "{z:?}");
        // The same tops sent by a host, as the app sends them, are taken too.
        let tops: Vec<String> = (1..=194)
            .map(|i| format!("{:.1}", f64::from(i) * 0.2))
            .chain([String::from("39.00004959106445")])
            .collect();
        let body = body.replace(
            r#""options":{}"#,
            &format!(r#""options":{{"layerTopsMm":[{}]}}"#, tops.join(",")),
        );
        let req: SliceRequest = serde_json::from_str(&body).unwrap();
        assert_eq!(
            run_request(&req, &|_: &str| Ok(mesh.clone()))
                .unwrap()
                .report
                .layer_z
                .len(),
            195
        );
    }

    #[cfg(feature = "sleipnir")]
    #[test]
    fn smart_layer_slices_a_one_layer_part() {
        // The First layer test starter: a 0.2 mm square, whose f32 top is a hair above the 0.2 mm first layer. sleipnir
        // once planned a second layer 0.000000003 mm thick there, and the slice failed with a 0 mm layer.
        let mesh = cube();
        for (z, first) in [
            ("0.02", "0.2"),
            ("0.02", "0.16"),
            ("0.015", "0.2"),
            ("0.023", "0.2"),
        ] {
            let body = format!(
                r#"{{"plate":{{"objects":[{{"mesh":1,"transform":[1,0,0,0,0,1,0,0,0,0,{z},0,100,100,0,1]}}]}},"config":{{"layer_height":0.2,"initial_layer_print_height":{first},"smart_layer":"quality"}},"options":{{}}}}"#
            );
            let req: SliceRequest = serde_json::from_str(&body).unwrap();
            let run = run_request(&req, &|_: &str| Ok(mesh.clone()));
            let z_list = run
                .unwrap_or_else(|e| panic!("scale {z}, first {first}: {e}"))
                .report
                .layer_z;
            assert_eq!(z_list.len(), 1, "scale {z}, first {first}: {z_list:?}");
        }
    }

    #[cfg(feature = "sleipnir")]
    #[test]
    fn a_failed_smart_layer_plan_keeps_the_layer_height_over_ranges() {
        // A nozzle over 2 mm is one sleipnir refuses to plan for, so the slice falls back as the app does:
        // to `layer_height`, not to the 0.1 mm the range asks for between 2 and 4 mm.
        let mut ranged = (*cube()).clone();
        ranged.layer_heights = vec![crate::RangeLayerHeight {
            z_from_mm: 2.0,
            z_to_mm: 4.0,
            height_mm: 0.1,
        }];
        let mesh = Arc::new(ranged);
        let layers = |config: &str| {
            let body =
                format!(r#"{{"plate":{{"objects":[{{"mesh":1}}]}},"config":{config},"options":{{}}}}"#);
            let req: SliceRequest = serde_json::from_str(&body).unwrap();
            run_request(&req, &|_: &str| Ok(mesh.clone()))
                .unwrap()
                .report
                .layer_z
        };
        let steps = |z: &[f32]| z.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>();
        // Line widths of their own, since the ones taken from a 2.5 mm nozzle are past what a setting allows.
        let config = concat!(
            r#"{"layer_height":0.2,"initial_layer_print_height":0.2,"nozzle_diameter":[2.5],"#,
            r#""line_width":2,"outer_wall_line_width":2,"inner_wall_line_width":2,"sparse_infill_line_width":2,"internal_solid_infill_line_width":2,"top_surface_line_width":2,"initial_layer_line_width":2,"bridge_line_width":2,"support_line_width":2,"skin_infill_line_width":2,"skeleton_infill_line_width":2"#
        );
        // With sleipnir off the range plans 0.1 mm layers.
        let off = layers(&format!("{config}}}"));
        assert!(steps(&off).iter().any(|s| (s - 0.1).abs() < 1e-4), "{off:?}");
        let on = layers(&format!(r#"{config},"smart_layer":"quality"}}"#));
        assert!((on[0] - 0.2).abs() < 1e-4, "{on:?}");
        assert!(steps(&on).iter().all(|s| (s - 0.2).abs() < 1e-4), "{on:?}");
    }

    #[cfg(feature = "sleipnir")]
    #[test]
    fn smart_layer_says_which_object_layer_heights_it_replaces() {
        let mesh = house();
        let run = |objects: &str, config: &str| {
            let body = format!(r#"{{"plate":{{"objects":{objects}}},"config":{config},"options":{{}}}}"#);
            let req: SliceRequest = serde_json::from_str(&body).unwrap();
            run_request(&req, &|_: &str| Ok(mesh.clone()))
                .unwrap()
                .report
                .warnings
                .into_iter()
                .filter(|w| w.message.starts_with("Smart layer heights"))
                .map(|w| w.message)
                .collect::<Vec<_>>()
        };
        let two = r#"[{"mesh":1,"name":"tuned","settings":{"layer_height":"0.3"},"transform":[1,0,0,0,0,1,0,0,0,0,1,0,80,100,0,1]},{"mesh":1,"name":"plain","transform":[1,0,0,0,0,1,0,0,0,0,1,0,150,100,0,1]}]"#;
        let smart = r#"{"layer_height":0.2,"smart_layer":"quality","print_sequence":"by object"}"#;
        assert_eq!(
            run(two, smart),
            ["Smart layer heights replace the layer heights objects set for themselves (tuned 0.3 mm)."]
        );
        // Without smart layers each object keeps its own, and nothing is said.
        assert!(run(two, r#"{"layer_height":0.2,"print_sequence":"by object"}"#).is_empty());
        // Nor when no object sets one.
        assert!(run(r#"[{"mesh":1,"name":"plain"}]"#, smart).is_empty());
    }

    #[test]
    fn layer_tops_win_over_smart_layer() {
        // 0.5 mm tops up to the roof, where sleipnir would plan 0.2 mm and thinner.
        let tops: Vec<String> = (1..=24).map(|i| format!("{:.1}", f64::from(i) * 0.5)).collect();
        let z = house_layers(
            r#"{"layer_height":0.2,"smart_layer":"quality"}"#,
            &format!(r#"{{"layerTopsMm":[{}]}}"#, tops.join(",")),
        );
        assert_eq!(z.len(), 24);
        assert!((z[3] - 2.0).abs() < 1e-4);
    }

    #[test]
    fn no_smart_layer_keeps_layer_height() {
        for config in [
            r#"{"layer_height":0.2}"#,
            r#"{"layer_height":0.2,"smart_layer":"off"}"#,
        ] {
            let z = house_layers(config, "{}");
            assert_eq!(z.len(), 60, "{config}");
            assert!(uniform(&z), "{config}: {z:?}");
        }
    }

    #[test]
    fn layer_tops_option_sets_layers() {
        let mesh = cube();
        let body = r#"{"plate":{"objects":[{"mesh":1}]},"options":{"layerTopsMm":[0.2,0.4,0.7,1.2,1.9,2.6,3.3,4.0,4.7,5.4,6.1,6.8,7.5,8.2,8.9,9.6,10.3]}}"#;
        let req: SliceRequest = serde_json::from_str(body).unwrap();
        let run = run_request(&req, &|_: &str| Ok(mesh.clone())).unwrap();
        assert_eq!(run.report.layer_count, 17);
        assert!((run.report.layer_z[2] - 0.7).abs() < 1e-6);
        let g = String::from_utf8_lossy(&run.gcode);
        assert!(g.contains("Z0.7"));
        let bad = body.replace("9.6,10.3", "9.6,9.6");
        let req: SliceRequest = serde_json::from_str(&bad).unwrap();
        assert!(run_request(&req, &|_: &str| Ok(mesh.clone())).is_err());
    }

    #[test]
    fn cancel_flag_stops_the_run() {
        use std::sync::atomic::{AtomicBool, Ordering};
        struct StopAfterContours<'a>(&'a AtomicBool);
        impl Progress for StopAfterContours<'_> {
            fn report(&self, stage: Stage, _fraction: f32) {
                if stage == Stage::Contours {
                    self.0.store(true, Ordering::Relaxed);
                }
            }
        }
        let mesh = cube();
        let req: SliceRequest =
            serde_json::from_str(r#"{"plate":{"objects":[{"mesh":1}]},"options":{"shards":4}}"#).unwrap();
        let flag = AtomicBool::new(false);
        let go = Cancellable {
            progress: &NoProgress,
            flag: &flag,
        };
        assert!(run_request_with(&req, &|_: &str| Ok(mesh.clone()), &go).is_ok());
        // Cancel from the progress callback, as a UI thread would from outside.
        let inner = StopAfterContours(&flag);
        let stop = Cancellable {
            progress: &inner,
            flag: &flag,
        };
        let err = run_request_with(&req, &|_: &str| Ok(mesh.clone()), &stop).unwrap_err();
        assert!(matches!(err, Error::Cancelled), "{err}");
        // Already set before the run starts.
        assert!(matches!(
            run_request_with(&req, &|_: &str| Ok(mesh.clone()), &stop),
            Err(Error::Cancelled)
        ));
    }

    #[test]
    fn rejects_unknown_version_and_engine() {
        let mesh = cube();
        for body in [
            r#"{"schemaVersion":2,"plate":{"objects":[{"mesh":1}]}}"#,
            r#"{"plate":{"objects":[{"mesh":1}]},"options":{"engine":"cura"}}"#,
        ] {
            let req: SliceRequest = serde_json::from_str(body).unwrap();
            assert!(run_request(&req, &|_: &str| Ok(mesh.clone())).is_err());
        }
    }
}
