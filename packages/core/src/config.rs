// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! The resolved settings `sx-core` reads, under Orca's key names.
//!
//! The wire form is the `PrintConfig` object from
//! `packages/contracts/src/settings.ts`: Orca keys with typed values. Orca's own
//! string forms ("15%", `["0.4"]`) are accepted too, so an exported Orca
//! profile can be passed straight in. Unknown keys are ignored here; the
//! settings schema in `sx-settings` owns validation and defaults.

use crate::error::{Error, Result};
use crate::par::Init as _;
use serde_json::Value;

/// G-code dialect. The names are Orca's `gcode_flavor` values; `Bambu` is Marlin 2 with the Bambu printers'
/// extras (the `.gcode.3mf` wrapper is the host's job).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum GcodeFlavor {
    /// Marlin before 2: `M204 S` for every acceleration, no junction deviation.
    #[serde(rename = "marlin")]
    Marlin,
    #[default]
    #[serde(rename = "marlin2")]
    Marlin2,
    #[serde(rename = "klipper")]
    Klipper,
    #[serde(rename = "reprapfirmware")]
    RepRapFirmware,
    #[serde(rename = "bambu")]
    Bambu,
    /// `RepRap` with Sprinter (`reprap`).
    #[serde(rename = "reprap")]
    Sprinter,
    #[serde(rename = "repetier")]
    Repetier,
    #[serde(rename = "teacup")]
    Teacup,
    #[serde(rename = "makerware")]
    MakerWare,
    #[serde(rename = "sailfish")]
    Sailfish,
    #[serde(rename = "mach3")]
    Mach3,
    #[serde(rename = "machinekit")]
    Machinekit,
    #[serde(rename = "smoothie")]
    Smoothie,
    #[serde(rename = "no-extrusion")]
    NoExtrusion,
    /// Ultimaker's firmware on the S3, S5 and S7: Marlin moves under a header the printer reads before it
    /// starts, and print core switches the firmware runs itself (`griffin.rs`).
    #[serde(rename = "griffin")]
    Griffin,
    /// Griffin's successor on the S6 and S8; the same G-code, named apart in the header.
    #[serde(rename = "cheetah")]
    Cheetah,
}

impl GcodeFlavor {
    /// Parses Orca's `gcode_flavor` values and the contract's `GcodeFlavor`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "marlin" | "marlinlegacy" => Some(Self::Marlin),
            "marlin2" => Some(Self::Marlin2),
            "klipper" => Some(Self::Klipper),
            "reprapfirmware" => Some(Self::RepRapFirmware),
            "bambu" => Some(Self::Bambu),
            "reprap" | "sprinter" => Some(Self::Sprinter),
            "repetier" => Some(Self::Repetier),
            "teacup" => Some(Self::Teacup),
            "makerware" => Some(Self::MakerWare),
            "sailfish" => Some(Self::Sailfish),
            "mach3" => Some(Self::Mach3),
            "machinekit" => Some(Self::Machinekit),
            "smoothie" => Some(Self::Smoothie),
            "no-extrusion" => Some(Self::NoExtrusion),
            "griffin" => Some(Self::Griffin),
            "cheetah" => Some(Self::Cheetah),
            _ => None,
        }
    }

    /// Marlin of either age: the flavors Orca writes machine limits, `M73`-style progress and object labels for.
    pub fn is_marlin(self) -> bool {
        matches!(self, Self::Marlin | Self::Marlin2 | Self::Bambu)
    }

    /// Ultimaker's Griffin or Cheetah.
    pub fn is_ultimaker(self) -> bool {
        matches!(self, Self::Griffin | Self::Cheetah)
    }
}

/// Sparse infill pattern. Only the patterns the core implements are listed;
/// others fall back to rectilinear with a warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InfillPattern {
    /// Parallel lines, direction alternating 90 degrees per layer.
    #[default]
    Rectilinear,
    /// Both directions on every layer.
    Grid,
    /// One fixed direction on every layer.
    Line,
    /// Three line sets at 60 degrees.
    Triangles,
    /// Two offset triangle sets.
    Stars,
    /// Three line sets that slide with height.
    Cubic,
    /// Two crossing sets that turn a little every layer.
    CrossHatch,
    Honeycomb,
    /// Honeycomb sliding sideways with height.
    Honeycomb3d,
    Gyroid,
    /// Loops offset inward from the outline.
    Concentric,
    /// Branching trees that hold up only what needs it.
    Lightning,
    /// Cubic lattice with small cells near the surface and big ones inside.
    AdaptiveCubic,
    /// Adaptive cubic that is dense only under top surfaces.
    SupportCubic,
    /// Rectilinear in one direction on every layer.
    AlignedRectilinear,
    /// Orca's quarter cubic: four line sets that slide with height.
    QuarterCubic,
    /// Orca's lateral lattice: two sets of slanted walls.
    LateralLattice,
    /// Space filling curves, anchored to the objects so every layer shares them.
    HilbertCurve,
    ArchimedeanChords,
    OctagramSpiral,
    /// Schwarz diamond lines, one curve per layer that stacks into a minimal surface.
    TpmsD,
    /// Fischer-Koch S minimal surface, traced with marching squares.
    TpmsFk,
    /// Honeycomb walls that lean with height, from Y shaped stacks of vertical sweeps.
    LateralHoneycomb,
    /// Rectilinear whose lines keep their place from layer to layer, joined in one direction.
    ZigZag,
    /// Zigzag whose lattice moves sideways by `infill_shift_step` every other layer.
    CrossZag,
    /// Zigzag skeleton inside a skin of cross zag, each at its own density and line width.
    LockedZag,
}

/// The pattern keys where Bambu Studio's `zig-zag` means rectilinear.
const ZIG_ZAG_KEYS: &[&str] = &[
    "sparse_infill_pattern",
    "top_surface_pattern",
    "bottom_surface_pattern",
    "internal_solid_infill_pattern",
    "ironing_pattern",
    "support_ironing_pattern",
];

impl InfillPattern {
    /// The pattern a setting value names, when the engine draws it. The straight line patterns of the surface
    /// settings (`monotonic`, `monotonicline`) are not here: they are rectilinear fills with their own joins.
    pub fn from_key(key: &str) -> Option<Self> {
        Some(match key {
            // `zig-zag` is Bambu Studio's name for rectilinear; our layer-consistent zigzag is `zigzag`, without the dash.
            "rectilinear" | "zig-zag" => Self::Rectilinear,
            "alignedrectilinear" => Self::AlignedRectilinear,
            "zigzag" => Self::ZigZag,
            "crosszag" => Self::CrossZag,
            "lockedzag" => Self::LockedZag,
            "line" => Self::Line,
            "grid" => Self::Grid,
            "triangles" => Self::Triangles,
            // Orca draws its tri-hexagon pattern with the stars fill.
            "stars" | "tri-hexagon" => Self::Stars,
            "cubic" => Self::Cubic,
            "adaptivecubic" => Self::AdaptiveCubic,
            "quartercubic" => Self::QuarterCubic,
            "supportcubic" => Self::SupportCubic,
            "lightning" => Self::Lightning,
            "honeycomb" => Self::Honeycomb,
            "3dhoneycomb" => Self::Honeycomb3d,
            "lateral-honeycomb" => Self::LateralHoneycomb,
            "lateral-lattice" => Self::LateralLattice,
            "crosshatch" => Self::CrossHatch,
            "tpmsd" => Self::TpmsD,
            "tpmsfk" => Self::TpmsFk,
            "gyroid" => Self::Gyroid,
            "concentric" => Self::Concentric,
            "hilbertcurve" => Self::HilbertCurve,
            "archimedeanchords" => Self::ArchimedeanChords,
            "octagramspiral" => Self::OctagramSpiral,
            _ => return None,
        })
    }

    /// True for the pattern drawn on the shared scanlines (rectilinear, as Orca's traversal);
    /// the rest are drawn over the sparse region as polygons.
    pub fn on_scanlines(self) -> bool {
        matches!(
            self,
            Self::Rectilinear | Self::AlignedRectilinear | Self::ZigZag | Self::CrossZag | Self::LockedZag
        )
    }
}

/// The order walls are printed in within an island.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WallSequence {
    /// Inner walls first, the outer wall last.
    #[default]
    InnerOuter,
    OuterInner,
    /// The first inner wall, then the outer wall, then the remaining inner walls.
    InnerOuterInner,
}

/// Where each wall loop starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SeamPosition {
    /// The rearmost point of the loop (the highest y, then the leftmost).
    #[default]
    Back,
    /// The point nearest to the nozzle when the loop starts.
    Nearest,
    /// A sharp corner, concave ones first, so seams stack in a line up the part
    /// and hide in the corners; the rearmost point when the loop is smooth.
    Aligned,
    /// [`Self::Aligned`] limited to the rear quarter of the loop.
    AlignedBack,
    /// A point chosen from the layer and the loop, the same on every run.
    Random,
}

/// How supports are laid out (`support_style`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SupportStyle {
    /// The type's own default: grid for normal supports, organic for tree supports.
    #[default]
    Default,
    /// Rectangular blocks around the overhang footprint (normal supports).
    Grid,
    /// Tight to the overhang (normal supports).
    Snug,
    TreeSlim,
    TreeStrong,
    TreeHybrid,
    TreeOrganic,
}

impl SupportStyle {
    /// Slim, strong and hybrid trees: Orca's `TreeSupport`, not the organic `TreeSupport3D`.
    pub fn is_classic_tree(self) -> bool {
        matches!(self, Self::TreeSlim | Self::TreeStrong | Self::TreeHybrid)
    }

    /// True for the tree styles.
    pub fn is_tree(self) -> bool {
        matches!(
            self,
            Self::TreeSlim | Self::TreeStrong | Self::TreeHybrid | Self::TreeOrganic
        )
    }
}

/// Tree support settings (`tree_support_*` keys, `OrcaSlicer`'s names and defaults).
#[derive(Debug, Clone, PartialEq)]
pub struct TreeSupportConfig {
    /// Slope of a branch from vertical, degrees, for the slim, strong and hybrid styles.
    pub branch_angle: f64,
    /// The same for the organic style.
    pub branch_angle_organic: f64,
    /// Widest a branch grows, mm (slim, strong, hybrid) and for organic.
    pub branch_diameter: f64,
    pub branch_diameter_organic: f64,
    /// How fast a branch widens going down, degrees.
    pub branch_diameter_angle: f64,
    /// Distance between branch tips, mm (slim, strong, hybrid) and for organic.
    pub branch_distance: f64,
    pub branch_distance_organic: f64,
    /// Diameter of a tip where it touches the part, mm.
    pub tip_diameter: f64,
    /// Walls around a branch; 0 lets the style decide.
    pub wall_count: u32,
    /// Brim under the branches that reach the bed.
    pub auto_brim: bool,
    pub brim_width: f64,
    /// Steeper than this a branch is slowed, degrees.
    pub angle_slow: f64,
    /// Share of the overhang area that gets tips.
    pub top_rate: f64,
}

impl Default for TreeSupportConfig {
    fn default() -> Self {
        Self {
            branch_angle: 40.0,
            branch_angle_organic: 40.0,
            branch_diameter: 5.0,
            branch_diameter_organic: 2.0,
            branch_diameter_angle: 5.0,
            branch_distance: 5.0,
            branch_distance_organic: 1.0,
            tip_diameter: 0.8,
            wall_count: 0,
            auto_brim: true,
            brim_width: 3.0,
            angle_slow: 25.0,
            top_rate: 30.0,
        }
    }
}

/// Support settings (`support_*` keys), used when `enable_support` is set.
#[derive(Debug, Clone, PartialEq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "one field per boolean setting of the profile"
)]
pub struct SupportConfig {
    /// A tree support type (`support_type` `tree(auto)` or `tree(manual)`); `style` says which kind of tree.
    pub tree: bool,
    pub style: SupportStyle,
    pub tree_settings: TreeSupportConfig,
    /// Overhangs narrower than this share of the line width overlap are left alone (`support_threshold_overlap`), percent.
    pub threshold_overlap: f64,
    /// Skip overhangs smaller than a few line widths (`support_remove_small_overhang`).
    pub remove_small_overhang: bool,
    /// Gap between the first layer of support and the part, mm.
    pub object_first_layer_gap: f64,
    /// Grow the support area by this much, mm.
    pub expansion: f64,
    /// A manual support type: supports print only where enforcers ask (enforcer volumes and painted support).
    pub manual: bool,
    /// Slope from horizontal below which an overhang gets support, degrees.
    pub threshold_angle: f64,
    pub on_build_plate_only: bool,
    pub xy_distance: f64,
    pub top_z_distance: f64,
    pub bottom_z_distance: f64,
    pub interface_top_layers: u32,
    /// Interface layers where support rests on the part; 0 has none.
    pub interface_bottom_layers: u32,
    /// Distance between base lines, mm.
    pub base_spacing: f64,
    /// Distance between interface lines, mm; 0 prints them solid.
    pub interface_spacing: f64,
    pub base_pattern: InfillPattern,
    pub speed: f64,
    pub interface_speed: f64,
    /// Direction of the base lines (`support_angle`), degrees; the interface runs a right angle across.
    pub angle: f64,
    /// Distance between bottom interface lines (`support_bottom_interface_spacing`), mm.
    pub bottom_interface_spacing: f64,
    /// `support_interface_pattern`.
    pub interface_pattern: InterfacePattern,
    /// One loop around each top contact area (`support_interface_loop_pattern`).
    pub interface_loops: bool,
    /// Ironing over the top contact layers (`support_ironing`, `_flow` percent, `_spacing` mm, `_pattern`).
    pub ironing: bool,
    pub ironing_flow: f64,
    pub ironing_spacing: f64,
    pub ironing_concentric: bool,
    /// Layers from the bed on which every overhang gets support whatever its angle (`enforce_support_layers`).
    pub enforce_layers: u32,
    /// No support under bridges (`bridge_no_support`).
    pub bridge_no_support: bool,
    /// Longest bridge left without support for tree supports (`max_bridge_length`), mm. 0 supports every bridge
    /// when support is on, and sets no limit for the long bridge warning when it is off.
    pub max_bridge_length: f64,
    /// The part's walls as the overhang detection sees them: wall loops, outer and inner wall width
    /// and the nozzle, mm. Filled from the print settings by [`PrintConfig::support_config`].
    pub walls: (u32, f64, f64, f64),
    /// Normal support's outer base lines sit half a line width inside the support area, so their edge is
    /// `xy_distance` from the part at any layer height (`support_base_edge_inset` `half_width`). False keeps them
    /// half a line spacing in (`half_spacing`, also when the key is not set). Tree and organic support ignore it.
    pub edge_half_width: bool,
}

/// The pattern of support interface layers (`support_interface_pattern`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InterfacePattern {
    /// Rectilinear, or concentric when the top gap is zero.
    #[default]
    Auto,
    Rectilinear,
    Concentric,
    /// Rectilinear turning a right angle on every interface layer.
    RectilinearInterlaced,
    Grid,
}

impl Default for SupportConfig {
    fn default() -> Self {
        Self {
            tree: false,
            style: SupportStyle::Default,
            tree_settings: TreeSupportConfig::default(),
            threshold_overlap: 50.0,
            remove_small_overhang: true,
            object_first_layer_gap: 0.2,
            expansion: 0.0,
            manual: false,
            threshold_angle: 30.0,
            on_build_plate_only: false,
            xy_distance: 0.35,
            top_z_distance: 0.2,
            bottom_z_distance: 0.2,
            interface_top_layers: 2,
            interface_bottom_layers: 0,
            base_spacing: 2.5,
            interface_spacing: 0.5,
            base_pattern: InfillPattern::Rectilinear,
            speed: 150.0,
            interface_speed: 80.0,
            angle: 0.0,
            bottom_interface_spacing: 0.5,
            interface_pattern: InterfacePattern::Auto,
            interface_loops: false,
            ironing: false,
            ironing_flow: 10.0,
            ironing_spacing: 0.1,
            ironing_concentric: false,
            enforce_layers: 0,
            bridge_no_support: false,
            max_bridge_length: 10.0,
            walls: (2, 0.42, 0.45, 0.4),
            edge_half_width: false,
        }
    }
}

/// Line widths set per feature, mm.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FeatureWidths {
    pub outer_wall: Option<f64>,
    pub inner_wall: Option<f64>,
    pub sparse_infill: Option<f64>,
    pub internal_solid_infill: Option<f64>,
    pub top_surface: Option<f64>,
    pub support: Option<f64>,
    /// Every line of the first layer.
    pub initial_layer: Option<f64>,
}

/// Every setting the core reads, in millimeters, mm/s, percent and Celsius.
#[derive(Debug, Clone, PartialEq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "one field per boolean setting of the profile"
)]
pub struct PrintConfig {
    pub layer_height: f64,
    pub initial_layer_print_height: f64,
    pub wall_loops: u32,
    pub wall_sequence: WallSequence,
    /// One wall only on the first layer.
    pub only_one_wall_first_layer: bool,
    /// Minimum thickness of the top and bottom shells, mm; 0 leaves the layer counts alone.
    pub top_shell_thickness: f64,
    pub bottom_shell_thickness: f64,
    pub top_shell_layers: u32,
    pub bottom_shell_layers: u32,
    /// Percent, 0 to 100.
    pub sparse_infill_density: f64,
    pub sparse_infill_pattern: InfillPattern,
    /// Set when `sparse_infill_pattern` named a pattern the core does not have.
    pub sparse_infill_pattern_fallback: Option<String>,
    /// Longest gap between infill line ends that is bridged along the region's edge, mm; 0 keeps lines separate.
    pub sparse_infill_anchor_max: f64,
    pub line_width: f64,
    /// Widths that differ from `line_width` per feature (walls, infill, top surface and the first layer);
    /// `None` keeps the general line width. See [`PrintConfig::outer_wall_width`] and the like.
    pub feature_widths: FeatureWidths,
    /// Each feature's own line width on the first layer, mm (`initial_layer_outer_wall_line_width` and the like). With
    /// any of them set the first layer prints these widths at its own height ([`PrintConfig::for_first_layer`]); a
    /// feature without one takes the first layer's line width. `initial_layer` is not used here.
    pub first_layer_widths: FeatureWidths,
    /// Set on the settings [`PrintConfig::for_first_layer`] made from first layer widths per feature.
    pub(crate) on_first_layer: bool,
    /// Set on the settings [`PrintConfig::for_first_layer`] made from `initial_layer_line_width`, where every line
    /// prints at that width.
    pub(crate) first_layer_line: bool,
    /// Set on every settings [`PrintConfig::for_first_layer`] made: the print's first layer, whose modifiers and parts
    /// print their own first layer settings too.
    pub(crate) first_layer: bool,
    /// Percent of the line width.
    pub infill_wall_overlap: f64,
    pub brim_width: f64,
    /// Loops of skirt around the first layers, 0 is off.
    pub skirt_loops: u32,
    /// Gap between the part (or its brim) and the skirt, mm.
    pub skirt_distance: f64,
    /// Layers the skirt is printed on.
    pub skirt_height: u32,
    pub enable_support: bool,
    pub support: SupportConfig,
    pub nozzle_diameter: f64,
    /// Per filament slot, index 0 is slot 1. The last entry repeats for higher slots.
    pub nozzle_temperature: Vec<f64>,
    pub hot_plate_temp: f64,
    pub filament_diameter: f64,
    /// g/cm3, per slot.
    pub filament_density: Vec<f64>,
    /// Money per kg, per slot.
    pub filament_cost: Vec<f64>,
    pub printable_area: Vec<[f64; 2]>,
    pub printable_height: f64,
    pub gcode_flavor: GcodeFlavor,
    pub outer_wall_speed: f64,
    pub inner_wall_speed: f64,
    pub sparse_infill_speed: f64,
    pub internal_solid_infill_speed: f64,
    pub top_surface_speed: f64,
    pub initial_layer_speed: f64,
    pub initial_layer_infill_speed: f64,
    pub travel_speed: f64,
    pub retraction_length: f64,
    pub retraction_speed: f64,
    pub retraction_minimum_travel: f64,
    /// Every key the config object carried, as given: custom G-code templates read
    /// the profile's other settings from here.
    pub raw: serde_json::Map<String, Value>,
    /// original tables retained for later nozzle selection.
    #[doc(hidden)]
    pub variant_sources: serde_json::Map<String, Value>,
    /// The moment of slicing for the date variables of custom G-code (`year` to `second`): Unix seconds and the
    /// offset of local time from UTC in minutes. Without it, native builds read the system clock in UTC and
    /// WASM builds read 1970.
    pub now: Option<(i64, i32)>,
    /// Limits of the target printer, for the G-code linter and the clamps.
    pub limits: crate::gcode_lint::Limits,
    /// Custom G-code came from somewhere other than the person's own settings
    /// (a project, a shared preset, a library file or a tool call).
    pub untrusted_gcode: bool,
    /// The request's `layerTopsMm` are exact (`layerTopsExact`, a plate's own layer heights): no fixed layers are kept
    /// where colors change, and they follow the plate's Z shrinkage compensation.
    pub layer_tops_exact: bool,
    /// The exact tops are a sliced job's own layers (`layerTopsSliced`, a resume's), already stretched by any Z
    /// shrinkage compensation, so they are kept as given. Exact tops without it were drawn on the model and stretch.
    pub layer_tops_sliced: bool,
    /// Custom G-code keys linted as trusted even when `untrusted_gcode` is set: the caller checked their text
    /// is the printer maker's stock text.
    pub trusted_gcode_keys: Vec<String>,
    /// Lift the nozzle by this much on travels that retract, mm; 0 is off.
    pub z_hop: f64,
    /// Lift only when the nozzle is above / below these heights (below 0 means no limit).
    pub retract_lift_above: f64,
    pub retract_lift_below: f64,
    /// Speed of the unretract, mm/s; 0 uses `retraction_speed`.
    pub deretraction_speed: f64,
    /// Extra filament pushed after an unretract, mm.
    pub retract_restart_extra: f64,
    /// Wipe: move back along the last path while retracting.
    pub wipe: bool,
    pub wipe_distance: f64,
    pub fan_min_speed: f64,
    pub fan_max_speed: f64,
    /// Layers taking longer than this print at the minimum fan speed, shorter ones ramp toward the maximum, s.
    pub fan_cooling_layer_time: f64,
    pub close_fan_the_first_x_layers: u32,
    /// Fan speed on bridges and overhang walls, percent; used when `enable_overhang_bridge_fan`.
    pub overhang_fan_speed: f64,
    pub enable_overhang_bridge_fan: bool,
    /// Slow a layer down until it takes `slow_down_layer_time`, but not below `slow_down_min_speed`.
    pub slow_down_for_layer_cooling: bool,
    pub slow_down_layer_time: f64,
    pub slow_down_min_speed: f64,
    /// Temperatures of the first layer; empty means the same as the rest.
    pub nozzle_temperature_initial_layer: Vec<f64>,
    /// Bed temperature of the first layer; 0 means the same as the rest.
    pub hot_plate_temp_initial_layer: f64,
    /// Extrusion multiplier per slot; 1 leaves the geometric flow alone.
    pub filament_flow_ratio: Vec<f64>,
    /// Speed for walls hanging over the layer below by 25, 50, 75 and 100
    /// percent of the line width, mm/s; 0 keeps the wall speed.
    pub overhang_speed: [f64; 4],
    pub seam_position: SeamPosition,
    /// Bridge speed, mm/s.
    pub bridge_speed: f64,
    /// Speed of gap fill beads, mm/s.
    pub gap_infill_speed: f64,
    /// Speed of internal bridges (solid infill over sparse infill), mm/s.
    pub internal_bridge_speed: f64,
    /// Bridge extrusion multiplier applied to a round strand of the nozzle diameter.
    pub bridge_flow: f64,
    /// Bridges are round strands of the nozzle diameter (true) or ordinary flat beads (false).
    pub thick_bridges: bool,
    pub enable_pressure_advance: bool,
    /// Pressure advance (Klipper `ADVANCE`, Marlin `K`) per slot; used when enabled.
    pub pressure_advance: Vec<f64>,
}

/// The settings schema's defaults (`packages/settings/defaults.json`: key to `[group, value]`), embedded once.
pub(crate) const SCHEMA_DEFAULTS: &str = include_str!(concat!(env!("OUT_DIR"), "/defaults.json"));

/// Whether `config` names a wall generator (`wall_generator`, or the older `perimeter_generator`).
pub(crate) fn names_wall_generator(config: &serde_json::Map<String, Value>) -> bool {
    ["wall_generator", "perimeter_generator"]
        .iter()
        .any(|k| config.contains_key(*k))
}

/// The wall generator a config that names none prints with: classic when its `printer_model` is a Bambu Lab printer
/// (the generator every Bambu Lab preset uses), else the settings schema's default (aegis).
pub fn default_wall_generator(config: &serde_json::Map<String, Value>) -> String {
    let bambu = config.get("printer_model").is_some_and(|m| {
        let m = m.as_array().and_then(|a| a.first()).unwrap_or(m);
        m.as_str().is_some_and(|m| m.starts_with("Bambu Lab"))
    });
    if bambu {
        return "classic".to_owned();
    }
    match process_defaults().get("wall_generator") {
        Some(Value::String(g)) => g.clone(),
        _ => "classic".to_owned(),
    }
}

/// The settings schema's default for `key`, the value the app shows for a key a request leaves out. None for a key the
/// schema does not have.
pub(crate) fn schema_default(key: &str) -> Option<&'static Value> {
    static ALL: std::sync::OnceLock<serde_json::Map<String, Value>> = std::sync::OnceLock::new();
    ALL.once(|| {
        let mut out = serde_json::Map::new();
        if let Ok(Value::Object(all)) = serde_json::from_str::<Value>(SCHEMA_DEFAULTS) {
            for (key, entry) in all {
                if let Some([_, value]) = entry.as_array().map(Vec::as_slice) {
                    out.insert(key, value.clone());
                }
            }
        }
        out
    })
    .get(key)
}

/// The process keys of the schema defaults as one object. Printer and filament keys come from their profiles.
fn process_defaults() -> Value {
    let mut out = serde_json::Map::new();
    if let Ok(Value::Object(all)) = serde_json::from_str::<Value>(SCHEMA_DEFAULTS) {
        for (key, entry) in all {
            if let Some([scope, value]) = entry.as_array().map(Vec::as_slice)
                && scope == "process"
            {
                out.insert(key, value.clone());
            }
        }
    }
    Value::Object(out)
}

impl Default for PrintConfig {
    /// The settings schema's process defaults (what the app starts from) over the engine's own machine and
    /// filament values: a 256 mm Marlin 2 bed, 0.4 mm nozzle, PLA at 220 C. Any host that leaves a key out
    /// gets the same value the app shows.
    fn default() -> Self {
        static DEFAULT: std::sync::OnceLock<PrintConfig> = std::sync::OnceLock::new();
        DEFAULT
            .once(|| {
                let mut c = Self::builtin();
                // The schema's values all parse; a bad one would leave the engine's own.
                let _ = c.apply_value(&process_defaults());
                c
            })
            .clone()
    }
}

impl PrintConfig {
    /// The engine's own values, under the schema defaults.
    pub(crate) fn builtin() -> Self {
        Self {
            layer_height: 0.2,
            initial_layer_print_height: 0.2,
            wall_loops: 2,
            wall_sequence: WallSequence::InnerOuter,
            only_one_wall_first_layer: false,
            top_shell_thickness: 0.0,
            bottom_shell_thickness: 0.0,
            top_shell_layers: 5,
            bottom_shell_layers: 3,
            sparse_infill_density: 15.0,
            sparse_infill_pattern: InfillPattern::Rectilinear,
            sparse_infill_pattern_fallback: None,
            sparse_infill_anchor_max: 20.0,
            line_width: 0.42,
            feature_widths: FeatureWidths::default(),
            first_layer_widths: FeatureWidths::default(),
            on_first_layer: false,
            first_layer_line: false,
            first_layer: false,
            infill_wall_overlap: 15.0,
            brim_width: 5.0,
            skirt_loops: 0,
            skirt_distance: 2.0,
            skirt_height: 1,
            enable_support: false,
            support: SupportConfig::default(),
            nozzle_diameter: 0.4,
            nozzle_temperature: vec![220.0],
            hot_plate_temp: 55.0,
            filament_diameter: 1.75,
            filament_density: vec![1.24],
            filament_cost: vec![0.0],
            printable_area: vec![[0.0, 0.0], [256.0, 0.0], [256.0, 256.0], [0.0, 256.0]],
            printable_height: 250.0,
            gcode_flavor: GcodeFlavor::Marlin2,
            outer_wall_speed: 200.0,
            inner_wall_speed: 300.0,
            sparse_infill_speed: 270.0,
            internal_solid_infill_speed: 250.0,
            top_surface_speed: 200.0,
            initial_layer_speed: 50.0,
            initial_layer_infill_speed: 105.0,
            travel_speed: 500.0,
            retraction_length: 0.8,
            retraction_speed: 30.0,
            retraction_minimum_travel: 1.0,
            raw: serde_json::Map::new(),
            variant_sources: serde_json::Map::new(),
            now: None,
            limits: crate::gcode_lint::Limits::default(),
            untrusted_gcode: true,
            layer_tops_exact: false,
            layer_tops_sliced: false,
            trusted_gcode_keys: Vec::new(),
            z_hop: 0.0,
            retract_lift_above: 0.0,
            retract_lift_below: 0.0,
            deretraction_speed: 0.0,
            retract_restart_extra: 0.0,
            wipe: false,
            wipe_distance: 1.0,
            fan_min_speed: 35.0,
            fan_max_speed: 100.0,
            fan_cooling_layer_time: 60.0,
            close_fan_the_first_x_layers: 1,
            overhang_fan_speed: 100.0,
            enable_overhang_bridge_fan: true,
            slow_down_for_layer_cooling: true,
            slow_down_layer_time: 4.0,
            slow_down_min_speed: 10.0,
            nozzle_temperature_initial_layer: Vec::new(),
            hot_plate_temp_initial_layer: 0.0,
            filament_flow_ratio: vec![1.0],
            seam_position: SeamPosition::Back,
            overhang_speed: [0.0; 4],
            bridge_speed: 50.0,
            gap_infill_speed: 250.0,
            // 150 percent of the bridge speed, as when the setting is absent.
            internal_bridge_speed: 75.0,
            bridge_flow: 1.0,
            // Orca 2.4.2's default: external bridges are flat beads at the usual spacing.
            thick_bridges: false,
            enable_pressure_advance: false,
            pressure_advance: vec![0.0],
        }
    }
}

/// A plate's own settings (a project's, a request's config, a preset given for the whole plate) without the
/// per-feature filament names they leave unread: Bambu Studio prints a project's `wall_filament`,
/// `sparse_infill_filament` and `solid_infill_filament` on nothing. An object's, a part's, a modifier's or a height
/// range's own values still count. [`PrintConfig::from_value`] reads its value this way.
pub fn plate_value(v: &Value) -> std::borrow::Cow<'_, Value> {
    crate::legacy::plate_value(v)
}

impl PrintConfig {
    /// Reads a config object with Orca keys. Missing keys keep the defaults.
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        let v: Value = serde_json::from_slice(bytes).map_err(|e| Error::Config {
            key: "(root)",
            reason: e.to_string(),
        })?;
        Self::from_value(&v)
    }

    /// Same as [`Self::from_json`] for an already parsed value.
    pub fn from_value(v: &Value) -> Result<Self> {
        // A plate's own settings: the per-feature filament names they leave unread go ([`plate_value`]).
        let v = plate_value(v);
        let v = v.as_ref();
        let mut c = Self::default();
        c.gaps_follow_layer_height(v, |key| v.get(key).is_some());
        c.apply_value(v)?;
        if !v.as_object().is_some_and(names_wall_generator) {
            c.stock_walls();
        }
        c.check()?;
        Ok(c)
    }

    /// Before `v` is applied: when it sets a layer height, the support Z gaps no settings give (`given` false for the
    /// key) follow that height instead of keeping the schema's default.
    pub(crate) fn gaps_follow_layer_height(&mut self, v: &Value, given: impl Fn(&str) -> bool) {
        if v.get("layer_height").is_none() {
            return;
        }
        for key in ["support_top_z_distance", "support_bottom_z_distance"] {
            if !given(key) {
                self.raw.insert(key.to_owned(), Value::String("auto".to_owned()));
            }
        }
    }

    /// The wall generator for a config whose layers name none: the one its printer's presets use, classic on a
    /// Bambu Lab printer, else the settings schema's default ([`default_wall_generator`]).
    pub fn stock_walls(&mut self) {
        let generator = default_wall_generator(&self.raw);
        if self.raw.get("wall_generator").and_then(Value::as_str) != Some(generator.as_str()) {
            self.raw
                .insert("wall_generator".to_owned(), Value::String(generator));
        }
    }

    /// [`Self::apply_value`] and [`Self::check`], one key at a time where it has to be: a key whose value cannot be
    /// read, or is out of range, is left out (the setting keeps what it had) and comes back in the list, and every
    /// other key applies. Fails only for what no key can be blamed for (a value that is not an object, or settings
    /// that only fail together).
    pub fn apply_value_lenient(&mut self, v: &Value) -> Result<Vec<ConfigIssue>> {
        let Value::Object(map) = v else {
            return self.apply_value(v).map(|()| Vec::new());
        };
        let mut map = map.clone();
        let mut issues = Vec::new();
        loop {
            let mut c = self.clone();
            let applied = c.apply_value(&Value::Object(map.clone()));
            // A layer height below 0.04 mm or taller than the nozzle refuses the slice: printing it at the default
            // height instead would be a different print from the one asked for.
            if applied.is_ok() {
                c.check_layer_height()?;
            }
            match applied.and_then(|()| c.check()) {
                Ok(()) => {
                    *self = c;
                    return Ok(issues);
                }
                Err(Error::Config { key, reason }) if map.contains_key(key) => {
                    let value = map.remove(key).unwrap_or_default();
                    issues.push(ConfigIssue {
                        key: key.to_owned(),
                        value,
                        reason,
                        object: None,
                    });
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Applies the keys of a config object on top of these settings (a height
    /// range or per-object override). Keys not in the object keep their
    /// value. Does not run [`Self::check`].
    pub fn apply_value(&mut self, v: &Value) -> Result<()> {
        let Some(incoming) = v.as_object() else {
            return self.apply_flat_value(v);
        };
        if self.variant_sources.is_empty()
            && !crate::variants::has_tables(&self.raw)
            && !crate::variants::has_tables(incoming)
        {
            return self.apply_flat_value(v);
        }
        let mut next = self.clone();
        let mut raw = self.raw.clone();
        raw.extend(incoming.clone());
        for key in incoming.keys() {
            next.variant_sources.remove(key);
        }
        next.variant_sources.extend(crate::variants::sources(&raw));
        raw.extend(next.variant_sources.clone());
        let mut effective = incoming.clone();
        effective.extend(crate::variants::select(&raw)?);
        next.apply_flat_value(&Value::Object(effective))?;
        *self = next;
        Ok(())
    }

    pub(crate) fn refresh_variants(&mut self) -> Result<Vec<crate::preflight::Issue>> {
        if self.variant_sources.is_empty() {
            return Ok(Vec::new());
        }
        let mut raw = self.raw.clone();
        raw.extend(self.variant_sources.clone());
        self.apply_flat_value(&Value::Object(crate::variants::select(&raw)?))?;
        self.check()?;
        let limits = self.limits;
        let issues = crate::preflight::clamp_config(self, &limits);
        if crate::preflight::blocks(&issues) {
            return Err(Error::Blocked(crate::preflight::blocking_text(&issues)));
        }
        Ok(issues)
    }

    fn apply_flat_value(&mut self, v: &Value) -> Result<()> {
        let Value::Object(map) = v else {
            return Err(Error::Config {
                key: "(root)",
                reason: "expected an object".to_owned(),
            });
        };
        // Older and other slicers' names of the per-feature filament keys set ours too (`crate::legacy`).
        let current = crate::legacy::with_current_names(map);
        let map = current.as_ref().unwrap_or(map);
        // Bambu Studio writes `zig-zag` for rectilinear in its pattern keys (the importers rename it; a request that
        // skips them still means rectilinear). Our layer-consistent zigzag is `zigzag`, without the dash.
        let renamed;
        let map = if ZIG_ZAG_KEYS
            .iter()
            .any(|k| map.get(*k).and_then(Value::as_str) == Some("zig-zag"))
        {
            let mut m = map.clone();
            for k in ZIG_ZAG_KEYS {
                if m.get(*k).and_then(Value::as_str) == Some("zig-zag") {
                    m.insert((*k).to_owned(), Value::String("rectilinear".to_owned()));
                }
            }
            renamed = m;
            &renamed
        } else {
            map
        };
        // Per-extruder values ("50,nil" or ["50", "nil"]): a `nil` slot is unset and keeps what the settings had for
        // that slot ([`fill_nil_slots`]).
        let filled = fill_nil_slots(map, &self.raw);
        let map = filled.as_ref().unwrap_or(map);
        let c = self;
        for (k, v) in map {
            // Never kept from a file: it runs programs or carries a credential.
            if !crate::preflight::is_never_imported(k) {
                c.raw.insert(k.clone(), v.clone());
            }
        }
        // A value whose first slot is still `nil` leaves its setting as it was.
        let get = |k: &str| map.get(k).filter(|v| !nil_first(v));
        macro_rules! float {
            ($key:ident) => {
                if let Some(x) = get(stringify!($key)) {
                    c.$key = num(x).ok_or_else(|| bad(stringify!($key)))?;
                }
            };
        }
        macro_rules! uint {
            ($key:ident) => {
                if let Some(x) = get(stringify!($key)) {
                    let n = num(x).ok_or_else(|| bad(stringify!($key)))?;
                    if !(0.0..=1000.0).contains(&n) {
                        return Err(bad(stringify!($key)));
                    }
                    #[allow(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        reason = "range checked above"
                    )]
                    {
                        c.$key = n.round() as u32;
                    }
                }
            };
        }
        macro_rules! floats {
            ($key:ident) => {
                if let Some(x) = get(stringify!($key)) {
                    c.$key = nums(x).ok_or_else(|| bad(stringify!($key)))?;
                }
            };
        }
        float!(layer_height);
        float!(initial_layer_print_height);
        uint!(wall_loops);
        uint!(top_shell_layers);
        uint!(bottom_shell_layers);
        float!(sparse_infill_density);
        float!(infill_wall_overlap);
        float!(brim_width);
        float!(printable_height);
        float!(outer_wall_speed);
        float!(inner_wall_speed);
        float!(sparse_infill_speed);
        float!(internal_solid_infill_speed);
        float!(top_surface_speed);
        float!(initial_layer_speed);
        float!(initial_layer_infill_speed);
        float!(travel_speed);
        float!(bridge_speed);
        float!(gap_infill_speed);
        // Orca's `internal_bridge_speed` is a speed or a percent of `bridge_speed`, 150 percent by default.
        // Read from everything applied so far, so an override of either key keeps the rule.
        c.internal_bridge_speed = match c.raw.get("internal_bridge_speed").filter(|v| !nil_first(v)) {
            Some(x) => {
                let v = num(x).ok_or_else(|| bad("internal_bridge_speed"))?;
                let percent = first_text(x).is_some_and(|t| t.ends_with('%'));
                if percent { c.bridge_speed * v / 100.0 } else { v }
            }
            None => c.bridge_speed * 1.5,
        };
        float!(bridge_flow);
        for (i, key) in [
            "overhang_1_4_speed",
            "overhang_2_4_speed",
            "overhang_3_4_speed",
            "overhang_4_4_speed",
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(x) = get(key) {
                let v = num(x).ok_or_else(|| bad(key))?;
                if let Some(slot) = c.overhang_speed.get_mut(i) {
                    *slot = v;
                }
            }
        }
        if let Some(x) = get("enable_overhang_speed")
            && !flag(x).ok_or_else(|| bad("enable_overhang_speed"))?
        {
            c.overhang_speed = [0.0; 4];
        }
        floats!(nozzle_temperature);
        floats!(filament_density);
        floats!(filament_cost);
        floats!(filament_flow_ratio);
        floats!(pressure_advance);
        for (key, dst) in [
            ("nozzle_diameter", &mut c.nozzle_diameter),
            ("filament_diameter", &mut c.filament_diameter),
            ("hot_plate_temp", &mut c.hot_plate_temp),
            ("retraction_length", &mut c.retraction_length),
            ("retraction_speed", &mut c.retraction_speed),
            ("retraction_minimum_travel", &mut c.retraction_minimum_travel),
            ("top_shell_thickness", &mut c.top_shell_thickness),
            ("bottom_shell_thickness", &mut c.bottom_shell_thickness),
            ("z_hop", &mut c.z_hop),
            ("retract_lift_above", &mut c.retract_lift_above),
            ("retract_lift_below", &mut c.retract_lift_below),
            ("deretraction_speed", &mut c.deretraction_speed),
            ("retract_restart_extra", &mut c.retract_restart_extra),
            ("wipe_distance", &mut c.wipe_distance),
            ("fan_min_speed", &mut c.fan_min_speed),
            ("fan_max_speed", &mut c.fan_max_speed),
            ("fan_cooling_layer_time", &mut c.fan_cooling_layer_time),
            ("overhang_fan_speed", &mut c.overhang_fan_speed),
            ("slow_down_layer_time", &mut c.slow_down_layer_time),
            ("slow_down_min_speed", &mut c.slow_down_min_speed),
            (
                "hot_plate_temp_initial_layer",
                &mut c.hot_plate_temp_initial_layer,
            ),
        ] {
            if let Some(x) = get(key) {
                *dst = nums(x).and_then(|v| v.first().copied()).ok_or_else(|| bad(key))?;
            }
        }
        if let Some(x) = get("enable_support") {
            c.enable_support = flag(x).ok_or_else(|| bad("enable_support"))?;
        }
        // The Z gaps between support and part follow the layer height unless they are given: one layer, at most
        // 0.2 mm, which is what the vendor presets set for each layer height (Bambu Studio and Orca keep a preset's
        // gap when only the layer height changes; a 0.2 mm gap on 0.08 mm layers rounds to three layers there).
        // `auto` asks for the same.
        let auto_gap = c.layer_height.min(0.2);
        let gap_auto = |k: &str| match c.raw.get(k) {
            None => true,
            Some(Value::String(t)) => t.trim().eq_ignore_ascii_case("auto"),
            _ => false,
        };
        let (top_auto, bottom_auto) = (
            gap_auto("support_top_z_distance"),
            gap_auto("support_bottom_z_distance"),
        );
        {
            let sc = &mut c.support;
            if let Some(Value::String(t)) = get("support_type") {
                sc.tree = t.starts_with("tree");
                sc.manual = t.contains("manual");
            }
            if let Some(Value::String(t)) = get("support_style") {
                sc.style = match t.as_str() {
                    "default" => SupportStyle::Default,
                    "grid" => SupportStyle::Grid,
                    "snug" => SupportStyle::Snug,
                    "tree_slim" => SupportStyle::TreeSlim,
                    "tree_strong" => SupportStyle::TreeStrong,
                    "tree_hybrid" => SupportStyle::TreeHybrid,
                    // Orca's value is `organic`; `tree_organic` is kept as an alias.
                    "organic" | "tree_organic" => SupportStyle::TreeOrganic,
                    _ => return Err(bad("support_style")),
                };
            }
            let tr = &mut sc.tree_settings;
            for (key, dst) in [
                ("tree_support_branch_angle", &mut tr.branch_angle),
                ("tree_support_branch_angle_organic", &mut tr.branch_angle_organic),
                ("tree_support_branch_diameter", &mut tr.branch_diameter),
                (
                    "tree_support_branch_diameter_organic",
                    &mut tr.branch_diameter_organic,
                ),
                (
                    "tree_support_branch_diameter_angle",
                    &mut tr.branch_diameter_angle,
                ),
                ("tree_support_branch_distance", &mut tr.branch_distance),
                (
                    "tree_support_branch_distance_organic",
                    &mut tr.branch_distance_organic,
                ),
                ("tree_support_tip_diameter", &mut tr.tip_diameter),
                ("tree_support_brim_width", &mut tr.brim_width),
                ("tree_support_angle_slow", &mut tr.angle_slow),
                ("tree_support_top_rate", &mut tr.top_rate),
                ("support_threshold_overlap", &mut sc.threshold_overlap),
                ("support_object_first_layer_gap", &mut sc.object_first_layer_gap),
                ("support_expansion", &mut sc.expansion),
            ] {
                if let Some(x) = get(key) {
                    *dst = num(x).ok_or_else(|| bad(key))?;
                }
            }
            // a project that sets a plain branch key but not its organic twin keeps one value for every tree
            // style, so organic trees take the plain value
            for (plain, twin, value, dst) in [
                (
                    "tree_support_branch_angle",
                    "tree_support_branch_angle_organic",
                    tr.branch_angle,
                    &mut tr.branch_angle_organic,
                ),
                (
                    "tree_support_branch_diameter",
                    "tree_support_branch_diameter_organic",
                    tr.branch_diameter,
                    &mut tr.branch_diameter_organic,
                ),
                (
                    "tree_support_branch_distance",
                    "tree_support_branch_distance_organic",
                    tr.branch_distance,
                    &mut tr.branch_distance_organic,
                ),
            ] {
                if get(plain).is_some() && !map.contains_key(twin) {
                    *dst = value;
                }
            }
            if let Some(x) = get("tree_support_wall_count") {
                let n = num(x).ok_or_else(|| bad("tree_support_wall_count"))?;
                // bambu studio's -1 is auto, orca's 0
                let n = if (n + 1.0).abs() < 1e-9 { 0.0 } else { n };
                if !(0.0..=20.0).contains(&n) {
                    return Err(bad("tree_support_wall_count"));
                }
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "range checked above"
                )]
                {
                    tr.wall_count = n.round() as u32;
                }
            }
            for (key, dst) in [
                ("tree_support_auto_brim", &mut tr.auto_brim),
                ("support_remove_small_overhang", &mut sc.remove_small_overhang),
            ] {
                if let Some(x) = get(key) {
                    *dst = flag(x).ok_or_else(|| bad(key))?;
                }
            }
            for (key, dst) in [
                ("support_threshold_angle", &mut sc.threshold_angle),
                ("support_object_xy_distance", &mut sc.xy_distance),
                ("support_base_pattern_spacing", &mut sc.base_spacing),
                ("support_interface_spacing", &mut sc.interface_spacing),
                ("support_speed", &mut sc.speed),
                ("support_interface_speed", &mut sc.interface_speed),
                ("support_angle", &mut sc.angle),
                (
                    "support_bottom_interface_spacing",
                    &mut sc.bottom_interface_spacing,
                ),
                ("support_ironing_flow", &mut sc.ironing_flow),
                ("support_ironing_spacing", &mut sc.ironing_spacing),
                ("max_bridge_length", &mut sc.max_bridge_length),
            ] {
                if let Some(x) = get(key) {
                    *dst = num(x).ok_or_else(|| bad(key))?;
                }
            }
            for (key, auto, dst) in [
                ("support_top_z_distance", top_auto, &mut sc.top_z_distance),
                (
                    "support_bottom_z_distance",
                    bottom_auto,
                    &mut sc.bottom_z_distance,
                ),
            ] {
                if auto {
                    *dst = auto_gap;
                } else if let Some(x) = get(key) {
                    *dst = num(x).ok_or_else(|| bad(key))?;
                }
            }
            for (key, dst) in [
                ("support_interface_loop_pattern", &mut sc.interface_loops),
                ("support_ironing", &mut sc.ironing),
                ("bridge_no_support", &mut sc.bridge_no_support),
            ] {
                if let Some(x) = get(key) {
                    *dst = flag(x).ok_or_else(|| bad(key))?;
                }
            }
            if let Some(x) = get("enforce_support_layers") {
                let n = num(x).ok_or_else(|| bad("enforce_support_layers"))?;
                if !(0.0..=100_000.0).contains(&n) {
                    return Err(bad("enforce_support_layers"));
                }
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "range checked above"
                )]
                {
                    sc.enforce_layers = n.round() as u32;
                }
            }
            if let Some(Value::String(p)) = get("support_interface_pattern") {
                sc.interface_pattern = match p.as_str() {
                    "auto" | "default" => InterfacePattern::Auto,
                    "rectilinear" => InterfacePattern::Rectilinear,
                    "concentric" => InterfacePattern::Concentric,
                    "rectilinear_interlaced" => InterfacePattern::RectilinearInterlaced,
                    "grid" => InterfacePattern::Grid,
                    _ => return Err(bad("support_interface_pattern")),
                };
            }
            if let Some(Value::String(p)) = get("support_base_edge_inset") {
                sc.edge_half_width = match p.as_str() {
                    "half_spacing" => false,
                    "half_width" => true,
                    _ => return Err(bad("support_base_edge_inset")),
                };
            }
            if let Some(Value::String(p)) = get("support_ironing_pattern") {
                sc.ironing_concentric = p == "concentric";
            }
            if let Some(x) = get("support_interface_top_layers") {
                let n = num(x).ok_or_else(|| bad("support_interface_top_layers"))?;
                if !(0.0..=50.0).contains(&n) {
                    return Err(bad("support_interface_top_layers"));
                }
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "range checked above"
                )]
                {
                    sc.interface_top_layers = n.round() as u32;
                }
            }
            if let Some(x) = get("support_interface_bottom_layers") {
                let n = num(x).ok_or_else(|| bad("support_interface_bottom_layers"))?;
                if !(-1.0..=50.0).contains(&n) {
                    return Err(bad("support_interface_bottom_layers"));
                }
                // -1 is "the same as the top".
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "range checked above"
                )]
                {
                    sc.interface_bottom_layers = if n < 0.0 {
                        sc.interface_top_layers
                    } else {
                        n.round() as u32
                    };
                }
            }
            if let Some(x) = get("support_on_build_plate_only") {
                sc.on_build_plate_only = flag(x).ok_or_else(|| bad("support_on_build_plate_only"))?;
            }
            if let Some(Value::String(p)) = get("support_base_pattern") {
                sc.base_pattern = match p.as_str() {
                    "rectilinear-grid" => InfillPattern::Grid,
                    "honeycomb" => InfillPattern::Honeycomb,
                    _ => InfillPattern::Rectilinear,
                };
            }
        }
        for (key, dst) in [
            ("wipe", &mut c.wipe),
            ("only_one_wall_first_layer", &mut c.only_one_wall_first_layer),
            ("thick_bridges", &mut c.thick_bridges),
            ("enable_overhang_bridge_fan", &mut c.enable_overhang_bridge_fan),
            ("slow_down_for_layer_cooling", &mut c.slow_down_for_layer_cooling),
        ] {
            if let Some(x) = get(key) {
                *dst = flag(x).ok_or_else(|| bad(key))?;
            }
        }
        for (key, dst) in [
            ("skirt_loops", &mut c.skirt_loops),
            ("skirt_height", &mut c.skirt_height),
        ] {
            if let Some(x) = get(key) {
                let n = num(x).ok_or_else(|| bad(key))?;
                if !(0.0..=1000.0).contains(&n) {
                    return Err(bad(key));
                }
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "range checked above"
                )]
                {
                    *dst = n.round() as u32;
                }
            }
        }
        if let Some(x) = get("skirt_distance") {
            c.skirt_distance = num(x).ok_or_else(|| bad("skirt_distance"))?;
        }
        // Read where the skirt is planned (`session::skirt_brim`); checked here so a wrong value is refused.
        if let Some(x) = get("skirt_brim_edge")
            && !matches!(x, Value::String(e) if e == "printed" || e == "nominal")
        {
            return Err(bad("skirt_brim_edge"));
        }
        // Read where the brim's loops are counted (`session::brim_loops`); checked here so a wrong value is refused.
        if let Some(x) = get("brim_loop_rounding")
            && !matches!(x, Value::String(e) if e == "even" || e == "whole")
        {
            return Err(bad("brim_loop_rounding"));
        }
        // Read where the objects of a layer are put in order (`objorder::rule`); checked here so a wrong value is
        // refused.
        if let Some(x) = get("object_order_rule")
            && !matches!(x, Value::String(e) if e == "origin_last" || e == "chain")
        {
            return Err(bad("object_order_rule"));
        }
        if let Some(x) = get("close_fan_the_first_x_layers") {
            let n = num(x).ok_or_else(|| bad("close_fan_the_first_x_layers"))?;
            if !(0.0..=1000.0).contains(&n) {
                return Err(bad("close_fan_the_first_x_layers"));
            }
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "range checked above"
            )]
            {
                c.close_fan_the_first_x_layers = n.round() as u32;
            }
        }
        floats!(nozzle_temperature_initial_layer);
        if let Some(x) = get("enable_pressure_advance") {
            c.enable_pressure_advance = flag(x).ok_or_else(|| bad("enable_pressure_advance"))?;
        }
        if let Some(Value::String(s)) = get("brim_type") {
            if s == "no_brim" {
                c.brim_width = 0.0;
            } else if let Some(width) = c.raw.get("brim_width").and_then(num) {
                // Over settings with no brim, the width they carry counts again.
                c.brim_width = width;
            }
        }
        if let Some(Value::String(s)) = get("sparse_infill_pattern") {
            match InfillPattern::from_key(s) {
                Some(p) => c.sparse_infill_pattern = p,
                None => c.sparse_infill_pattern_fallback = Some(s.clone()),
            }
        }
        if let Some(Value::String(v)) = get("wall_sequence") {
            c.wall_sequence = match v.as_str() {
                "inner wall/outer wall" => WallSequence::InnerOuter,
                "outer wall/inner wall" => WallSequence::OuterInner,
                "inner-outer-inner wall" => WallSequence::InnerOuterInner,
                _ => return Err(bad("wall_sequence")),
            };
        }
        if let Some(Value::String(v)) = get("seam_position") {
            c.seam_position = match v.as_str() {
                "back" | "rear" => SeamPosition::Back,
                "nearest" => SeamPosition::Nearest,
                "aligned" => SeamPosition::Aligned,
                "aligned_back" => SeamPosition::AlignedBack,
                "random" => SeamPosition::Random,
                _ => return Err(bad("seam_position")),
            };
        }
        if let Some(x) = get("gcode_flavor") {
            let s = x.as_str().ok_or_else(|| bad("gcode_flavor"))?;
            c.gcode_flavor = GcodeFlavor::parse(s).ok_or_else(|| bad("gcode_flavor"))?;
        }
        if let Some(x) = get("printable_area") {
            c.printable_area = points(x).ok_or_else(|| bad("printable_area"))?;
        }
        // Line width after the nozzle is known: 0 means automatic (1.05 times
        // the nozzle, as the settings schema resolves it) and "110%" is a
        // percentage of the nozzle diameter.
        if let Some(x) = get("line_width") {
            c.line_width = width(x, c.nozzle_diameter).ok_or_else(|| bad("line_width"))?;
        }
        for (key, slot) in [
            ("outer_wall_line_width", &mut c.feature_widths.outer_wall),
            ("inner_wall_line_width", &mut c.feature_widths.inner_wall),
            ("sparse_infill_line_width", &mut c.feature_widths.sparse_infill),
            (
                "internal_solid_infill_line_width",
                &mut c.feature_widths.internal_solid_infill,
            ),
            ("top_surface_line_width", &mut c.feature_widths.top_surface),
            ("support_line_width", &mut c.feature_widths.support),
            ("initial_layer_line_width", &mut c.feature_widths.initial_layer),
        ] {
            if let Some(x) = get(key) {
                // A first-layer or support width of 0 is not set: the first layer's features keep their own widths
                // (`for_first_layer`) and the supports print at `line_width`.
                if matches!(key, "initial_layer_line_width" | "support_line_width") && num(x) == Some(0.0) {
                    *slot = None;
                    continue;
                }
                // The top surface defaults to the nozzle's own width, the rest to 1.125 times it.
                let auto = if key == "top_surface_line_width" {
                    AUTO_NOZZLE_WIDTH_RATIO
                } else {
                    AUTO_WIDTH_RATIO
                };
                *slot = Some(width_auto(x, c.nozzle_diameter, auto).ok_or_else(|| bad(key))?);
            }
        }
        // First layer widths per feature: 0 is the feature's automatic width, as for its own width above.
        for (key, slot, auto) in [
            (
                "initial_layer_outer_wall_line_width",
                &mut c.first_layer_widths.outer_wall,
                AUTO_WIDTH_RATIO,
            ),
            (
                "initial_layer_inner_wall_line_width",
                &mut c.first_layer_widths.inner_wall,
                AUTO_WIDTH_RATIO,
            ),
            (
                "initial_layer_sparse_infill_line_width",
                &mut c.first_layer_widths.sparse_infill,
                AUTO_WIDTH_RATIO,
            ),
            (
                "initial_layer_internal_solid_infill_line_width",
                &mut c.first_layer_widths.internal_solid_infill,
                AUTO_WIDTH_RATIO,
            ),
            (
                "initial_layer_top_surface_line_width",
                &mut c.first_layer_widths.top_surface,
                AUTO_NOZZLE_WIDTH_RATIO,
            ),
            (
                "initial_layer_support_line_width",
                &mut c.first_layer_widths.support,
                AUTO_NOZZLE_WIDTH_RATIO,
            ),
        ] {
            if let Some(x) = get(key) {
                *slot = Some(width_auto(x, c.nozzle_diameter, auto).ok_or_else(|| bad(key))?);
            }
        }
        // Orca (`PrintConfigDef::normalize_fdm`): spiral vase mode is one wall, no top shell, no infill and
        // no retraction at the layer change.
        if crate::firmware::truthy(c, "spiral_mode") {
            c.wall_loops = 1;
            c.top_shell_layers = 0;
            c.top_shell_thickness = 0.0;
            c.sparse_infill_density = 0.0;
            c.raw
                .insert("retract_when_changing_layer".to_owned(), Value::Bool(false));
        }
        // a negative raft_first_layer_expansion means auto, which is a 2 mm first layer
        if c.raw_number("raft_first_layer_expansion", 2.0) < 0.0 {
            c.raw
                .insert("raft_first_layer_expansion".to_owned(), Value::from(2.0));
        }
        Ok(())
    }

    /// The two hard limits of a set layer height, refused with a layer height message: below 0.04 mm, the least any
    /// slicer offers, and taller than the nozzle, which cannot lay down a layer thicker than its own opening. The
    /// printer's `min_layer_height` and `max_layer_height` are not limits here: they bound generated variable layers.
    /// A file that sets either refuses the slice rather than slicing at the default height
    /// ([`Self::apply_value_lenient`]).
    pub fn check_layer_height(&self) -> Result<()> {
        let h = self.layer_height;
        let nozzle = self.nozzle_diameter;
        if h.is_finite() && h > 0.0 && h < 0.04 - 1e-9 {
            return Err(Error::Config {
                key: "layer_height",
                reason: format!("layer height {h} mm is below the 0.04 mm minimum"),
            });
        }
        if h.is_finite() && nozzle.is_finite() && nozzle > 0.0 && h > nozzle + 1e-9 {
            return Err(Error::Config {
                key: "layer_height",
                reason: format!("layer height {h} mm cannot exceed the {nozzle} mm nozzle diameter"),
            });
        }
        Ok(())
    }

    /// Orca's `validate_extrusion_width` (Print.cpp): a line width set by hand (not 0, which is automatic)
    /// must be wider than the layer it prints ("Too small line width"); a bridge line may not be wider
    /// than the nozzle, and is held to the layer too unless bridges and internal bridges are both thick.
    /// The layer is the one set, at most the nozzle ([`Self::check_layer_height`] refuses a taller one). The support
    /// width is held to it only when support lines print (support on, or a raft). A line far thinner than the layer
    /// sliced into an unbounded amount of infill (it froze a test machine).
    fn check_widths_against_layer(&self) -> Result<()> {
        let nozzle = self.nozzle_diameter;
        let layer = self.layer_height.min(nozzle);
        let set_by_hand = |key: &str| {
            let v = self.raw.get(key)?;
            (num(v)? != 0.0).then(|| width(v, nozzle)).flatten()
        };
        let too_small = |key: &'static str, w: f64| Error::Config {
            key,
            reason: format!("a {w:.3} mm line is not wider than the {layer} mm layer"),
        };
        // Support lines print only with support on or under a raft; with neither, their width is never used.
        let supports = self.enable_support || self.raw_number("raft_layers", 0.0) >= 1.0;
        for key in [
            "line_width",
            "outer_wall_line_width",
            "inner_wall_line_width",
            "sparse_infill_line_width",
            "internal_solid_infill_line_width",
            "top_surface_line_width",
            "support_line_width",
            "skin_infill_line_width",
            "skeleton_infill_line_width",
        ] {
            if key == "support_line_width" && !supports {
                continue;
            }
            if let Some(w) = set_by_hand(key) {
                if !(0.1..=2.0).contains(&w) {
                    return Err(Error::Config {
                        key,
                        reason: format!("{w} is outside 0.1 to 2"),
                    });
                }
                if w <= layer {
                    return Err(too_small(key, w));
                }
            }
        }
        if let Some(w) = set_by_hand("bridge_line_width") {
            if w > nozzle {
                return Err(Error::Config {
                    key: "bridge_line_width",
                    reason: format!("a {w:.3} mm bridge line is wider than the {nozzle} mm nozzle"),
                });
            }
            let thick = crate::firmware::truthy(self, "thick_bridges")
                && crate::firmware::truthy(self, "thick_internal_bridges");
            if !thick && w <= layer {
                return Err(too_small("bridge_line_width", w));
            }
        }
        Ok(())
    }

    /// Rejects values that would make slicing meaningless or unbounded.
    pub fn check(&self) -> Result<()> {
        let range = |key: &'static str, v: f64, lo: f64, hi: f64| {
            if v.is_finite() && (lo..=hi).contains(&v) {
                Ok(())
            } else {
                Err(Error::Config {
                    key,
                    reason: format!("{v} is outside {lo} to {hi}"),
                })
            }
        };
        self.check_layer_height()?;
        range("layer_height", self.layer_height, 0.04, 0.8)?;
        range(
            "initial_layer_print_height",
            self.initial_layer_print_height,
            0.04,
            0.8,
        )?;
        range("line_width", self.line_width, 0.1, 2.0)?;
        let w = &self.feature_widths;
        for (key, v) in [
            ("outer_wall_line_width", w.outer_wall),
            ("inner_wall_line_width", w.inner_wall),
            ("sparse_infill_line_width", w.sparse_infill),
            ("internal_solid_infill_line_width", w.internal_solid_infill),
            ("top_surface_line_width", w.top_surface),
            ("support_line_width", w.support),
            ("initial_layer_line_width", w.initial_layer),
        ] {
            if let Some(v) = v {
                range(key, v, 0.1, 2.0)?;
            }
        }
        let f = &self.first_layer_widths;
        for (key, v) in [
            ("initial_layer_outer_wall_line_width", f.outer_wall),
            ("initial_layer_inner_wall_line_width", f.inner_wall),
            ("initial_layer_sparse_infill_line_width", f.sparse_infill),
            (
                "initial_layer_internal_solid_infill_line_width",
                f.internal_solid_infill,
            ),
            ("initial_layer_top_surface_line_width", f.top_surface),
            ("initial_layer_support_line_width", f.support),
        ] {
            if let Some(v) = v {
                range(key, v, 0.1, 2.0)?;
            }
        }
        self.check_widths_against_layer()?;
        // Retraction lengths, every entry of the per-extruder and per-filament lists ("nil" is a filament that
        // keeps the printer's). Orca sets no limit; the settings offer at most 10 mm and profiles use up to
        // 6.5 mm (18 mm at a tool change), so these only turn away what no extruder can mean.
        for (key, hi) in [
            ("retraction_length", 50.0),
            ("filament_retraction_length", 50.0),
            ("retract_length_toolchange", 200.0),
        ] {
            let entries: Vec<&Value> = match self.raw.get(key) {
                Some(Value::Array(a)) => a.iter().collect(),
                Some(v) => vec![v],
                None => Vec::new(),
            };
            for v in entries {
                if v.as_str().is_some_and(|s| s.trim() == "nil") {
                    continue;
                }
                if let Some(n) = num(v) {
                    range(key, n, 0.0, hi)?;
                }
            }
        }
        // The fan lead time of each filament, in seconds: 0 to 5, as Bambu Studio takes it.
        let leads: Vec<&Value> = match self.raw.get("pre_start_fan_time") {
            Some(Value::Array(a)) => a.iter().collect(),
            Some(v) => vec![v],
            None => Vec::new(),
        };
        for v in leads {
            if v.as_str().is_some_and(|s| s.trim() == "nil") {
                continue;
            }
            if let Some(n) = num(v) {
                range("pre_start_fan_time", n, 0.0, crate::fanlead::MAX_LEAD_S)?;
            }
        }
        // Geometry tolerances and overlaps Orca bounds only from below (internal_bridge_flow 0 to 2 as Orca
        // has it): values far past anything the settings offer overflow the scaled outlines.
        for (key, default, lo, hi) in [
            ("internal_bridge_flow", 1.0, 0.0, 2.0),
            ("resolution", 0.01, 0.0, 10.0),
            ("slice_closing_radius", 0.049, 0.0, 10.0),
            ("min_feature_size", 25.0, 0.0, 500.0),
            ("top_bottom_infill_wall_overlap", 25.0, -100.0, 100.0),
            // -1 is Orca's automatic width; 100 mm is brim_width's ceiling.
            ("prime_tower_brim_width", 3.0, -1.0, 100.0),
            // Degrees; Orca sets no limit and angles past a turn wrap around.
            ("wipe_tower_rotation_angle", 0.0, -3600.0, 3600.0),
            // Speeds read raw, held like the others to 2000 mm/s; 0 is Orca's "use the usual speed".
            ("skirt_speed", 50.0, 0.0, 2000.0),
            ("travel_speed_z", 0.0, 0.0, 2000.0),
            // Orca's limits; a point distance of 0 divides each wall without end (Orca's own note).
            ("fuzzy_skin_point_distance", 0.3, 0.01, 5.0),
            ("fuzzy_skin_thickness", 0.2, 0.0, 2.0),
            // Orca bounds these only from below; 100 mm is brim_width's ceiling.
            ("raft_expansion", 1.5, 0.0, 100.0),
            ("raft_first_layer_expansion", 2.0, 0.0, 100.0),
        ] {
            // the raft keys only shape a raft or supports
            let unused =
                key.starts_with("raft_") && self.raw_number("raft_layers", 0.0) < 1.0 && !self.enable_support;
            if !unused {
                range(key, self.raw_number(key, default), lo, hi)?;
            }
        }
        // Orca sets no upper limit, but a compensation of meters overflows the scaled outlines; the settings
        // offer at most 1 mm, so 5 mm either way turns away only nonsense.
        for key in [
            "elefant_foot_compensation",
            "xy_hole_compensation",
            "xy_contour_compensation",
        ] {
            range(key, self.raw_number(key, 0.0), -5.0, 5.0)?;
        }
        // Densities that spread solid lines apart, in Orca's limits (PrintConfig.cpp). A top density of 0
        // leaves the top open; one just above 0 would space the lines meters apart, so it starts at 1.
        range(
            "bottom_surface_density",
            self.raw_number("bottom_surface_density", 100.0),
            10.0,
            100.0,
        )?;
        range(
            "elefant_foot_layers_density",
            self.raw_number("elefant_foot_layers_density", 100.0),
            50.0,
            100.0,
        )?;
        let top = self.raw_number("top_surface_density", 100.0);
        if top.abs() > 0.0 || !top.is_finite() {
            range("top_surface_density", top, 1.0, 100.0)?;
        }
        // Orca's limits (PrintConfig.cpp): the print flow ratio 0.01 to 2, the ratios by role 0 to 2.
        range(
            "print_flow_ratio",
            self.raw_number("print_flow_ratio", 1.0),
            0.01,
            2.0,
        )?;
        for key in [
            "top_solid_infill_flow_ratio",
            "bottom_solid_infill_flow_ratio",
            "brim_flow_ratio",
            "outer_wall_flow_ratio",
            "inner_wall_flow_ratio",
            "overhang_flow_ratio",
            "sparse_infill_flow_ratio",
            "internal_solid_infill_flow_ratio",
            "gap_fill_flow_ratio",
            "support_flow_ratio",
            "support_interface_flow_ratio",
            "first_layer_flow_ratio",
            "initial_layer_flow_ratio",
        ] {
            range(key, self.raw_number(key, 1.0), 0.0, 2.0)?;
        }
        range("sparse_infill_density", self.sparse_infill_density, 0.0, 100.0)?;
        range("infill_wall_overlap", self.infill_wall_overlap, 0.0, 100.0)?;
        range("brim_width", self.brim_width, 0.0, 100.0)?;
        range("filament_diameter", self.filament_diameter, 0.5, 5.0)?;
        range("printable_height", self.printable_height, 1.0, 5000.0)?;
        range("wall_loops", f64::from(self.wall_loops), 0.0, 50.0)?;
        range("top_shell_layers", f64::from(self.top_shell_layers), 0.0, 100.0)?;
        range(
            "bottom_shell_layers",
            f64::from(self.bottom_shell_layers),
            0.0,
            100.0,
        )?;
        for (key, v) in [
            ("outer_wall_speed", self.outer_wall_speed),
            ("inner_wall_speed", self.inner_wall_speed),
            ("sparse_infill_speed", self.sparse_infill_speed),
            ("internal_solid_infill_speed", self.internal_solid_infill_speed),
            ("top_surface_speed", self.top_surface_speed),
            ("bridge_speed", self.bridge_speed),
            ("gap_infill_speed", self.gap_infill_speed),
            ("internal_bridge_speed", self.internal_bridge_speed),
            ("support_speed", self.support.speed),
            ("support_interface_speed", self.support.interface_speed),
            ("initial_layer_speed", self.initial_layer_speed),
            ("initial_layer_infill_speed", self.initial_layer_infill_speed),
            ("travel_speed", self.travel_speed),
            ("retraction_speed", self.retraction_speed),
        ] {
            range(key, v, 1.0, 2000.0)?;
        }
        for (key, list, lo, hi) in [
            ("filament_flow_ratio", &self.filament_flow_ratio[..], 0.1, 3.0),
            ("pressure_advance", &self.pressure_advance[..], 0.0, 10.0),
            ("bridge_flow", &[self.bridge_flow][..], 0.1, 2.0),
        ] {
            for &v in list {
                range(key, v, lo, hi)?;
            }
        }
        range("support_threshold_angle", self.support.threshold_angle, 0.0, 89.0)?;
        let t = &self.support.tree_settings;
        for (key, v, lo, hi) in [
            ("tree_support_branch_angle", t.branch_angle, 0.0, 85.0),
            (
                "tree_support_branch_angle_organic",
                t.branch_angle_organic,
                0.0,
                85.0,
            ),
            ("tree_support_branch_diameter", t.branch_diameter, 1.0, 100.0),
            (
                "tree_support_branch_diameter_organic",
                t.branch_diameter_organic,
                1.0,
                100.0,
            ),
            (
                "tree_support_branch_diameter_angle",
                t.branch_diameter_angle,
                0.0,
                15.0,
            ),
            ("tree_support_branch_distance", t.branch_distance, 1.0, 100.0),
            (
                "tree_support_branch_distance_organic",
                t.branch_distance_organic,
                1.0,
                100.0,
            ),
            ("tree_support_tip_diameter", t.tip_diameter, 0.1, 100.0),
            ("tree_support_brim_width", t.brim_width, 0.0, 100.0),
            ("tree_support_angle_slow", t.angle_slow, 0.0, 90.0),
            ("tree_support_top_rate", t.top_rate, 0.0, 100.0),
            (
                "support_threshold_overlap",
                self.support.threshold_overlap,
                0.0,
                100.0,
            ),
            (
                "support_object_first_layer_gap",
                self.support.object_first_layer_gap,
                0.0,
                5.0,
            ),
            ("support_expansion", self.support.expansion, -10.0, 10.0),
        ] {
            range(key, v, lo, hi)?;
        }
        range("support_object_xy_distance", self.support.xy_distance, 0.0, 10.0)?;
        range("support_top_z_distance", self.support.top_z_distance, 0.0, 5.0)?;
        range(
            "support_bottom_z_distance",
            self.support.bottom_z_distance,
            0.0,
            5.0,
        )?;
        range(
            "support_base_pattern_spacing",
            self.support.base_spacing,
            0.1,
            50.0,
        )?;
        range(
            "support_interface_spacing",
            self.support.interface_spacing,
            0.0,
            20.0,
        )?;
        for (key, v, hi) in [
            ("skirt_distance", self.skirt_distance, 100.0),
            ("top_shell_thickness", self.top_shell_thickness, 50.0),
            ("bottom_shell_thickness", self.bottom_shell_thickness, 50.0),
            ("z_hop", self.z_hop, 50.0),
            ("wipe_distance", self.wipe_distance, 50.0),
            ("retract_restart_extra", self.retract_restart_extra, 10.0),
            ("fan_min_speed", self.fan_min_speed, 100.0),
            ("fan_max_speed", self.fan_max_speed, 100.0),
            ("overhang_fan_speed", self.overhang_fan_speed, 100.0),
            ("slow_down_layer_time", self.slow_down_layer_time, 600.0),
            ("fan_cooling_layer_time", self.fan_cooling_layer_time, 3600.0),
            ("slow_down_min_speed", self.slow_down_min_speed, 2000.0),
            ("deretraction_speed", self.deretraction_speed, 2000.0),
            (
                "hot_plate_temp_initial_layer",
                self.hot_plate_temp_initial_layer,
                200.0,
            ),
        ] {
            range(key, v, 0.0, hi)?;
        }
        for v in self.overhang_speed {
            if v != 0.0 {
                range("overhang_speed", v, 1.0, 2000.0)?;
            }
        }
        if self.printable_area.len() < 3 {
            return Err(Error::Config {
                key: "printable_area",
                reason: "needs at least 3 points".to_owned(),
            });
        }
        Ok(())
    }

    /// Line widths by feature, mm: the feature's own setting, else the general line width.
    pub fn outer_wall_width(&self) -> f64 {
        self.feature_widths.outer_wall.unwrap_or(self.line_width)
    }

    pub fn inner_wall_width(&self) -> f64 {
        self.feature_widths.inner_wall.unwrap_or(self.line_width)
    }

    /// The support settings with the wall facts the support planner reads.
    #[must_use]
    pub fn support_config(&self) -> SupportConfig {
        let mut s = self.support.clone();
        s.walls = (
            self.wall_loops,
            self.outer_wall_width(),
            self.inner_wall_width(),
            self.nozzle_diameter,
        );
        s
    }

    pub fn sparse_infill_width(&self) -> f64 {
        self.feature_widths.sparse_infill.unwrap_or(self.line_width)
    }

    pub fn solid_infill_width(&self) -> f64 {
        self.feature_widths
            .internal_solid_infill
            .unwrap_or(self.line_width)
    }

    pub fn top_surface_width(&self) -> f64 {
        self.feature_widths.top_surface.unwrap_or(self.line_width)
    }

    pub fn support_width(&self) -> f64 {
        self.feature_widths.support.unwrap_or(self.line_width)
    }

    /// True when some feature has a width of its own that differs from `line_width`.
    pub fn has_feature_widths(&self) -> bool {
        let w = &self.feature_widths;
        [
            w.outer_wall,
            w.inner_wall,
            w.sparse_infill,
            w.internal_solid_infill,
            w.top_surface,
            w.support,
        ]
        .into_iter()
        .flatten()
        .any(|v| (v - self.line_width).abs() > 1e-9)
    }

    /// The outer wall's line width as the profile sets it, mm, on the first layer too (where
    /// [`Self::for_first_layer`] puts the first layer's own width in the line width).
    pub(crate) fn profile_outer_wall_width(&self) -> f64 {
        self.raw
            .get("outer_wall_line_width")
            .or_else(|| self.raw.get("line_width"))
            .and_then(|v| width(v, self.nozzle_diameter))
            .unwrap_or_else(|| self.outer_wall_width())
    }

    /// The first layer's infill line width, mm: `initial_layer_infill_line_width` when it is above 0 (mm, or a
    /// percent of the nozzle diameter). The first layer's sparse and solid infill print at it, the rest of the first
    /// layer at its other widths; None (left out, or 0) leaves the infill at those widths too.
    pub fn initial_layer_infill_width(&self) -> Option<f64> {
        self.raw
            .get("initial_layer_infill_line_width")
            .and_then(|v| float_or_percent(v, self.nozzle_diameter))
            .filter(|w| w.is_finite() && *w > 0.0)
    }

    /// Whether `initial_layer_line_width` is 0, which leaves the first layer's width unset.
    fn initial_layer_width_unset(&self) -> bool {
        self.raw.get("initial_layer_line_width").and_then(num) == Some(0.0)
    }

    /// True when some feature has a first layer width of its own ([`PrintConfig::first_layer_widths`]).
    pub fn has_first_layer_widths(&self) -> bool {
        self.first_layer_widths != FeatureWidths::default()
    }

    /// The first layer's line width with first layer widths per feature, mm: `initial_layer_line_width` when it is
    /// set, else the first layer inner wall width, else `line_width`. The lines without a first layer width of their
    /// own print at it there (the skirt and the brim).
    fn first_layer_line_width(&self) -> f64 {
        self.feature_widths
            .initial_layer
            .or(self.first_layer_widths.inner_wall)
            .unwrap_or(self.line_width)
    }

    /// The support's line width on the first layer, mm: its first layer width when the features have their own,
    /// else `initial_layer_line_width` when it is set, `line_width` when it is 0, and the support's own width when
    /// the key is left out.
    pub fn first_layer_support_width(&self) -> f64 {
        if self.on_first_layer {
            return self.support_width();
        }
        if self.has_first_layer_widths() {
            return self
                .first_layer_widths
                .support
                .unwrap_or_else(|| self.first_layer_line_width());
        }
        match self.feature_widths.initial_layer {
            Some(w) => w,
            None if self.initial_layer_width_unset() => self.line_width,
            None => self.support_width(),
        }
    }

    /// The settings for the first layer. With first layer widths per feature each feature prints its own there (a
    /// feature without one, the first layer's line width), and the lines are laid out for the first layer's own height,
    /// so each prints as wide as set. Without them every width is `initial_layer_line_width` when it is set; at 0
    /// each feature keeps its own width, except the supports, which print at `line_width`. Either way the sparse and
    /// solid infill print at `initial_layer_infill_line_width` when it is set
    /// ([`PrintConfig::initial_layer_infill_width`]), unless a first layer infill width of their own says otherwise.
    #[must_use]
    pub fn for_first_layer(&self) -> Self {
        if self.on_first_layer {
            return self.clone();
        }
        let infill = self.initial_layer_infill_width();
        if self.has_first_layer_widths() {
            let f = self.first_layer_widths;
            let mut c = self.clone();
            c.line_width = self.first_layer_line_width();
            c.feature_widths = FeatureWidths {
                initial_layer: None,
                sparse_infill: f.sparse_infill.or(infill),
                internal_solid_infill: f.internal_solid_infill.or(infill),
                ..f
            };
            c.layer_height = self.initial_layer_print_height;
            c.on_first_layer = true;
            c.first_layer = true;
            return c;
        }
        let Some(w) = self.feature_widths.initial_layer else {
            let mut c = self.clone();
            if self.initial_layer_width_unset() {
                c.feature_widths.support = None;
            }
            if infill.is_some() {
                c.feature_widths.sparse_infill = infill;
                c.feature_widths.internal_solid_infill = infill;
            }
            c.first_layer = true;
            return c;
        };
        let mut c = self.clone();
        c.line_width = w;
        c.feature_widths = FeatureWidths {
            initial_layer: Some(w),
            sparse_infill: infill,
            internal_solid_infill: infill,
            ..FeatureWidths::default()
        };
        c.first_layer_line = true;
        c.first_layer = true;
        c
    }

    /// Distance between neighboring beads, mm: the line width less the
    /// rounded edges that overlap, `w - h * (1 - pi / 4)` (the layer height `h`).
    pub fn flow_spacing(&self) -> f64 {
        self.spacing_for(self.line_width)
    }

    /// [`PrintConfig::flow_spacing`] for a line of another width.
    /// Orca's `infill_anchor_max` (older profiles: `sparse_infill_anchor_max`) in mm: a plain number, or a
    /// percent of the sparse infill line spacing (`Fill.cpp`, `params.anchor_length_max`). Default 20 mm.
    pub fn anchor_max_mm(&self) -> f64 {
        let spacing = self.spacing_for(self.sparse_infill_width());
        for key in ["infill_anchor_max", "sparse_infill_anchor_max"] {
            if let Some(v) = self.raw.get(key)
                && let Some(mm) = float_or_percent(v, spacing)
            {
                return mm;
            }
        }
        self.sparse_infill_anchor_max
    }

    pub fn spacing_for(&self, width: f64) -> f64 {
        self.spacing_at(width, self.layer_height)
    }

    /// [`PrintConfig::spacing_for`] on a layer `layer_height` mm thick, which variable layer heights (`smart_layer`,
    /// a project's layer height ranges) can make thinner or thicker than the configured `layer_height`. A bead's
    /// width is its spacing plus the rounded edges of the layer it prints on, so a bead laid out at the spacing of
    /// another height prints wider or narrower than the width it was placed for.
    pub fn spacing_at(&self, width: f64, layer_height: f64) -> f64 {
        (width - layer_height * (1.0 - std::f64::consts::FRAC_PI_4)).max(width * 0.5)
    }

    /// What the infill area's overlap with the walls (`infill_wall_overlap`, and the first and the last layer's
    /// overlap) is a share of, mm, on a layer of `wall_loops` walls: the inner wall's spacing under two aegis walls or
    /// more, the line width under one aegis wall and under the other generators. On the stock P1S settings at 0.20 mm
    /// and 30% that keeps the internal solid infill 0.662 mm from the outer wall's centerline on 2 aegis walls, not
    /// 0.658.
    pub fn overlap_width_on(&self, wall_loops: u32) -> f64 {
        if self.aegis_walls() && wall_loops >= 2 {
            self.spacing_for(self.inner_wall_width())
        } else {
            self.line_width
        }
    }

    /// [`PrintConfig::overlap_width_on`] the settings' own wall count.
    pub fn overlap_width(&self) -> f64 {
        self.overlap_width_on(self.wall_loops)
    }

    /// `percent` of [`PrintConfig::overlap_width`] in internal units, `w` being the line width in internal units.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "overlap is a fraction of a line width"
    )]
    pub(crate) fn overlap_units(&self, w: i32, percent: f64) -> i32 {
        if self.aegis_walls() && self.wall_loops >= 2 {
            crate::geom::mm(self.overlap_width() * percent / 100.0)
        } else {
            (f64::from(w) * percent / 100.0).round() as i32
        }
    }

    /// Top and bottom shell layers on a layer `height` mm thick: the layer
    /// counts, or as many layers as the minimum shell thickness needs. A count
    /// of 0 stays 0: no shell, whatever the thickness.
    pub fn shell_layers(&self, height: f64) -> (u32, u32) {
        let need = |mm: f64, layers: u32| {
            let n = if height > 0.0 {
                (mm / height - 1e-6).ceil().max(0.0)
            } else {
                0.0
            };
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a few layers"
            )]
            if layers == 0 {
                0
            } else {
                layers.max(n.min(100.0) as u32)
            }
        };
        (
            need(self.top_shell_thickness, self.top_shell_layers),
            need(self.bottom_shell_thickness, self.bottom_shell_layers),
        )
    }

    /// Filament `slot`'s own value of a printer retraction key (`filament_<key>`), when it sets one: an
    /// entry that is not empty, null or `nil`. The cut retraction keys count only with
    /// `enable_long_retraction_when_cut` at 2, as in Orca's `compute_filament_override_value`.
    pub fn filament_override(&self, key: &str, slot: u8) -> Option<&Value> {
        if key.ends_with("_when_cut")
            && (self.raw_number("enable_long_retraction_when_cut", 0.0) - 2.0).abs() > 0.5
        {
            return None;
        }
        let v = match self.raw.get(&format!("filament_{key}"))? {
            Value::Array(a) => a.get(usize::from(slot.max(1) - 1)).or_else(|| a.last())?,
            v => v,
        };
        let unset = match v {
            Value::Null => true,
            Value::String(t) => t.trim().is_empty() || t == "nil",
            Value::Array(a) => a.is_empty(),
            _ => false,
        };
        (!unset).then_some(v)
    }

    /// The retraction length filament `slot` prints with: `for_filament(slot).retraction_length` without
    /// the copy of the config.
    pub fn filament_retraction_length(&self, slot: u8) -> f64 {
        self.filament_override("retraction_length", slot)
            .and_then(|v| {
                v.as_f64()
                    .or_else(|| v.as_str().and_then(|t| t.trim().parse().ok()))
            })
            .unwrap_or(self.retraction_length)
    }

    /// This config as extruder `e` (0-based) prints with it: each process setting the printer's extruder variants
    /// give one value per extruder (`print_extruder_variant`, such as the speeds and accelerations of a Bowden
    /// extruder or a high flow nozzle) takes extruder `e`'s value. Borrowed for the first extruder, and when no such
    /// value differs from the first extruder's.
    pub fn for_extruder(&self, e: usize) -> std::borrow::Cow<'_, PrintConfig> {
        let n = crate::nozzles::extruders(self);
        if e == 0 || e >= n {
            return std::borrow::Cow::Borrowed(self);
        }
        let own: serde_json::Map<String, Value> = crate::variants::process_keys()
            .iter()
            .filter_map(|&k| {
                let list = self.raw.get(k)?.as_array().filter(|a| a.len() == n)?;
                if list.first()? == list.get(e)? {
                    return None;
                }
                // Extruder `e`'s value first, where every reader takes it.
                let mut mine = list.clone();
                mine.swap(0, e);
                Some((k.to_owned(), Value::Array(mine)))
            })
            .collect();
        if own.is_empty() {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut c = self.clone();
        if c.apply_flat_value(&Value::Object(own)).is_err() {
            return std::borrow::Cow::Borrowed(self);
        }
        let limits = c.limits;
        let _ = crate::preflight::clamp_config(&mut c, &limits);
        std::borrow::Cow::Owned(c)
    }

    /// [`Self::for_extruder`] of the extruder that prints filament `slot` (1-based), by `filament_map`.
    pub fn for_slot(&self, slot: u8) -> std::borrow::Cow<'_, PrintConfig> {
        self.for_extruder(crate::nozzles::extruder_of_slot(self, slot))
    }

    /// This config for an object printed with extruder `e`'s nozzle on a printer whose nozzles differ in size
    /// ([`crate::nozzles::nozzle_of_object`]): the nozzle size is `e`'s, and the line widths and the layer height take
    /// `e`'s entry where the settings give one per extruder, so automatic and percent widths follow its nozzle. The
    /// layer height limits (`min_layer_height`, `max_layer_height`) are `e`'s too. A width or layer height given as one
    /// number applies to every nozzle as given. The printer's per-extruder lists (sizes, speeds, retraction) stay
    /// whole: the paths still read their filament's extruder from them.
    pub fn for_nozzle(&self, e: usize) -> Result<Self> {
        if crate::nozzles::hotend_tools(self) {
            return self.for_hotend(e);
        }
        let n = crate::nozzles::extruders(self);
        let mut c = self.clone();
        c.nozzle_diameter = crate::nozzles::size_of(self, e);
        let pick = |v: &Value| match v {
            Value::Array(a) if a.len() == n => a.get(e).cloned().unwrap_or(Value::Null),
            other => other.clone(),
        };
        let own: serde_json::Map<String, Value> = NOZZLE_KEYS
            .iter()
            .filter_map(|&k| Some((k.to_owned(), pick(self.raw.get(k)?))))
            .collect();
        c.apply_flat_value(&Value::Object(own))?;
        c.check_layer_height()?;
        Ok(c)
    }

    /// This config for an object printed with hotend `h` (0-based) on a printer whose hotends are its tools
    /// ([`crate::nozzles::hotend_tools`]): the hotend's volume type stands for the extruder's (`nozzle_volume_type`), so
    /// each process setting the extruder variants list takes that variant's value (the TPU285 hotend's speeds), now
    /// and wherever the object's own settings select them again.
    fn for_hotend(&self, h: usize) -> Result<Self> {
        let types = crate::nozzles::hotend_types(self);
        let mut c = self.clone();
        let Some(kind) = types.get(h) else {
            return Ok(c);
        };
        c.raw.insert(
            "nozzle_volume_type".into(),
            Value::Array(vec![Value::String(kind.clone())]),
        );
        c.refresh_variants()?;
        Ok(c)
    }

    /// The line widths, by key, that [`Self::for_nozzle`]'s object prints with and that were set as a length (not
    /// automatic or a percent of the nozzle) far from its nozzle: under 0.6 or over 2 times its size.
    pub(crate) fn widths_far_from_nozzle(&self) -> Vec<(&'static str, f64)> {
        let d = self.nozzle_diameter;
        NOZZLE_KEYS
            .iter()
            .filter(|k| k.ends_with("line_width"))
            .filter_map(|&k| {
                let v = self.raw.get(k)?;
                let set = num(v).filter(|w| *w > 0.0)?;
                if first_text(v).is_some_and(|t| t.trim().ends_with('%')) {
                    return None;
                }
                (set < 0.6 * d - 1e-9 || set > 2.0 * d + 1e-9).then_some((k, set))
            })
            .collect()
    }

    /// This config as filament `slot` prints it: each retraction setting the filament overrides
    /// ([`FILAMENT_OVERRIDES`]) replaces the printer's value. Borrowed when the filament overrides nothing.
    pub fn for_filament(&self, slot: u8) -> std::borrow::Cow<'_, PrintConfig> {
        let own: Vec<(&str, &Value)> = FILAMENT_OVERRIDES
            .iter()
            .filter_map(|k| self.filament_override(k, slot).map(|v| (*k, v)))
            .collect();
        if own.is_empty() {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut c = self.clone();
        let num = |v: &Value| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|t| t.trim().parse().ok()))
        };
        for (key, v) in own {
            let field = match key {
                "retraction_length" => Some(&mut c.retraction_length),
                "retraction_speed" => Some(&mut c.retraction_speed),
                "retraction_minimum_travel" => Some(&mut c.retraction_minimum_travel),
                "z_hop" => Some(&mut c.z_hop),
                "retract_lift_above" => Some(&mut c.retract_lift_above),
                "retract_lift_below" => Some(&mut c.retract_lift_below),
                "deretraction_speed" => Some(&mut c.deretraction_speed),
                "retract_restart_extra" => Some(&mut c.retract_restart_extra),
                "wipe_distance" => Some(&mut c.wipe_distance),
                _ => None,
            };
            match (field, num(v)) {
                (Some(f), Some(x)) => *f = x,
                (Some(_), None) => continue,
                (None, _) => {}
            }
            if key == "wipe" {
                c.wipe = v.as_bool().unwrap_or_else(|| num(v).is_some_and(|x| x != 0.0));
            }
            c.raw.insert(key.to_owned(), Value::Array(vec![v.clone()]));
        }
        std::borrow::Cow::Owned(c)
    }

    /// Value for a 1-based filament slot from a per-slot list.
    pub fn per_slot(list: &[f64], slot: u8, fallback: f64) -> f64 {
        let i = usize::from(slot.max(1) - 1);
        list.get(i).or_else(|| list.last()).copied().unwrap_or(fallback)
    }

    /// Filament density for a slot, g/cm3. Unset or 0 (the settings default
    /// before a filament profile is chosen) falls back to PLA's 1.24.
    pub fn density(&self, slot: u8) -> f64 {
        let d = Self::per_slot(&self.filament_density, slot, DEFAULT_DENSITY);
        if d.is_finite() && d > 0.0 {
            d
        } else {
            DEFAULT_DENSITY
        }
    }

    /// Filament diameter for a slot, mm: the slot's own entry of the `filament_diameter` list (the last
    /// entry for slots past its end), or the first filament's when that entry is missing or outside the
    /// accepted 0.5 to 5 mm.
    pub fn filament_diameter_for(&self, slot: u8) -> f64 {
        let num = |v: &Value| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|t| t.trim().parse().ok()))
        };
        let own = match self.raw.get("filament_diameter") {
            Some(Value::Array(a)) => a
                .get(usize::from(slot.max(1) - 1))
                .or_else(|| a.last())
                .and_then(num),
            _ => None,
        };
        own.filter(|d| (0.5..=5.0).contains(d))
            .unwrap_or(self.filament_diameter)
    }

    /// Cross-section of a slot's filament, mm2 ([`Self::filament_diameter_for`]).
    pub fn filament_area(&self, slot: u8) -> f64 {
        use crate::fm::Fm as _;
        std::f64::consts::PI * (self.filament_diameter_for(slot) / 2.0).m_powi(2)
    }

    /// Filament price for a slot, money per kg; 0 when unset.
    pub fn cost_per_kg(&self, slot: u8) -> f64 {
        let c = Self::per_slot(&self.filament_cost, slot, 0.0);
        if c.is_finite() && c > 0.0 { c } else { 0.0 }
    }

    /// Extrusion multiplier for a slot; 1 when unset.
    pub fn flow_ratio(&self, slot: u8) -> f64 {
        Self::per_slot(&self.filament_flow_ratio, slot, 1.0)
    }

    /// The extrusion multiplier Orca applies by role (`GCode::_extrude`): the print flow ratio, the top and
    /// bottom solid and brim ratios, and with `set_other_flow_ratios` the ratios of the other roles and of the
    /// first layer. On a Bambu Lab printer the first layer takes `initial_layer_flow_ratio` instead of
    /// `first_layer_flow_ratio` ([`Self::initial_layer_flow`]). On other printers `initial_layer_flow_ratio`, when set,
    /// is the bottom surface's ratio on every layer, in place of `bottom_solid_infill_flow_ratio`.
    pub fn role_flow_ratio(&self, feature: crate::output::Feature, first_layer: bool) -> f64 {
        use crate::output::Feature as F;
        let r = |k: &str| self.raw_number(k, 1.0);
        let bambu = crate::firmware::bambu_printer(self, self.gcode_flavor);
        let mut v = r("print_flow_ratio");
        v *= match feature {
            F::TopSurface => r("top_solid_infill_flow_ratio"),
            F::BottomSurface
                if !bambu && self.raw_number("initial_layer_flow_ratio", f64::NAN).is_finite() =>
            {
                r("initial_layer_flow_ratio")
            }
            F::BottomSurface => r("bottom_solid_infill_flow_ratio"),
            F::Brim => r("brim_flow_ratio"),
            _ => 1.0,
        };
        if crate::tower::flag(self, "set_other_flow_ratios") {
            v *= match feature {
                F::OuterWall => r("outer_wall_flow_ratio"),
                F::InnerWall => r("inner_wall_flow_ratio"),
                F::OverhangWall => r("overhang_flow_ratio"),
                F::SparseInfill => r("sparse_infill_flow_ratio"),
                F::InternalSolid | F::FloatingShell => r("internal_solid_infill_flow_ratio"),
                F::GapFill => r("gap_fill_flow_ratio"),
                F::Support => r("support_flow_ratio"),
                F::SupportInterface => r("support_interface_flow_ratio"),
                _ => 1.0,
            };
            if first_layer && !bambu && !matches!(feature, F::Brim | F::Skirt) {
                v *= r("first_layer_flow_ratio");
            }
        }
        if bambu {
            v *= self.initial_layer_flow(feature, first_layer);
        }
        v
    }

    /// The first layer's own flow multiplier on a Bambu Lab printer, `initial_layer_flow_ratio`, for `feature`: every
    /// extrusion of the first layer (a raft's first layer when there is a raft) takes it, brim and skirt included,
    /// except the top surface, which keeps its own ratio alone. The prime tower takes it only on the part a later
    /// filament prints after its tool change ([`Self::initial_layer_flow_ratio`]). 1 above the first layer, on other
    /// printers, and when the setting is unset.
    pub fn initial_layer_flow(&self, feature: crate::output::Feature, first_layer: bool) -> f64 {
        use crate::output::Feature as F;
        if !first_layer || matches!(feature, F::TopSurface | F::PrimeTower) {
            return 1.0;
        }
        self.initial_layer_flow_ratio()
    }

    /// `initial_layer_flow_ratio` on a Bambu Lab printer, 1 on other printers or when unset. Besides the first
    /// layer's objects ([`Self::initial_layer_flow`]), it scales the first layer's prime tower part that a filament
    /// prints after a tool change, its E and its stated width alike.
    pub fn initial_layer_flow_ratio(&self) -> f64 {
        if !crate::firmware::bambu_printer(self, self.gcode_flavor) {
            return 1.0;
        }
        let v = self.raw_number("initial_layer_flow_ratio", 1.0);
        if v.is_finite() && v >= 0.0 { v } else { 1.0 }
    }

    /// The flow multipliers a path's volumetric speed limit divides by on top of its bead area and its own flow,
    /// for one layer ([`CapFlow`]).
    pub fn cap_flow(&self, first_layer: bool) -> CapFlow<'_> {
        use crate::output::Feature as F;
        let bambu = crate::firmware::bambu_printer(self, self.gcode_flavor);
        let print = self.raw_number("print_flow_ratio", 1.0);
        // Paths are planned per object, where an object's own first layer counts as the first even when it sits on a
        // raft; the raft's first layer is the one whose E takes `initial_layer_flow_ratio`, so the object's keeps the
        // plain limit.
        let initial = first_layer && self.raw_number("raft_layers", 0.0) < 1.0;
        CapFlow {
            cfg: self,
            bambu,
            role: F::ALL.map(|f| match f {
                F::PrimeTower => 1.0,
                _ if bambu => print * self.initial_layer_flow(f, initial),
                _ => self.role_flow_ratio(f, first_layer),
            }),
        }
    }

    /// Pressure advance for a slot when enabled, else 0.
    pub fn pressure_advance_for(&self, slot: u8) -> f64 {
        if self.enable_pressure_advance {
            Self::per_slot(&self.pressure_advance, slot, 0.0)
        } else {
            0.0
        }
    }

    /// `ensure_vertical_shell_thickness` is `ensure_all` (Orca's default and what its profiles use).
    pub fn ensure_all_shells(&self) -> bool {
        matches!(self.raw.get("ensure_vertical_shell_thickness"), Some(Value::String(s)) if s == "ensure_all")
    }

    /// `wall_generator` is `arachne`: variable-width walls. Fixed-width walls stay the default when the
    /// setting is absent.
    pub fn arachne_walls(&self) -> bool {
        ["perimeter_generator", "wall_generator"]
            .iter()
            .any(|k| matches!(self.raw.get(*k), Some(Value::String(s)) if s == "arachne" || is_aegis(s)))
    }

    /// Variable-width walls from arachne itself, not aegis (which also prints variable-width walls; read as
    /// [`athena_spacing`] reads it).
    pub fn arachne_generator(&self) -> bool {
        let generator =
            ["perimeter_generator", "wall_generator"]
                .iter()
                .find_map(|k| match self.raw.get(*k) {
                    Some(Value::String(s)) => Some(s.as_str()),
                    _ => None,
                });
        self.arachne_walls() && !generator.is_some_and(is_aegis)
    }

    /// Variable-width walls from aegis (`wall_generator` or `perimeter_generator` = `aegis`, or `athena`).
    pub fn aegis_walls(&self) -> bool {
        self.arachne_walls() && !self.arachne_generator()
    }

    /// True when `print_sequence` is `by object`: each object prints completely before the next.
    pub fn print_by_object(&self) -> bool {
        matches!(self.raw.get("print_sequence"), Some(Value::String(s)) if s == "by object")
    }

    /// Support on layers of its own height (`independent_support_layer_height`); on unless the
    /// settings turn it off, as in Orca.
    pub fn independent_support_layer_height(&self) -> bool {
        !self.raw.contains_key("independent_support_layer_height")
            || crate::firmware::truthy(self, "independent_support_layer_height")
    }

    /// A numeric setting from the raw map (a number or a numeric string, or the first entry of a list).
    pub fn raw_number(&self, key: &str, default: f64) -> f64 {
        // A percent ("80%") reads as its number; a per-extruder value as its first slot (`nil` there is unset).
        self.raw.get(key).and_then(num).unwrap_or(default)
    }

    /// Axis-aligned bed rectangle `(min_x, min_y, max_x, max_y)` in mm.
    pub fn bed_rect(&self) -> [f64; 4] {
        let mut r = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for p in &self.printable_area {
            r[0] = r[0].min(p[0]);
            r[1] = r[1].min(p[1]);
            r[2] = r[2].max(p[0]);
            r[3] = r[3].max(p[1]);
        }
        r
    }
}

/// The flow multipliers a path's volumetric speed limit divides by on top of its bead area and its own flow, so
/// the limit holds the mm3/s the path really extrudes: on a printer other than Bambu Lab, the filament's flow ratio
/// times the role's ([`PrintConfig::role_flow_ratio`]), as its E carries them; on a Bambu Lab printer, the print
/// flow ratio alone, times `initial_layer_flow_ratio` on the first layer ([`PrintConfig::initial_layer_flow`]). The
/// prime tower keeps its bead area and flow alone. One layer's, from
/// [`PrintConfig::cap_flow`].
#[derive(Debug, Clone)]
pub struct CapFlow<'a> {
    cfg: &'a PrintConfig,
    bambu: bool,
    /// By feature, in [`crate::output::Feature::ALL`] order.
    role: [f64; crate::output::Feature::ALL.len()],
}

impl CapFlow<'_> {
    /// The multiplier for filament `slot` printing `feature`; 1 when the settings give none above 0.
    pub fn ratio(&self, slot: u8, feature: crate::output::Feature) -> f64 {
        let role = self.role.get(feature as usize).copied().unwrap_or(1.0);
        let v = if self.bambu || feature == crate::output::Feature::PrimeTower {
            role
        } else {
            self.cfg.flow_ratio(slot) * role
        };
        if v.is_finite() && v > 0.0 { v } else { 1.0 }
    }
}

/// A boolean as `true`, `"1"`, `1`, or Orca's one-element list of those.
fn flag(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::String(s) => Some(s == "1" || s == "true"),
        Value::Number(n) => n.as_f64().map(|n| n != 0.0),
        Value::Array(a) => a.first().and_then(flag),
        _ => None,
    }
}

/// A config value the engine could not use: its key, the value and why. The setting kept what it had.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ConfigIssue {
    pub key: String,
    pub value: Value,
    pub reason: String,
    /// The object whose own settings carry the value, on a plate whose objects have settings of their own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<String>,
}

/// Keys that describe a preset or project rather than set how it prints: names, ids, versions, the links between
/// presets and what only a slicer's own window shows. They are never reported as unused.
pub const META_KEYS: &[&str] = &[
    "base_id",
    "bed_custom_model",
    "bed_custom_texture",
    "bed_model",
    "bed_texture",
    "best_object_pos",
    "compatible_printers",
    "compatible_printers_condition",
    "compatible_prints",
    "compatible_prints_condition",
    "curr_bed_type",
    "default_filament_colour",
    "default_filament_profile",
    "default_materials",
    "default_print_profile",
    "description",
    "different_settings_to_system",
    "family",
    "filament_id",
    "filament_ids",
    "filament_notes",
    "filament_settings_id",
    "filament_vendor",
    "from",
    "hotend_model",
    "include",
    "inherits",
    "inherits_group",
    "instantiation",
    "is_custom_defined",
    "machine_tech",
    "model_id",
    "name",
    "nozzle_diameter_list",
    "print_compatible_printers",
    "print_settings_id",
    "printer_model",
    "printer_notes",
    "printer_settings_id",
    "printer_technology",
    "printer_variant",
    "process_notes",
    "renamed_from",
    "setting_id",
    "sub_path",
    "type",
    "updated_time",
    "upward_compatible_machine",
    "user_id",
    "version",
];

/// Every key the engine's code names (see `build.rs`): a key outside these, [`READ_KEYS`] and [`FUZZY_KEYS`] is never
/// read, whatever its value.
#[cfg(not(target_arch = "wasm32"))]
fn engine_keys() -> &'static std::collections::HashSet<&'static str> {
    static KEYS: std::sync::OnceLock<std::collections::HashSet<&'static str>> = std::sync::OnceLock::new();
    KEYS.once(|| {
        include_str!(concat!(env!("OUT_DIR"), "/engine_keys.txt"))
            .lines()
            .collect()
    })
}

/// True when the engine reads `key` in some way (or the key only describes the preset). False means a config that
/// sets it prints exactly as without it.
///
/// The browser build always says yes: it never lists unused keys (its host sends a whole profile and leaves
/// `options.configReport` off), so the key lists stay out of it.
#[cfg(target_arch = "wasm32")]
pub fn is_used_key(_key: &str) -> bool {
    true
}

/// True when the engine reads `key` in some way (or the key only describes the preset). False means a config that
/// sets it prints exactly as without it.
#[cfg(not(target_arch = "wasm32"))]
pub fn is_used_key(key: &str) -> bool {
    let named = |k: &str| READ_KEYS.contains(&k) || FUZZY_KEYS.contains(&k) || engine_keys().contains(k);
    // An older name of a filament key is read as ours.
    let renamed = || crate::legacy::targets(key).iter().any(|t| named(t));
    META_KEYS.contains(&key) || named(key) || built_key(key, &named) || renamed()
}

/// True when an object's or a part's own setting `key` (from a project or a request) changes how it prints: a key the
/// engine reads ([`READ_KEYS`], [`FUZZY_KEYS`]), a per-feature filament, or an older name the engine reads as those
/// (`crate::legacy`). False keys are named in a note.
pub(crate) fn is_object_key(key: &str) -> bool {
    let read =
        |k: &str| READ_KEYS.contains(&k) || FUZZY_KEYS.contains(&k) || crate::legacy::is_filament_key(k);
    let targets = crate::legacy::targets(key);
    read(key) || (!targets.is_empty() && targets.iter().all(|t| read(t)))
}

/// A key the code builds from a template (see `build.rs`): `filament_retraction_speed` from `filament_{key}` with
/// a key it names, `cool_plate_temp_initial_layer` from `{key}_initial_layer`, `machine_max_speed_x` from
/// `machine_max_speed_{axis}` with a short part.
#[cfg(not(target_arch = "wasm32"))]
fn built_key(key: &str, named: &dyn Fn(&str) -> bool) -> bool {
    static TEMPLATES: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    let templates = TEMPLATES.once(|| {
        include_str!(concat!(env!("OUT_DIR"), "/engine_key_templates.txt"))
            .lines()
            .filter(|l| !l.is_empty())
            .collect()
    });
    // The part a placeholder fills: another key the code names, or an index or axis of a few characters.
    let fits = |part: &str| !part.is_empty() && (part.len() <= 2 || named(part));
    templates.iter().any(|t| {
        if let Some(tail) = t.strip_prefix('*') {
            key.strip_suffix(tail).is_some_and(fits)
        } else if let Some(lead) = t.strip_suffix('*') {
            key.strip_prefix(lead).is_some_and(fits)
        } else {
            false
        }
    })
}

/// The keys custom G-code in `config` names as placeholders (`[key]`, `{key}`, `{key[0]}`): those values print even
/// when nothing else reads them.
pub fn placeholder_keys(config: &serde_json::Map<String, Value>) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    for (k, v) in config {
        if !k.contains("gcode") {
            continue;
        }
        let texts: Vec<&str> = match v {
            Value::String(t) => vec![t.as_str()],
            Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        for t in texts {
            for (i, _) in t.match_indices(['[', '{']) {
                let name: String = t[i + 1..]
                    .trim_start()
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() {
                    out.insert(name);
                }
            }
        }
    }
    out
}

/// Keys the engine reads. Others in an override are reported as unsupported.
pub const READ_KEYS: &[&str] = &[
    "raft_layers",
    "raft_contact_distance",
    "raft_expansion",
    "raft_first_layer_density",
    "raft_first_layer_expansion",
    "ensure_vertical_shell_thickness",
    "print_sequence",
    "extruder_clearance_radius",
    "extruder_clearance_height_to_rod",
    "extruder_clearance_height_to_lid",
    "layer_height",
    "initial_layer_print_height",
    "wall_loops",
    "wall_sequence",
    "only_one_wall_first_layer",
    "top_shell_thickness",
    "bottom_shell_thickness",
    "top_shell_layers",
    "bottom_shell_layers",
    "sparse_infill_density",
    "sparse_infill_pattern",
    "line_width",
    "infill_wall_overlap",
    "top_bottom_infill_wall_overlap",
    "top_surface_density",
    "bottom_surface_density",
    "extra_solid_infills",
    "small_area_infill_flow_compensation",
    "small_area_infill_flow_compensation_model",
    "mmu_segmented_region_max_width",
    "mmu_segmented_region_interlocking_depth",
    "interface_shells",
    "sparse_infill_rotate_template",
    "solid_infill_rotate_template",
    "gcode_add_line_number",
    "notes",
    "change_extrusion_role_gcode",
    "filament_change_extrusion_role_gcode",
    "process_change_extrusion_role_gcode",
    "brim_width",
    "brim_type",
    "brim_loop_rounding",
    "object_order_rule",
    "sparse_infill_anchor_max",
    "infill_anchor",
    "infill_anchor_max",
    "sparse_infill_anchor",
    "skirt_loops",
    "skirt_distance",
    "skirt_height",
    "skirt_brim_edge",
    "seam_position",
    "enable_support",
    "support_type",
    "support_threshold_angle",
    "support_on_build_plate_only",
    "support_object_xy_distance",
    "support_top_z_distance",
    "support_bottom_z_distance",
    "support_interface_top_layers",
    "support_interface_bottom_layers",
    "support_base_pattern",
    "support_base_pattern_spacing",
    "support_interface_pattern",
    "support_base_edge_inset",
    "support_interface_spacing",
    "support_speed",
    "support_interface_speed",
    "support_style",
    "support_threshold_overlap",
    "support_remove_small_overhang",
    "support_object_first_layer_gap",
    "support_expansion",
    "support_critical_regions_only",
    "support_interface_not_for_body",
    "support_bottom_interface_spacing",
    "support_angle",
    "support_interface_loop_pattern",
    "support_ironing",
    "support_ironing_flow",
    "support_ironing_spacing",
    "support_ironing_pattern",
    "enforce_support_layers",
    "bridge_no_support",
    "small_support_perimeter_speed",
    "small_support_perimeter_threshold",
    "support_flow_ratio",
    "support_interface_flow_ratio",
    "support_line_width",
    "tree_support_angle_slow",
    "tree_support_auto_brim",
    "tree_support_branch_angle",
    "tree_support_branch_angle_organic",
    "tree_support_branch_diameter",
    "tree_support_branch_diameter_angle",
    "tree_support_branch_diameter_organic",
    "tree_support_branch_distance",
    "tree_support_branch_distance_organic",
    "tree_support_brim_width",
    "tree_support_tip_diameter",
    "tree_support_top_rate",
    "tree_support_wall_count",
    "nozzle_diameter",
    "nozzle_temperature",
    "hot_plate_temp",
    "filament_diameter",
    "filament_density",
    "filament_cost",
    "printable_area",
    "printable_height",
    "gcode_flavor",
    "outer_wall_speed",
    "inner_wall_speed",
    "sparse_infill_speed",
    "internal_solid_infill_speed",
    "top_surface_speed",
    "initial_layer_speed",
    "initial_layer_infill_speed",
    "travel_speed",
    "bridge_speed",
    "gap_infill_speed",
    "internal_bridge_speed",
    "bridge_flow",
    "thick_bridges",
    "overhang_1_4_speed",
    "overhang_2_4_speed",
    "overhang_3_4_speed",
    "overhang_4_4_speed",
    "enable_overhang_speed",
    "retraction_length",
    "retraction_speed",
    "retraction_minimum_travel",
    "z_hop",
    "retract_lift_above",
    "retract_lift_below",
    "deretraction_speed",
    "retract_restart_extra",
    "wipe",
    "wipe_distance",
    "fan_min_speed",
    "fan_max_speed",
    "fan_cooling_layer_time",
    "close_fan_the_first_x_layers",
    "overhang_fan_speed",
    "enable_overhang_bridge_fan",
    "slow_down_for_layer_cooling",
    "slow_down_layer_time",
    "slow_down_min_speed",
    "nozzle_temperature_initial_layer",
    "hot_plate_temp_initial_layer",
    "filament_flow_ratio",
    "enable_pressure_advance",
    "pressure_advance",
];

/// Fuzzy skin settings (`fuzzy.rs` reads them from the raw map). An object's own value is applied, so an
/// object setting with one of these keys is not reported as unsupported. A height range does not carry them.
pub const FUZZY_KEYS: &[&str] = &[
    "fuzzy_skin",
    "fuzzy_skin_mode",
    "fuzzy_skin_thickness",
    "fuzzy_skin_point_distance",
    "fuzzy_skin_first_layer",
    "fuzzy_skin_noise_type",
    "fuzzy_skin_scale",
    "fuzzy_skin_octaves",
    "fuzzy_skin_persistence",
    "fuzzy_skin_ripple_offset",
    "fuzzy_skin_ripples_per_layer",
    "fuzzy_skin_layers_between_ripple_offset",
];

/// The printer retraction settings a filament may override with its own `filament_` value (Orca 2.4.2
/// PrintConfig.cpp `filament_extruder_override_keys`), and the angle a lift climbs at (`filament_travel_slope`, which a
/// `PrusaSlicer` filament sets for its ramping lift).
pub const FILAMENT_OVERRIDES: [&str; 17] = [
    "retraction_length",
    "z_hop",
    "z_hop_types",
    "retract_lift_above",
    "retract_lift_below",
    "retract_lift_enforce",
    "retraction_speed",
    "deretraction_speed",
    "retract_restart_extra",
    "retraction_minimum_travel",
    "wipe_distance",
    "retract_when_changing_layer",
    "wipe",
    "retract_before_wipe",
    "long_retractions_when_cut",
    "retraction_distances_when_cut",
    "travel_slope",
];

/// Keys a height range may change: they only touch how a layer is written,
/// how its walls are laid out or which filament prints a feature, not the
/// geometry other layers depend on.
pub const RANGE_KEYS: &[&str] = &[
    "wall_loops",
    "nozzle_temperature",
    "filament_flow_ratio",
    "enable_pressure_advance",
    "pressure_advance",
    "outer_wall_speed",
    "inner_wall_speed",
    "sparse_infill_speed",
    "internal_solid_infill_speed",
    "top_surface_speed",
    "travel_speed",
    "retraction_length",
    "retraction_speed",
    "retraction_minimum_travel",
    "outer_wall_filament_id",
    "inner_wall_filament_id",
    "sparse_infill_filament_id",
    "internal_solid_filament_id",
    "top_surface_filament_id",
    "bottom_surface_filament_id",
];

fn bad(key: &'static str) -> Error {
    Error::Config {
        key,
        reason: "unexpected value".to_owned(),
    }
}

/// Density used when the config has none, g/cm3 (PLA).
pub const DEFAULT_DENSITY: f64 = 1.24;

/// Automatic line width as a multiple of the nozzle diameter.
pub const AUTO_WIDTH_RATIO: f64 = 1.125;

/// What [`PrintConfig::for_nozzle`] reads per nozzle: the layer height limits, the layer height and the line widths.
const NOZZLE_KEYS: [&str; 17] = [
    "min_layer_height",
    "max_layer_height",
    "layer_height",
    "line_width",
    "outer_wall_line_width",
    "inner_wall_line_width",
    "sparse_infill_line_width",
    "internal_solid_infill_line_width",
    "top_surface_line_width",
    "support_line_width",
    "initial_layer_line_width",
    "initial_layer_outer_wall_line_width",
    "initial_layer_inner_wall_line_width",
    "initial_layer_sparse_infill_line_width",
    "initial_layer_internal_solid_infill_line_width",
    "initial_layer_top_surface_line_width",
    "initial_layer_support_line_width",
];

/// What a width of 0 means for the top surface: the nozzle diameter itself (Orca's and Bambu
/// Studio's `Flow::auto_extrusion_width`).
pub const AUTO_NOZZLE_WIDTH_RATIO: f64 = 1.0;

/// A line width: millimeters, a percentage of the nozzle ("110%"), or 0 for automatic.
pub(crate) fn width(v: &Value, nozzle: f64) -> Option<f64> {
    width_auto(v, nozzle, AUTO_WIDTH_RATIO)
}

/// [`width`] with the factor of the nozzle that a 0 stands for.
fn width_auto(v: &Value, nozzle: f64, auto: f64) -> Option<f64> {
    let percent = first_text(v).is_some_and(|s| s.ends_with('%'));
    let n = num(v)?;
    Some(if n == 0.0 {
        nozzle * auto
    } else if percent {
        nozzle * n / 100.0
    } else {
        n
    })
}

/// A number, a numeric string, or a percent string ("15%"): a number of mm, or a percent of `base`
/// (Orca's `FloatOrPercent`).
pub(crate) fn float_or_percent(v: &Value, base: f64) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(_) => {
            let t = first_text(v)?;
            match t.strip_suffix('%') {
                Some(p) => p.trim().parse::<f64>().ok().map(|p| p * 0.01 * base),
                None => t.parse().ok(),
            }
        }
        Value::Array(a) => a.first().and_then(|x| float_or_percent(x, base)),
        _ => None,
    }
}

/// A number, a numeric or percent string, or the first slot of a per-extruder value: a list, or the comma-separated
/// string a project's object settings carry ("50,nil"). `nil` in that slot is no number.
fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(_) => {
            let t = first_text(v)?;
            if t == "nil" {
                return None;
            }
            t.trim_end_matches('%').trim().parse().ok()
        }
        Value::Array(a) => a.first().and_then(num),
        _ => None,
    }
}

/// A list of numbers, a single number, or Orca's comma-separated string. A `nil` entry after the first repeats the
/// one before it.
fn nums(v: &Value) -> Option<Vec<f64>> {
    let entries: Vec<Value> = match v {
        Value::Array(a) => a.clone(),
        Value::String(s) if s.contains(',') => s.split(',').map(|p| Value::String(p.to_owned())).collect(),
        other => return num(other).map(|n| vec![n]),
    };
    let mut out: Vec<f64> = Vec::with_capacity(entries.len());
    for e in &entries {
        let n = match (num(e), out.last()) {
            (Some(n), _) => n,
            (None, Some(&prev)) if is_nil(e) => prev,
            _ => return None,
        };
        out.push(n);
    }
    Some(out)
}

/// The text of a value's first slot, trimmed: a string's part before its first comma, or a list's first entry.
fn first_text(v: &Value) -> Option<&str> {
    match v {
        Value::String(s) => s.split(',').next().map(str::trim),
        Value::Array(a) => a.first().and_then(Value::as_str).map(str::trim),
        _ => None,
    }
}

/// `nil`: a per-extruder slot that is not set.
fn is_nil(v: &Value) -> bool {
    v.as_str().is_some_and(|s| s.trim() == "nil")
}

/// The value's first slot is `nil` ("nil", "nil,60" or `["nil", ...]`): it sets nothing for a one-extruder printer.
fn nil_first(v: &Value) -> bool {
    first_text(v) == Some("nil")
}

/// The slots of a per-extruder number value that leaves some unset: a list, or a comma-separated string, whose
/// entries are each a number (a percent too) or `nil`, with at least one `nil`. None for any other value.
fn nil_slots(v: &Value) -> Option<Vec<Value>> {
    let slots: Vec<Value> = match v {
        Value::Array(a) => a.clone(),
        Value::String(s) => s.split(',').map(|p| Value::String(p.trim().to_owned())).collect(),
        _ => return None,
    };
    let numeric = |x: &Value| x.is_number() || num(x).is_some();
    (slots.iter().any(is_nil) && slots.iter().all(|x| is_nil(x) || numeric(x))).then_some(slots)
}

/// `map` with each per-extruder value's `nil` slots filled from `before` (the settings it applies over): an object's
/// "50,nil" over a profile's `["300", "300"]` reads `["50", "300"]`, as Bambu Studio's per-extruder overrides mean.
/// A slot `before` has no value for stays `nil`. Such a value comes back as a list (a lone "nil" as the slot it
/// takes). None when no value has a `nil` slot.
fn fill_nil_slots(
    map: &serde_json::Map<String, Value>,
    before: &serde_json::Map<String, Value>,
) -> Option<serde_json::Map<String, Value>> {
    let mut out: Option<serde_json::Map<String, Value>> = None;
    for (k, v) in map {
        let Some(mut slots) = nil_slots(v) else { continue };
        let prior: Vec<Value> = match before.get(k) {
            Some(Value::Array(a)) => a.clone(),
            Some(Value::String(s)) if s.contains(',') => {
                s.split(',').map(|p| Value::String(p.trim().to_owned())).collect()
            }
            Some(other) => vec![other.clone()],
            None => Vec::new(),
        };
        for (i, slot) in slots.iter_mut().enumerate() {
            if let Some(p) = prior
                .get(i)
                .filter(|p| is_nil(slot) && !is_nil(p) && !p.is_null())
            {
                *slot = p.clone();
            }
        }
        let value = match (v, slots.as_slice()) {
            (Value::String(s), [one]) if !s.contains(',') => one.clone(),
            _ => Value::Array(slots),
        };
        if &value != v {
            out.get_or_insert_with(|| map.clone()).insert(k.clone(), value);
        }
    }
    out
}

/// The points of a printable area as a config or a project's settings carry it: Orca's `"XxY"` texts or `[x, y]`
/// pairs, or the texts in one comma separated string.
pub(crate) fn area_points(v: &Value) -> Option<Vec<[f64; 2]>> {
    match v {
        Value::String(s) => points(&Value::Array(
            s.split(',').map(|p| Value::String(p.to_owned())).collect(),
        )),
        _ => points(v),
    }
}

/// `[[x, y], ...]` or Orca's `["0x0", "256x0", ...]`.
fn points(v: &Value) -> Option<Vec<[f64; 2]>> {
    let Value::Array(a) = v else { return None };
    a.iter()
        .map(|p| match p {
            Value::Array(xy) => Some([num(xy.first()?)?, num(xy.get(1)?)?]),
            Value::String(s) => {
                let (x, y) = s.split_once('x')?;
                Some([x.trim().parse().ok()?, y.trim().parse().ok()?])
            }
            _ => None,
        })
        .collect()
}

/// `aegis` is the wall generator value for our implementation of preFlight's Athena method; `athena` stays a
/// permanent alias that reads the same.
pub(crate) fn is_aegis(value: &str) -> bool {
    value == "aegis" || value == "athena"
}

/// aegis (`wall_generator` or `perimeter_generator` = `aegis`, or the alias `athena`): the center distance of the outer bead to the
/// first inner one and of inner beads, mm (preFlight `PreciseWalls`). A spacing is the bead width less the
/// overlap, and a percent overlap is of twice the layer height, so the default 10.73 percent is the
/// (1 - pi/4) h that Orca's flow spacing leaves. `external_perimeter_overlap` only counts with two walls or
/// more and `perimeter_perimeter_overlap` (80 percent at most) with three or more; the outer to first inner
/// spacing averages the two beads' spacings. A bare number is mm; the spacing never goes under a fifth of
/// the width. None for any other generator.
pub(crate) fn athena_spacing(
    cfg: &PrintConfig,
    ext: f64,
    inner: f64,
    layer_height: f64,
) -> Option<(f64, f64)> {
    let generator = ["perimeter_generator", "wall_generator"]
        .iter()
        .find_map(|k| match cfg.raw.get(*k) {
            Some(Value::String(s)) => Some(s.as_str()),
            _ => None,
        });
    if !generator.is_some_and(is_aegis) {
        return None;
    }
    // preFlight's key names first, then the ones this engine used before.
    let overlap = |keys: &[&str]| keys.iter().find_map(|k| cfg.raw.get(*k));
    let standard = (1.0 - std::f64::consts::FRAC_PI_4) * 50.0;
    let spacing = |width: f64, ov: Option<&Value>, cap: f64| -> f64 {
        let amount = match ov {
            Some(Value::String(t)) if t.trim().ends_with('%') => {
                let p = t
                    .trim()
                    .trim_end_matches('%')
                    .trim()
                    .parse::<f64>()
                    .unwrap_or(standard);
                layer_height * (p.min(cap) * 2.0 / 100.0)
            }
            Some(Value::String(t)) => t.trim().parse::<f64>().unwrap_or(0.0).min(width),
            Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0).min(width),
            _ => layer_height * (standard * 2.0 / 100.0),
        };
        (width - amount).max(width * 0.2)
    };
    let walls = cfg.wall_loops;
    let ext_ov =
        overlap(&["external_perimeter_overlap", "ext_perimeter_perimeter_overlap"]).filter(|_| walls >= 2);
    let int_ov = overlap(&["perimeter_perimeter_overlap"]).filter(|_| walls >= 3);
    Some((
        f64::midpoint(spacing(ext, ext_ov, 100.0), spacing(inner, ext_ov, 100.0)),
        spacing(inner, int_ov, 80.0),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn for_nozzle_takes_its_nozzles_size_widths_and_layer_height() {
        use serde_json::json;
        let c = PrintConfig::from_value(&json!({
            "nozzle_diameter": [0.4, 0.6],
            "line_width": "0",
            "outer_wall_line_width": "110%",
            "inner_wall_line_width": [0.45, 0.62],
            "top_surface_line_width": 0.42,
            "layer_height": [0.2, 0.3],
            "max_layer_height": [0.28, 0.42],
        }))
        .unwrap();
        let n = c.for_nozzle(1).unwrap();
        assert!((n.nozzle_diameter - 0.6).abs() < 1e-9);
        assert!((n.line_width - 0.675).abs() < 1e-9, "{}", n.line_width);
        assert!((n.feature_widths.outer_wall.unwrap() - 0.66).abs() < 1e-9);
        assert!((n.feature_widths.inner_wall.unwrap() - 0.62).abs() < 1e-9);
        // A width set as one length is that length on every nozzle.
        assert!((n.feature_widths.top_surface.unwrap() - 0.42).abs() < 1e-9);
        assert!((n.layer_height - 0.3).abs() < 1e-9);
        assert!((n.raw_number("max_layer_height", 0.0) - 0.42).abs() < 1e-9);
        // The printer's per-extruder sizes stay whole for the paths.
        assert_eq!(n.raw.get("nozzle_diameter"), Some(&json!([0.4, 0.6])));
        // The first nozzle is the plate's settings.
        let f = c.for_nozzle(0).unwrap();
        assert!((f.nozzle_diameter - 0.4).abs() < 1e-9 && (f.layer_height - 0.2).abs() < 1e-9);
        assert!((f.line_width - c.line_width).abs() < 1e-12);
    }

    #[test]
    fn for_nozzle_refuses_a_layer_taller_than_its_nozzle() {
        use serde_json::json;
        let c = PrintConfig::from_value(&json!({"nozzle_diameter": [0.6, 0.25], "layer_height": [0.3, 0.3]}))
            .unwrap();
        let e = c.for_nozzle(1).unwrap_err().to_string();
        assert!(e.contains("0.25 mm nozzle"), "{e}");
    }

    #[test]
    fn widths_far_from_the_nozzle_are_the_lengths_set_by_hand() {
        use serde_json::json;
        let c = PrintConfig::from_value(&json!({
            "nozzle_diameter": [0.4, 0.8],
            "line_width": "0",
            "outer_wall_line_width": 0.42,
            "inner_wall_line_width": "150%",
            "sparse_infill_line_width": 1.0,
        }))
        .unwrap()
        .for_nozzle(1)
        .unwrap();
        assert_eq!(c.widths_far_from_nozzle(), vec![("outer_wall_line_width", 0.42)]);
    }

    #[test]
    fn per_extruder_values_read_their_first_slot() {
        use serde_json::json;
        // A bare value, a list, and the comma-separated form of a project's object settings.
        assert_eq!(num(&json!(50)), Some(50.0));
        assert_eq!(num(&json!("50")), Some(50.0));
        assert_eq!(num(&json!("50,nil")), Some(50.0));
        assert_eq!(num(&json!("50, 60")), Some(50.0));
        assert_eq!(num(&json!(["50", "nil"])), Some(50.0));
        assert_eq!(num(&json!([50, 60])), Some(50.0));
        assert_eq!(num(&json!("80%,nil")), Some(80.0));
        // `nil` in the first slot is no number; it sets nothing.
        assert_eq!(num(&json!("nil,60")), None);
        assert_eq!(num(&json!("nil")), None);
        assert!(nil_first(&json!("nil,60")) && nil_first(&json!(["nil", "60"])));
        assert!(!nil_first(&json!("50,nil")) && !nil_first(&json!(50)));
        assert_eq!(nums(&json!("220,nil")), Some(vec![220.0, 220.0]));
        assert_eq!(nums(&json!(["0.8", "nil"])), Some(vec![0.8, 0.8]));
        assert!((float_or_percent(&json!("50%,nil"), 4.0).unwrap_or(0.0) - 2.0).abs() < 1e-9);
        assert!((width(&json!("110%,nil"), 0.4).unwrap_or(0.0) - 0.44).abs() < 1e-9);
        // Any other text is still no number.
        assert_eq!(num(&json!("fast,nil")), None);
    }

    #[test]
    fn per_extruder_settings_apply_their_slot_and_nil_keeps_the_setting() {
        use serde_json::json;
        let mut c = PrintConfig::from_value(&json!({
            "inner_wall_speed": ["300", "300"],
            "support_speed": "150",
            "outer_wall_line_width": "0.42"
        }))
        .unwrap();
        c.apply_value(&json!({
            "inner_wall_speed": "50,nil",
            "sparse_infill_speed": "60,nil",
            "internal_solid_infill_speed": ["70", "nil"],
            "top_surface_speed": "80,nil",
            "gap_infill_speed": "90,nil",
            "support_speed": "40,nil",
            "wall_loops": "3,nil",
            "outer_wall_line_width": "110%,nil"
        }))
        .unwrap();
        assert!((c.inner_wall_speed - 50.0).abs() < 1e-9);
        assert!((c.sparse_infill_speed - 60.0).abs() < 1e-9);
        assert!((c.internal_solid_infill_speed - 70.0).abs() < 1e-9);
        assert!((c.top_surface_speed - 80.0).abs() < 1e-9);
        assert!((c.gap_infill_speed - 90.0).abs() < 1e-9);
        assert!((c.support.speed - 40.0).abs() < 1e-9);
        assert_eq!(c.wall_loops, 3);
        assert!((c.raw_number("support_speed", 0.0) - 40.0).abs() < 1e-9);
        // The second slot that was nil takes the profile's second value.
        assert_eq!(c.raw["inner_wall_speed"], json!(["50", "300"]));
        // A nil first slot keeps what the settings had, here and in the raw map.
        c.apply_value(&json!({ "inner_wall_speed": "nil,60", "support_speed": "nil" }))
            .unwrap();
        assert!((c.inner_wall_speed - 50.0).abs() < 1e-9);
        assert!((c.support.speed - 40.0).abs() < 1e-9);
        assert_eq!(c.raw["inner_wall_speed"], json!(["50", "60"]));
        assert!((c.raw_number("support_speed", 0.0) - 40.0).abs() < 1e-9);
        // With nothing under it a nil first slot leaves the default.
        let d = PrintConfig::from_value(&json!({ "travel_speed": "nil,400" })).unwrap();
        assert!((d.travel_speed - PrintConfig::default().travel_speed).abs() < 1e-9);
    }

    #[test]
    fn bambu_auto_sentinels_parse() {
        // bambu studio writes every value as a string, -1 for auto
        let c = PrintConfig::from_value(&serde_json::json!({
            "raft_first_layer_expansion": "-1",
            "tree_support_wall_count": "-1",
        }))
        .unwrap();
        assert!((c.raw_number("raft_first_layer_expansion", 0.0) - 2.0).abs() < 1e-9);
        assert_eq!(c.support.tree_settings.wall_count, 0);
        // a bad expansion only matters with a raft or supports
        let bad = |extra: Value| {
            let mut v = serde_json::json!({"raft_first_layer_expansion": "500"});
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            PrintConfig::from_value(&v)
        };
        assert!(bad(serde_json::json!({"raft_layers": "0", "enable_support": "0"})).is_ok());
        assert!(bad(serde_json::json!({"raft_layers": "2"})).is_err());
        assert!(bad(serde_json::json!({"enable_support": "1"})).is_err());
    }

    #[test]
    fn the_defaults_are_the_schema_defaults() {
        // Every process default of the schema parses, and a config that leaves everything out is the same
        // as the defaults any host starts from.
        let v = process_defaults();
        let mut c = PrintConfig::builtin();
        c.apply_value(&v).unwrap();
        let parsed = PrintConfig::from_value(&serde_json::json!({})).unwrap();
        assert_eq!(format!("{:?}", PrintConfig::default()), format!("{parsed:?}"));
        assert_eq!(format!("{c:?}"), format!("{parsed:?}"));
        let Value::Object(map) = v else {
            panic!("not an object")
        };
        assert!(map.len() > 300, "{}", map.len());
        for (k, want) in &map {
            if !crate::preflight::is_never_imported(k) {
                assert_eq!(parsed.raw.get(k), Some(want), "{k}");
            }
        }
        // The values the schema and the app show for the visible defaults.
        assert_eq!(parsed.seam_position, SeamPosition::Aligned);
        assert!(parsed.arachne_walls());
        // The default wall generator is aegis, and the old name athena reads the same.
        assert_eq!(
            parsed.raw.get("wall_generator"),
            Some(&Value::String("aegis".into()))
        );
        assert!(athena_spacing(&parsed, 0.42, 0.45, 0.2).is_some());
        let old = PrintConfig::from_value(&serde_json::json!({"wall_generator": "athena"})).unwrap();
        assert!(old.arachne_walls() && athena_spacing(&old, 0.42, 0.45, 0.2).is_some());
        let arachne = PrintConfig::from_value(&serde_json::json!({"wall_generator": "arachne"})).unwrap();
        assert!(arachne.arachne_walls() && athena_spacing(&arachne, 0.42, 0.45, 0.2).is_none());
    }

    #[test]
    fn reads_typed_and_orca_forms() {
        let c = PrintConfig::from_json(
            br#"{"layer_height":0.28,"sparse_infill_density":"20%","nozzle_diameter":["0.6"],
                "printable_area":["0x0","220x0","220x220","0x220"],"gcode_flavor":"klipper",
                "wall_loops":3,"brim_type":"no_brim"}"#,
        )
        .unwrap();
        assert!((c.layer_height - 0.28).abs() < 1e-9);
        assert!((c.sparse_infill_density - 20.0).abs() < 1e-9);
        assert!((c.nozzle_diameter - 0.6).abs() < 1e-9);
        assert!((c.printable_area[1][0] - 220.0).abs() < 1e-9);
        assert_eq!(c.gcode_flavor, GcodeFlavor::Klipper);
        assert_eq!(c.wall_loops, 3);
        assert!(c.brim_width.abs() < 1e-9);
    }

    #[test]
    fn a_brim_type_over_no_brim_brings_the_brim_width_back() {
        let plate =
            PrintConfig::from_value(&serde_json::json!({"brim_type": "no_brim", "brim_width": 5})).unwrap();
        assert!(plate.brim_width.abs() < 1e-9);
        for kind in [
            "outer_only",
            "outer_and_inner",
            "inner_only",
            "brim_ears",
            "painted",
        ] {
            let mut c = plate.clone();
            c.apply_value(&serde_json::json!({"brim_type": kind})).unwrap();
            assert!((c.brim_width - 5.0).abs() < 1e-9, "{kind}: {}", c.brim_width);
            c.apply_value(&serde_json::json!({"brim_type": "no_brim"}))
                .unwrap();
            assert!(c.brim_width.abs() < 1e-9, "{kind}: {}", c.brim_width);
        }
    }

    #[test]
    fn line_width_auto_and_percent() {
        let auto = PrintConfig::from_json(br#"{"line_width":"0","nozzle_diameter":[0.4]}"#).unwrap();
        assert!((auto.line_width - 0.45).abs() < 1e-9);
        let zero = PrintConfig::from_json(br#"{"line_width":0,"nozzle_diameter":[0.6]}"#).unwrap();
        assert!((zero.line_width - 0.675).abs() < 1e-9);
        let pct = PrintConfig::from_json(br#"{"line_width":"110%","nozzle_diameter":["0.4"]}"#).unwrap();
        assert!((pct.line_width - 0.44).abs() < 1e-9);
        let mm = PrintConfig::from_json(br#"{"line_width":"0.45"}"#).unwrap();
        assert!((mm.line_width - 0.45).abs() < 1e-9);
    }

    #[test]
    fn skirt_and_z_travel_speeds_stay_within_the_speed_range() {
        use serde_json::json;
        // 1e9 went into the G-code as F60000000000.
        for key in ["skirt_speed", "travel_speed_z"] {
            for bad in [json!(1e9), json!(2001), json!(-1), json!("inf")] {
                let err = PrintConfig::from_value(&json!({ key: bad })).unwrap_err();
                assert!(err.to_string().contains(key), "{key} {bad}: {err}");
            }
            // 0 is Orca's "use the usual speed".
            for ok in [json!(0), json!(50), json!([12]), json!(2000)] {
                assert!(PrintConfig::from_value(&json!({ key: ok })).is_ok(), "{key} {ok}");
            }
        }
    }

    #[test]
    fn retraction_lengths_stay_within_what_an_extruder_can_mean() {
        use serde_json::json;
        // 1e9 mm went into the G-code as G1 E-1000000000: the extruder would run backwards for hours.
        for (key, bad, ok) in [
            (
                "retraction_length",
                [json!(51), json!(1e9), json!(-1)],
                [json!(0), json!(0.8), json!([6.5, 50])],
            ),
            (
                "filament_retraction_length",
                [json!([2, 60]), json!(["inf"]), json!([-0.5])],
                [json!(["nil", 3]), json!([0.8]), json!([50])],
            ),
            (
                "retract_length_toolchange",
                [json!(201), json!([18, 1e9]), json!(-1)],
                [json!(0), json!([18]), json!(200)],
            ),
        ] {
            for v in bad {
                let err = PrintConfig::from_value(&json!({ key: v })).unwrap_err();
                assert!(err.to_string().contains(key), "{key} {v}: {err}");
            }
            for v in ok {
                assert!(PrintConfig::from_value(&json!({ key: v })).is_ok(), "{key} {v}");
            }
        }
    }

    #[test]
    fn a_line_width_set_by_hand_is_wider_than_the_layer_as_orca_requires() {
        use serde_json::json;
        let at = |extra: serde_json::Value| {
            let mut c = json!({ "layer_height": 0.2, "nozzle_diameter": [0.4] });
            for (k, v) in extra.as_object().unwrap() {
                c[k] = v.clone();
            }
            PrintConfig::from_value(&c)
        };
        // Orca's validate_extrusion_width: "Too small line width" at or below the layer height.
        for key in [
            "line_width",
            "outer_wall_line_width",
            "sparse_infill_line_width",
            "internal_solid_infill_line_width",
            "skin_infill_line_width",
            "skeleton_infill_line_width",
        ] {
            for bad in [json!(0.15), json!(0.2), json!("50%"), json!("0.1%")] {
                let err = at(json!({ key: bad })).unwrap_err();
                assert!(err.to_string().contains(key), "{key} {bad}: {err}");
            }
            // Wider than the layer, or 0 for automatic.
            for ok in [json!(0.21), json!(0.42), json!("110%"), json!(0)] {
                assert!(at(json!({ key: ok })).is_ok(), "{key} {ok}");
            }
        }
        // A bridge line may not be wider than the nozzle, and is held to the layer unless bridges are thick.
        assert!(at(json!({ "bridge_line_width": "0.1%" })).is_err());
        assert!(at(json!({ "bridge_line_width": 0.5 })).is_err());
        assert!(at(json!({ "bridge_line_width": "100%" })).is_ok());
        assert!(
            at(json!({ "bridge_line_width": 0.2, "thick_bridges": true, "thick_internal_bridges": true }))
                .is_ok()
        );
        assert!(at(json!({ "bridge_line_width": 0.2 })).is_err());
    }

    #[test]
    fn fuzzy_skin_and_raft_sizes_keep_to_their_ranges() {
        use serde_json::json;
        // A point distance of 0 or -1 never finished; a huge thickness or raft expansion crashed the slice.
        for (key, bad, ok) in [
            (
                "fuzzy_skin_point_distance",
                [json!(0), json!(-1), json!(6)],
                [json!(0.01), json!(0.3), json!(5)],
            ),
            (
                "fuzzy_skin_thickness",
                [json!(1e9), json!("inf"), json!(-0.1)],
                [json!(0), json!(0.2), json!(2)],
            ),
            (
                "raft_expansion",
                [json!(1e9), json!("inf"), json!(-1)],
                [json!(0), json!(1.5), json!(100)],
            ),
            // -1 is bambu studio's auto
            (
                "raft_first_layer_expansion",
                [json!(1e9), json!("inf"), json!(500)],
                [json!(0), json!(-1), json!(100)],
            ),
        ] {
            // the raft keys are checked when there is a raft
            let with = |v: &Value| {
                let mut o = json!({ key: v });
                if key.starts_with("raft_") {
                    o["raft_layers"] = json!(2);
                }
                o
            };
            for v in bad {
                let err = PrintConfig::from_value(&with(&v)).unwrap_err();
                assert!(err.to_string().contains(key), "{key} {v}: {err}");
            }
            for v in ok {
                assert!(PrintConfig::from_value(&with(&v)).is_ok(), "{key} {v}");
            }
        }
    }

    #[test]
    fn the_prime_tower_rotation_is_a_number() {
        use serde_json::json;
        // An infinite rotation never finished slicing on a two-extruder plate.
        for v in [json!("inf"), json!("nan"), json!(1e9), json!(-4000)] {
            let err = PrintConfig::from_value(&json!({ "wipe_tower_rotation_angle": v })).unwrap_err();
            assert!(
                err.to_string().contains("wipe_tower_rotation_angle"),
                "{v}: {err}"
            );
        }
        // Angles past a turn wrap around, as they do in Orca.
        for v in [json!(0), json!(-90), json!("45"), json!(720)] {
            assert!(
                PrintConfig::from_value(&json!({ "wipe_tower_rotation_angle": v })).is_ok(),
                "{v}"
            );
        }
    }

    #[test]
    fn the_prime_tower_brim_is_held_to_a_bed_sized_width() {
        use serde_json::json;
        // An infinite tower brim never finished slicing on a two-extruder plate.
        for v in [json!("inf"), json!(1e9), json!(101), json!(-2)] {
            let err = PrintConfig::from_value(&json!({ "prime_tower_brim_width": v })).unwrap_err();
            assert!(err.to_string().contains("prime_tower_brim_width"), "{v}: {err}");
        }
        // -1 is Orca's automatic width.
        for v in [json!(-1), json!(0), json!(3), json!("10"), json!(100)] {
            assert!(
                PrintConfig::from_value(&json!({ "prime_tower_brim_width": v })).is_ok(),
                "{v}"
            );
        }
    }

    #[test]
    fn tolerances_and_overlaps_turn_away_only_nonsense() {
        use serde_json::json;
        // Each of these crashed the slice at 1e9 or "inf" (overflow in the scaled outlines or the
        // extrusion total).
        for (key, ok) in [
            ("internal_bridge_flow", [json!(0), json!(1.2), json!(2)]),
            ("resolution", [json!(0), json!(0.0125), json!(10)]),
            ("slice_closing_radius", [json!(0), json!(0.049), json!(10)]),
            ("min_feature_size", [json!(0), json!("25%"), json!(500)]),
            (
                "top_bottom_infill_wall_overlap",
                [json!(-100), json!("25%"), json!(100)],
            ),
        ] {
            for v in [json!(1e9), json!(-1e9), json!("inf")] {
                let err = PrintConfig::from_value(&json!({ key: v })).unwrap_err();
                assert!(err.to_string().contains(key), "{key} {v}: {err}");
            }
            for v in ok {
                assert!(PrintConfig::from_value(&json!({ key: v })).is_ok(), "{key} {v}");
            }
        }
    }

    #[test]
    fn surface_densities_keep_to_orcas_ranges() {
        use serde_json::json;
        // A bottom density of 1e-6 spread the lines past the scaled range and crashed; a foot density of
        // 1e9 squeezed them to nothing and never finished.
        for (key, bad, ok) in [
            (
                "bottom_surface_density",
                [json!(1e-6), json!(9), json!(101), json!("inf")],
                [json!(10), json!("80%"), json!(100)],
            ),
            (
                "elefant_foot_layers_density",
                [json!(1e9), json!(49), json!(-1), json!("nan")],
                [json!(50), json!("75%"), json!(100)],
            ),
            (
                "top_surface_density",
                [json!(1e-6), json!(0.5), json!(101), json!(-1)],
                [json!(0), json!(1), json!("100%")],
            ),
        ] {
            for v in bad {
                let err = PrintConfig::from_value(&json!({ key: v })).unwrap_err();
                assert!(err.to_string().contains(key), "{key} {v}: {err}");
            }
            for v in ok {
                assert!(PrintConfig::from_value(&json!({ key: v })).is_ok(), "{key} {v}");
            }
        }
    }

    #[test]
    fn compensations_turn_away_only_nonsense() {
        use serde_json::json;
        // These overflowed the scaled outlines (or ran for minutes at 1000 mm) instead of slicing.
        for key in [
            "elefant_foot_compensation",
            "xy_hole_compensation",
            "xy_contour_compensation",
        ] {
            for bad in [json!("inf"), json!(1e9), json!(1000), json!(-6)] {
                let err = PrintConfig::from_value(&json!({ key: bad })).unwrap_err();
                assert!(err.to_string().contains(key), "{key} {bad}: {err}");
            }
            for ok in [json!(0.15), json!("-0.1"), json!(0), json!(5)] {
                assert!(PrintConfig::from_value(&json!({ key: ok })).is_ok(), "{key} {ok}");
            }
        }
    }

    #[test]
    fn flow_ratios_keep_to_orcas_ranges() {
        use serde_json::json;
        // An infinite print flow ratio overflowed the extrusion total and crashed the G-code writer.
        for (key, lo) in [
            ("print_flow_ratio", 0.01),
            ("top_solid_infill_flow_ratio", 0.0),
            ("first_layer_flow_ratio", 0.0),
            ("support_interface_flow_ratio", 0.0),
        ] {
            for bad in [json!("inf"), json!(1e9), json!(2.5), json!(lo - 0.01)] {
                let err = PrintConfig::from_value(&json!({ key: bad })).unwrap_err();
                assert!(err.to_string().contains(key), "{key} {bad}: {err}");
            }
            for ok in [json!(0.95), json!("1.05"), json!(2), json!(lo)] {
                assert!(PrintConfig::from_value(&json!({ key: ok })).is_ok(), "{key} {ok}");
            }
        }
    }

    #[test]
    fn feature_line_widths_are_range_checked_like_line_width() {
        use serde_json::json;
        // A width this wide overflowed the scaled geometry and crashed the slice.
        for key in [
            "outer_wall_line_width",
            "inner_wall_line_width",
            "sparse_infill_line_width",
            "internal_solid_infill_line_width",
            "top_surface_line_width",
            "support_line_width",
            "initial_layer_line_width",
        ] {
            for bad in [json!(1e9), json!("inf"), json!("5000%")] {
                let err = PrintConfig::from_value(&json!({ key: bad })).unwrap_err();
                assert!(err.to_string().contains(key), "{key} {bad}: {err}");
            }
            for ok in [json!(0.42), json!(0), json!("110%")] {
                assert!(PrintConfig::from_value(&json!({ key: ok })).is_ok(), "{key} {ok}");
            }
        }
    }

    #[test]
    fn a_zero_first_layer_or_support_width_is_not_set() {
        use serde_json::json;
        let c = PrintConfig::from_value(&json!({
            "line_width": 0.48, "outer_wall_line_width": 0.42, "inner_wall_line_width": 0.45,
            "initial_layer_line_width": 0, "support_line_width": "0%"
        }))
        .unwrap();
        assert_eq!(c.feature_widths.initial_layer, None);
        assert!((c.support_width() - 0.48).abs() < 1e-9);
        let first = c.for_first_layer();
        assert!((first.outer_wall_width() - 0.42).abs() < 1e-9);
        assert!((first.inner_wall_width() - 0.45).abs() < 1e-9);
        assert!((first.line_width - 0.48).abs() < 1e-9);
        // The first layer's supports print at `line_width`, over a support width of their own.
        let c = PrintConfig::from_value(&json!({
            "line_width": 0.48, "initial_layer_line_width": 0, "support_line_width": 0.4
        }))
        .unwrap();
        assert!((c.support_width() - 0.4).abs() < 1e-9);
        assert!((c.first_layer_support_width() - 0.48).abs() < 1e-9);
        assert!((c.for_first_layer().support_width() - 0.48).abs() < 1e-9);
        // Left out, the key reads as the schema default, 0; set, every first-layer line takes it.
        let c = PrintConfig::from_value(&json!({ "line_width": 0.48, "support_line_width": 0.4 })).unwrap();
        assert!((c.first_layer_support_width() - 0.48).abs() < 1e-9);
        let c =
            PrintConfig::from_value(&json!({ "initial_layer_line_width": 0.5, "support_line_width": 0.4 }))
                .unwrap();
        assert!((c.first_layer_support_width() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn first_layer_widths_per_feature_give_the_first_layer_its_own_widths_and_height() {
        use serde_json::json;
        let c = PrintConfig::from_value(&json!({
            "layer_height": 0.1, "initial_layer_print_height": 0.2, "line_width": 0.45,
            "inner_wall_line_width": 0.15, "initial_layer_line_width": 0,
            "initial_layer_inner_wall_line_width": 0.3, "initial_layer_outer_wall_line_width": 0,
            "initial_layer_support_line_width": 0
        }))
        .unwrap();
        assert!(c.has_first_layer_widths());
        // The supports' first layer width at 0 is the nozzle's own (0.4), the outer wall's 1.125 times it.
        assert!((c.first_layer_support_width() - 0.4).abs() < 1e-9);
        let first = c.for_first_layer();
        assert!((first.inner_wall_width() - 0.3).abs() < 1e-9);
        assert!((first.outer_wall_width() - 0.45).abs() < 1e-9);
        // Lines without a first layer width of their own (the skirt) take the first layer inner wall width, and the
        // lines are laid out for the first layer's own 0.2 mm.
        assert!((first.line_width - 0.3).abs() < 1e-9);
        assert!((first.layer_height - 0.2).abs() < 1e-9);
        assert_eq!(first.for_first_layer(), first);
        // Without them the first layer keeps each feature's own width, as before.
        let plain = PrintConfig::from_value(&json!({ "layer_height": 0.1, "initial_layer_print_height": 0.2, "inner_wall_line_width": 0.15, "initial_layer_line_width": 0 })).unwrap();
        assert!(!plain.has_first_layer_widths());
        assert!((plain.for_first_layer().layer_height - 0.1).abs() < 1e-9);
    }

    #[test]
    fn reads_support_style_and_tree_keys() {
        let c = PrintConfig::from_json(
            br#"{"support_style":"tree_hybrid","tree_support_branch_angle":"35","tree_support_wall_count":2,
                "tree_support_auto_brim":"0","support_threshold_overlap":"60%"}"#,
        )
        .unwrap();
        assert_eq!(c.support.style, SupportStyle::TreeHybrid);
        assert!((c.support.tree_settings.branch_angle - 35.0).abs() < 1e-9);
        assert_eq!(c.support.tree_settings.wall_count, 2);
        assert!(!c.support.tree_settings.auto_brim);
        assert!((c.support.threshold_overlap - 60.0).abs() < 1e-9);
        // OrcaSlicer's defaults.
        let d = PrintConfig::default().support.tree_settings;
        assert!((d.branch_diameter - 5.0).abs() < 1e-9 && (d.branch_diameter_organic - 2.0).abs() < 1e-9);
        assert!((d.tip_diameter - 0.8).abs() < 1e-9 && (d.brim_width - 3.0).abs() < 1e-9);
        assert!(PrintConfig::from_json(br#"{"support_style":"forest"}"#).is_err());
        // Orca writes `organic`; the older `tree_organic` still reads.
        for v in ["organic", "tree_organic"] {
            let c = PrintConfig::from_json(format!(r#"{{"support_style":"{v}"}}"#).as_bytes()).unwrap();
            assert_eq!(c.support.style, SupportStyle::TreeOrganic);
        }
        assert!(PrintConfig::from_json(br#"{"tree_support_branch_angle":120}"#).is_err());
    }

    #[test]
    fn support_gaps_follow_the_layer_height_unless_given() {
        let gaps = |j: &[u8]| {
            let c = PrintConfig::from_json(j).unwrap();
            (c.support.top_z_distance, c.support.bottom_z_distance)
        };
        assert_eq!(gaps(br#"{"layer_height":0.08}"#), (0.08, 0.08));
        assert_eq!(gaps(br#"{"layer_height":0.28}"#), (0.2, 0.2));
        assert_eq!(
            gaps(br#"{"layer_height":0.12,"support_top_z_distance":"auto","support_bottom_z_distance":0.3}"#),
            (0.12, 0.3)
        );
        assert_eq!(
            gaps(br#"{"layer_height":0.08,"support_top_z_distance":0.2}"#),
            (0.2, 0.08)
        );
        let mut c = PrintConfig::from_json(br#"{"layer_height":0.08}"#).unwrap();
        c.apply_value(&serde_json::json!({"layer_height": 0.16})).unwrap();
        assert_eq!(
            (c.support.top_z_distance, c.support.bottom_z_distance),
            (0.16, 0.16)
        );
    }

    #[test]
    fn support_gaps_survive_partial_settings_updates() {
        let mut c = PrintConfig::from_value(&serde_json::json!({
            "layer_height": 0.12,
            "support_top_z_distance": 0.1,
            "support_bottom_z_distance": 0.3,
        }))
        .unwrap();
        c.apply_value(&serde_json::json!({"outer_wall_speed": 80}))
            .unwrap();
        assert_eq!(
            (c.support.top_z_distance, c.support.bottom_z_distance),
            (0.1, 0.3)
        );
        c.apply_value(&serde_json::json!({"layer_height": 0.08})).unwrap();
        assert_eq!(
            (c.support.top_z_distance, c.support.bottom_z_distance),
            (0.1, 0.3)
        );
        c.apply_value(&serde_json::json!({"support_top_z_distance": "auto"}))
            .unwrap();
        c.apply_value(&serde_json::json!({"layer_height": 0.16})).unwrap();
        assert_eq!(
            (c.support.top_z_distance, c.support.bottom_z_distance),
            (0.16, 0.3)
        );
    }

    #[test]
    fn support_gaps_survive_variant_refresh() {
        let mut c = PrintConfig::from_value(&serde_json::json!({
            "print_extruder_id": ["1", "1"],
            "print_extruder_variant": ["Direct Drive Standard", "Direct Drive High Flow"],
            "outer_wall_speed": [80, 120],
            "enable_support": true,
            "support_top_z_distance": 0.1,
            "support_bottom_z_distance": 0.3,
        }))
        .unwrap();
        let before = c.support.clone();
        c.refresh_variants().unwrap();
        assert_eq!(c.support, before);
    }

    #[test]
    fn rejects_out_of_range() {
        assert!(PrintConfig::from_json(br#"{"layer_height":5}"#).is_err());
    }

    #[test]
    fn the_volumetric_limit_carries_the_flow_multipliers_of_the_extrusion() {
        use crate::output::Feature as F;
        let c = |v: Value| PrintConfig::from_value(&v).unwrap_or_default();
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        let other = c(
            serde_json::json!({ "filament_flow_ratio": ["0.9", "1.05"], "print_flow_ratio": "0.95",
            "set_other_flow_ratios": "1", "sparse_infill_flow_ratio": "0.8", "first_layer_flow_ratio": "0.9" }),
        );
        let f = other.cap_flow(false);
        assert!(near(f.ratio(1, F::OuterWall), 0.9 * 0.95));
        assert!(near(f.ratio(2, F::SparseInfill), 1.05 * 0.95 * 0.8));
        assert!(near(f.ratio(2, F::PrimeTower), 1.0));
        assert!(near(
            other.cap_flow(true).ratio(1, F::SparseInfill),
            0.9 * 0.95 * 0.8 * 0.9
        ));
        // A Bambu Lab printer: the print flow ratio alone.
        let bambu = c(
            serde_json::json!({ "printer_model": "Bambu Lab A1", "filament_flow_ratio": ["0.9"], "print_flow_ratio": "0.95",
            "top_solid_infill_flow_ratio": "0.8" }),
        );
        let f = bambu.cap_flow(true);
        assert!(near(f.ratio(1, F::OuterWall), 0.95));
        assert!(near(f.ratio(1, F::TopSurface), 0.95));
        assert!(near(f.ratio(1, F::PrimeTower), 1.0));
        // Nothing set: 1, so nothing moves.
        assert!(near(
            PrintConfig::default().cap_flow(false).ratio(1, F::InnerWall),
            1.0
        ));
    }

    #[test]
    fn a_bambu_lab_first_layer_takes_the_initial_layer_flow_ratio() {
        use crate::output::Feature as F;
        let c = |v: Value| PrintConfig::from_value(&v).unwrap_or_default();
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        let bambu = c(
            serde_json::json!({ "printer_model": "Bambu Lab P1S", "print_flow_ratio": "0.95",
            "top_solid_infill_flow_ratio": "0.8", "initial_layer_flow_ratio": "0.9",
            "set_other_flow_ratios": "1", "first_layer_flow_ratio": "0.7" }),
        );
        // Every first-layer feature but the top surface, brim and skirt included; first_layer_flow_ratio is not read.
        for f in [
            F::OuterWall,
            F::BottomSurface,
            F::Brim,
            F::Skirt,
            F::Support,
            F::Ironing,
        ] {
            assert!(near(bambu.role_flow_ratio(f, true), 0.95 * 0.9), "{f:?}");
            assert!(near(bambu.role_flow_ratio(f, false), 0.95), "{f:?}");
        }
        assert!(near(bambu.role_flow_ratio(F::TopSurface, true), 0.95 * 0.8));
        // The volumetric limit holds on the scaled flow, the filament's flow ratio left out.
        let f = bambu.cap_flow(true);
        assert!(near(f.ratio(1, F::OuterWall), 0.95 * 0.9));
        assert!(near(f.ratio(1, F::TopSurface), 0.95));
        assert!(near(f.ratio(1, F::PrimeTower), 1.0));
        assert!(near(bambu.cap_flow(false).ratio(1, F::OuterWall), 0.95));
        // On a raft the first layer is the raft's: an object's own first layer keeps the plain limit.
        let raft = c(
            serde_json::json!({ "printer_model": "Bambu Lab P1S", "initial_layer_flow_ratio": "0.9", "raft_layers": "2" }),
        );
        assert!(near(raft.cap_flow(true).ratio(1, F::OuterWall), 1.0));
        assert!(near(raft.role_flow_ratio(F::Support, true), 0.9));
        assert!(near(bambu.initial_layer_flow_ratio(), 0.9));
        // Another printer: initial_layer_flow_ratio is no first-layer ratio there.
        let other = c(serde_json::json!({ "initial_layer_flow_ratio": "0.9" }));
        assert!(near(other.role_flow_ratio(F::OuterWall, true), 1.0));
        assert!(near(other.initial_layer_flow_ratio(), 1.0));
    }

    #[test]
    fn on_other_printers_the_initial_layer_flow_ratio_is_the_bottom_surface_ratio() {
        use crate::output::Feature as F;
        let c = |v: Value| PrintConfig::from_value(&v).unwrap_or_default();
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        // On every layer, in place of bottom_solid_infill_flow_ratio, and on nothing else.
        let other = c(
            serde_json::json!({ "initial_layer_flow_ratio": "0.9", "bottom_solid_infill_flow_ratio": "0.8" }),
        );
        for first in [true, false] {
            assert!(near(other.role_flow_ratio(F::BottomSurface, first), 0.9));
            assert!(near(other.role_flow_ratio(F::OuterWall, first), 1.0));
            assert!(near(other.role_flow_ratio(F::TopSurface, first), 1.0));
            assert!(near(other.cap_flow(first).ratio(1, F::BottomSurface), 0.9));
        }
        let unset = c(serde_json::json!({ "bottom_solid_infill_flow_ratio": "0.8" }));
        assert!(near(unset.role_flow_ratio(F::BottomSurface, false), 0.8));
        // A Bambu Lab printer keeps its bottom surface ratio above the first layer.
        let bambu = c(
            serde_json::json!({ "printer_model": "Bambu Lab A1", "initial_layer_flow_ratio": "0.9",
            "bottom_solid_infill_flow_ratio": "0.8" }),
        );
        assert!(near(bambu.role_flow_ratio(F::BottomSurface, false), 0.8));
        assert!(near(bambu.role_flow_ratio(F::BottomSurface, true), 0.8 * 0.9));
    }
}
