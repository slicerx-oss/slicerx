// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! What a prepared session ([`crate::api::Prepared`]) depends on: a host keeps one and slices with it again while
//! [`session_key`] stays the same.

use crate::api::SliceRequest;
use serde_json::Value;

/// Settings a prepared session never reads: the settings schema's G-code and preview settings (`invalidates`
/// `gcode` or `preview` in `packages/settings/schema.json`) of a type the session cache test sweeps (numbers, flags,
/// choices, G-code text), each checked to give the same bytes on a kept session as on a fresh one
/// (`tests/session_cache.rs`). Not here: the support settings a session is built with (`SupportConfig`, which a
/// session refuses to change), the filament of each surface, the prime tower's purge and blocks (each filament's prime
/// volume and adhesion category) and the narrow internal solid rule, which the session's plans read though the schema
/// files them under G-code, and settings of other types (names, lists of points, free text), which key a new session.
/// A setting that shapes a path (walls, gap fill, infill, bridges, brims, the prime tower) or that building a session
/// reads (the filament map, extruder variants, the collision model) is no G-code setting, and the schema files it
/// under the stage it changes; `tests/session_geometry_keys.rs` holds the ones that were listed here before.
pub const SESSION_FREE_KEYS: &[&str] = &[
    "accel_to_decel_enable",
    "accel_to_decel_factor",
    "activate_air_filtration",
    "activate_air_filtration_during_print",
    "activate_air_filtration_on_completion",
    "activate_chamber_temp_control",
    "adaptive_bed_mesh_margin",
    "adaptive_pressure_advance",
    "adaptive_pressure_advance_bridges",
    "adaptive_pressure_advance_overhangs",
    "additional_cooling_fan_speed",
    "additional_fan_full_speed_layer",
    "auxiliary_fan",
    "bbl_use_printhost",
    "bed_temperature_formula",
    "before_layer_change_gcode",
    "bottom_solid_infill_flow_ratio",
    "bottom_surface_fill_order",
    "bridge_acceleration",
    "bridge_speed",
    "brim_flow_ratio",
    "calib_flowrate_topinfill_special_order",
    "center_of_surface_pattern",
    "chamber_minimal_temperature",
    "chamber_temperature",
    "change_extrusion_role_gcode",
    "change_filament_gcode",
    "close_additional_fan_first_x_layers",
    "close_fan_the_first_x_layers",
    "complete_print_exhaust_fan_speed",
    "cool_plate_temp",
    "cool_plate_temp_initial_layer",
    "cooling_filter_enabled",
    "cooling_tube_length",
    "cooling_tube_retraction",
    "creality_flush_time",
    "default_acceleration",
    "default_jerk",
    "default_junction_deviation",
    "default_nozzle_volume_type",
    "deretract_speed_extruder_change",
    "deretraction_speed",
    "detraction_speed",
    "disable_m73",
    "dont_slow_down_outer_wall",
    "during_print_exhaust_fan_speed",
    "emit_machine_limits_to_gcode",
    "enable_long_retraction_when_cut",
    "enable_mixed_color_sublayer",
    "enable_overhang_speed",
    "enable_power_loss_recovery",
    "enable_pre_heating",
    "enable_pressure_advance",
    "eng_plate_temp",
    "eng_plate_temp_initial_layer",
    "exclude_object",
    "extra_loading_move",
    "extruder_height_gap",
    "extruder_start_gcode",
    "extrusion_rate_smoothing_external_perimeter_only",
    "fan_cooling_layer_time",
    "fan_direction",
    "fan_kickstart",
    "fan_max_speed",
    "fan_min_speed",
    "fan_speedup_overhangs",
    "fan_speedup_time",
    "farthest_point_timelapse",
    "filament_adaptive_volumetric_speed",
    "filament_cooling_before_tower",
    "filament_cooling_final_speed",
    "filament_cooling_initial_speed",
    "filament_cooling_moves",
    "filament_cost",
    "filament_density",
    "filament_deretraction_speed",
    "filament_dev_ams_drying_heat_distortion_temperature",
    "filament_dev_ams_drying_temperature",
    "filament_dev_ams_drying_time",
    "filament_dev_chamber_drying_bed_temperature",
    "filament_dev_chamber_drying_time",
    "filament_dev_drying_cooling_temperature",
    "filament_dev_drying_softening_temperature",
    "filament_extruder_compatibility",
    "filament_flow_ratio",
    "filament_flush_temp",
    "filament_flush_temp_fast",
    "filament_flush_volumetric_speed",
    "filament_ironing_flow",
    "filament_ironing_inset",
    "filament_ironing_spacing",
    "filament_ironing_speed",
    "filament_is_support",
    "filament_loading_speed",
    "filament_loading_speed_start",
    "filament_long_retractions_when_cut",
    "filament_max_volumetric_speed",
    "filament_multitool_ramming_flow",
    "filament_pre_cooling_temperature",
    "filament_pre_cooling_temperature_nc",
    "filament_preheat_temperature_delta",
    "filament_printable",
    "filament_ramming_travel_time",
    "filament_ramming_travel_time_nc",
    "filament_ramming_volumetric_speed",
    "filament_ramming_volumetric_speed_nc",
    "filament_retract_after_wipe",
    "filament_retract_before_wipe",
    "filament_retract_length_nc",
    "filament_retract_length_toolchange",
    "filament_retract_lift_above",
    "filament_retract_lift_below",
    "filament_retract_lift_enforce",
    "filament_retract_restart_extra",
    "filament_retract_restart_extra_toolchange",
    "filament_retract_when_changing_layer",
    "filament_retraction_distances_when_cut",
    "filament_retraction_length",
    "filament_retraction_minimum_travel",
    "filament_retraction_speed",
    "filament_soluble",
    "filament_stamping_distance",
    "filament_stamping_loading_speed",
    "filament_toolchange_delay",
    "filament_tower_interface_pre_extrusion_dist",
    "filament_tower_interface_pre_extrusion_length",
    "filament_tower_interface_print_temp",
    "filament_tower_interface_purge_volume",
    "filament_tower_ironing_area",
    "filament_unloading_speed",
    "filament_unloading_speed_start",
    "filament_wipe",
    "filament_wipe_distance",
    "filament_z_hop",
    "filament_z_hop_types",
    "file_start_gcode",
    "first_layer_flow_ratio",
    "first_x_layer_fan_speed",
    "full_fan_speed_layer",
    "gap_fill_flow_ratio",
    "gap_infill_speed",
    "gcode_add_line_number",
    "gcode_comments",
    "gcode_label_objects",
    "gcode_skip_config_block",
    "grab_length",
    "group_algo_with_time",
    "high_current_on_filament_swap",
    "host_type",
    "hot_plate_temp",
    "hot_plate_temp_initial_layer",
    "hotend_cooling_rate",
    "hotend_heating_rate",
    "idle_temperature",
    "infill_jerk",
    "initial_layer_acceleration",
    "initial_layer_fan_speed",
    "initial_layer_infill_speed",
    "initial_layer_jerk",
    "initial_layer_speed",
    "initial_layer_travel_acceleration",
    "initial_layer_travel_jerk",
    "initial_layer_travel_speed",
    "inner_wall_acceleration",
    "inner_wall_flow_ratio",
    "inner_wall_jerk",
    "inner_wall_speed",
    "input_shaping_damp_x",
    "input_shaping_damp_y",
    "input_shaping_emit",
    "input_shaping_freq_x",
    "input_shaping_freq_y",
    "input_shaping_type",
    "internal_bridge_fan_speed",
    "internal_bridge_flow",
    "internal_bridge_speed",
    "internal_solid_infill_acceleration",
    "internal_solid_infill_flow_ratio",
    "internal_solid_infill_speed",
    "ironing_fan_speed",
    "ironing_flow",
    "ironing_speed",
    "is_support_multi_box",
    "layer_change_gcode",
    "long_retractions_when_cut",
    "long_retractions_when_ec",
    "machine_LED_light_exist",
    "machine_bed_mass_Y",
    "machine_end_gcode",
    "machine_hotend_change_time",
    "machine_load_filament_time",
    "machine_max_acceleration_e",
    "machine_max_acceleration_extruding",
    "machine_max_acceleration_retracting",
    "machine_max_acceleration_travel",
    "machine_max_acceleration_x",
    "machine_max_acceleration_y",
    "machine_max_acceleration_z",
    "machine_max_force_Y",
    "machine_max_jerk_e",
    "machine_max_jerk_x",
    "machine_max_jerk_y",
    "machine_max_jerk_z",
    "machine_max_junction_deviation",
    "machine_max_printed_mass",
    "machine_max_speed_e",
    "machine_max_speed_x",
    "machine_max_speed_y",
    "machine_max_speed_z",
    "machine_min_extruding_rate",
    "machine_min_travel_rate",
    "machine_pause_gcode",
    "machine_platform_motion_enable",
    "machine_prepare_compensation_time",
    "machine_ptc_exist",
    "machine_start_gcode",
    "machine_switch_extruder_time",
    "machine_tool_change_time",
    "machine_unload_filament_time",
    "manual_filament_change",
    "max_resonance_avoidance_speed",
    "max_travel_detour_distance",
    "max_volumetric_extrusion_rate_slope_segment_length",
    "min_resonance_avoidance_speed",
    "nozzle_flush_dataset",
    "nozzle_hrc",
    "nozzle_temperature",
    "nozzle_temperature_initial_layer",
    "nozzle_temperature_range_high",
    "nozzle_temperature_range_low",
    "nozzle_type",
    "nozzle_volume",
    "ooze_prevention",
    "outer_wall_acceleration",
    "outer_wall_flow_ratio",
    "outer_wall_jerk",
    "outer_wall_speed",
    "overhang_1_4_speed",
    "overhang_2_4_speed",
    "overhang_3_4_speed",
    "overhang_4_4_speed",
    "overhang_fan_speed",
    "overhang_fan_threshold",
    "overhang_flow_ratio",
    "parallel_printheads_count",
    "parking_pos_retraction",
    "part_cooling_fan_min_pwm",
    "pellet_flow_coefficient",
    "pellet_modded_printer",
    "physical_extruder_map",
    "pre_start_fan_time",
    "preferred_orientation",
    "preheat_steps",
    "preheat_time",
    "pressure_advance",
    "print_flow_ratio",
    "print_in_clockwise",
    "printer_technology",
    "printhost_authorization_type",
    "printhost_ssl_ignore_revoke",
    "printing_by_object_gcode",
    "process_change_extrusion_role_gcode",
    "reduce_fan_stop_start_freq",
    "remaining_times",
    "required_nozzle_HRC",
    "resonance_avoidance",
    "retract_after_wipe",
    "retract_before_wipe",
    "retract_length_toolchange",
    "retract_lift_above",
    "retract_lift_below",
    "retract_lift_enforce",
    "retract_lift_toolchange",
    "retract_restart_extra",
    "retract_restart_extra_toolchange",
    "retract_speed_toolchange",
    "retract_when_changing_layer",
    "retraction_distances_when_cut",
    "retraction_distances_when_ec",
    "retraction_length",
    "retraction_minimum_travel",
    "retraction_speed",
    "role_based_wipe_speed",
    "scan_first_layer",
    "scarf_joint_flow_ratio",
    "scarf_joint_speed",
    "separated_infills",
    "set_other_flow_ratios",
    "silent_mode",
    "skirt_speed",
    "slow_down_for_layer_cooling",
    "slow_down_layer_time",
    "slow_down_layers",
    "slow_down_min_speed",
    "small_area_infill_flow_compensation",
    "small_perimeter_speed",
    "small_perimeter_threshold",
    "small_support_perimeter_speed",
    "small_support_perimeter_threshold",
    "sparse_infill_acceleration",
    "sparse_infill_flow_ratio",
    "sparse_infill_speed",
    "spiral_finishing_flow_ratio",
    "spiral_starting_flow_ratio",
    "standby_temperature_delta",
    "supertack_plate_temp",
    "supertack_plate_temp_initial_layer",
    "support_flow_ratio",
    "support_interface_flow_ratio",
    "support_material_interface_fan_speed",
    "support_multi_filament",
    "symmetric_infill_y_axis",
    "temperature_vitrification",
    "template_custom_gcode",
    "textured_cool_plate_temp",
    "textured_cool_plate_temp_initial_layer",
    "textured_plate_temp",
    "textured_plate_temp_initial_layer",
    "thumbnails_format",
    "time_cost",
    "time_lapse_gcode",
    "tool_change_on_wipe_tower",
    "toolchange_cyclic_first_layer",
    "toolchange_ordering",
    "toolchange_temperature_drop",
    "top_solid_infill_flow_ratio",
    "top_surface_acceleration",
    "top_surface_fill_order",
    "top_surface_jerk",
    "top_surface_speed",
    "travel_acceleration",
    "travel_jerk",
    "travel_speed",
    "unsupported_wall_last",
    "use_3mf",
    "use_firmware_retraction",
    "use_relative_e_distances",
    "wait_for_temp_on_wipe_tower",
    "wipe",
    "wipe_before_external_loop",
    "wipe_distance",
    "wipe_inward",
    "wipe_inward_distance",
    "wipe_on_loops",
    "wipe_speed",
    "wipe_tower_max_purge_speed",
    "wiping_volumes_extruders",
    "wrapping_detection_gcode",
    "wrapping_detection_layers",
    "z_hop",
    "z_hop_types",
    "z_offset",
    "zaa_dont_alternate_fill_direction",
    "zaa_enabled",
    "zaa_min_z",
    "zaa_minimize_perimeter_height",
];

/// The settings the shell stages' per-layer results (`shells::Cache`: a layer's walls, bridge facts and bridges, and
/// the shell walks, slits and region walls they are worked out from) are not keyed on. On a kept session only
/// [`SESSION_FREE_KEYS`] change, and none of those stages reads one of them: the speeds, temperatures, fans,
/// retraction and the other G-code and preview settings are read where paths and G-code are written. So a session
/// given another value of one finds every entry it worked out before. `tests/session_cache.rs` checks that a kept
/// session with each of these changed slices as a session that never saw the old value.
pub const SHELL_FREE_KEYS: &[&str] = SESSION_FREE_KEYS;

/// True for a setting the shell stages' per-layer results are not keyed on ([`SHELL_FREE_KEYS`]).
pub(crate) fn shell_free(key: &str) -> bool {
    use crate::par::Init as _;
    static KEYS: std::sync::OnceLock<std::collections::HashSet<&'static str>> = std::sync::OnceLock::new();
    KEYS.once(|| SHELL_FREE_KEYS.iter().copied().collect())
        .contains(key)
}

/// Request options a session never reads: they shape the output only.
const FREE_OPTIONS: &[&str] = &[
    "shards",
    "emitGcode",
    "emitPreview",
    "nowUnix",
    "nowOffsetMinutes",
    "thumbnail",
    "plateName",
    "plateNumber",
    "modelName",
    "layerGcode",
    "plates",
];

/// The key of the session `req` prepares: its plate with each mesh named by its content hash (`mesh_hash`, None
/// when a mesh is unknown), its settings without [`SESSION_FREE_KEYS`], the purge line of its start G-code (the
/// prime tower is placed clear of it when the session is built) and its options without the output-only ones. Two
/// requests with the same key slice to the same bytes on one session. Paint is in the mesh hash as its paint texts
/// ([`crate::Mesh::content_hash`]).
pub fn session_key(req: &SliceRequest, mesh_hash: &dyn Fn(&str) -> Option<u64>) -> Option<u64> {
    let mut plate = serde_json::to_value(&req.plate).ok()?;
    named_by_hash(&mut plate, mesh_hash)?;
    let start = req.config.get("machine_start_gcode").and_then(Value::as_str);
    let purge = start.and_then(crate::tower::purge_line);
    let mut config = req.config.clone();
    if let Some(map) = config.as_object_mut() {
        for k in SESSION_FREE_KEYS {
            map.remove(*k);
        }
    }
    let mut options = serde_json::to_value(&req.options).ok()?;
    if let Some(map) = options.as_object_mut() {
        for k in FREE_OPTIONS {
            map.remove(*k);
        }
    }
    let text = serde_json::to_vec(&serde_json::json!([plate, config, purge, options])).ok()?;
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    Some(h)
}

/// Every `mesh` reference in the plate (objects, their volumes) replaced by that mesh's content hash.
fn named_by_hash(v: &mut Value, mesh_hash: &dyn Fn(&str) -> Option<u64>) -> Option<()> {
    match v {
        Value::Object(map) => {
            for (k, child) in map.iter_mut() {
                if k == "mesh" {
                    let id = match child {
                        Value::String(s) => s.clone(),
                        Value::Number(n) => n.to_string(),
                        _ => continue,
                    };
                    *child = Value::String(format!("{:016x}", mesh_hash(&id)?));
                } else {
                    named_by_hash(child, mesh_hash)?;
                }
            }
        }
        Value::Array(items) => {
            for child in items {
                named_by_hash(child, mesh_hash)?;
            }
        }
        _ => {}
    }
    Some(())
}
