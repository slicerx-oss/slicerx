// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
mod common;

use common::{load_profile, read_json, vendors};
use serde_json::json;
use sx_settings::{EasySettings, Error, PrintConfig, Section, Value, apply_easy, export_orca, import_orca};

fn get_json(c: &PrintConfig, k: &str) -> serde_json::Value {
    c.to_json()[k].clone()
}

#[test]
fn process_profile_with_an_inherits_chain() {
    let r = load_profile("demo", "0.20mm Standard @Demo");
    assert_eq!(
        r.chain,
        [
            "0.20mm Standard @Demo",
            "fdm_demo_process_single_0.20",
            "fdm_demo_process_single_common",
            "fdm_demo_process_common"
        ]
    );
    assert_eq!(r.section, Section::Process);
    assert!(r.unknown_keys.is_empty(), "{:?}", r.unknown_keys);
    assert!(r.invalid_keys.is_empty(), "{:?}", r.invalid_keys);
    assert_eq!(r.ignored_keys, ["enable_height_slowdown"]);
    assert_eq!(get_json(&r.config, "layer_height"), json!(0.2));
    assert_eq!(get_json(&r.config, "wall_loops"), json!(2));
    assert_eq!(get_json(&r.config, "sparse_infill_density"), json!(15));
    assert_eq!(get_json(&r.config, "enable_support"), json!(false));
    assert_eq!(get_json(&r.config, "line_width"), json!("0.42"));
    assert_eq!(get_json(&r.config, "outer_wall_speed"), json!([200, 350]));
}

#[test]
fn child_overrides_parent() {
    let all = vendors();
    let by_name = all.get("demo").unwrap();
    let load = |n: &str| {
        by_name
            .get(n)
            .map(|rel| read_json(&format!("fixtures/profiles/{rel}")))
    };
    let parent = load("fdm_demo_process_single_0.20").unwrap();
    let alone = import_orca(&parent, &|n| load(n)).unwrap();
    assert_eq!(get_json(&alone.config, "outer_wall_speed"), json!([60, 60]));
    assert_eq!(
        get_json(
            &load_profile("demo", "0.20mm Standard @Demo").config,
            "outer_wall_speed"
        ),
        json!([200, 350])
    );
}

#[test]
fn printer_profile_geometry_lists_and_comma_strings() {
    let v = load_profile("demo", "Demo Printer 0.4 nozzle");
    assert_eq!(v.section, Section::Printer);
    assert_eq!(v.chain.len(), 3);
    assert!(v.unknown_keys.is_empty() && v.invalid_keys.is_empty());
    assert_eq!(
        get_json(&v.config, "printable_area"),
        json!([[0, 0], [256, 0], [256, 256], [0, 256]])
    );
    assert_eq!(get_json(&v.config, "printable_height"), json!(250));
    assert_eq!(get_json(&v.config, "nozzle_diameter"), json!([0.4]));
    assert_eq!(get_json(&v.config, "machine_min_travel_rate"), json!([0, 0]));
}

#[test]
fn nil_entries_are_left_out() {
    let r = load_profile("demo", "Demo PLA");
    assert!(r.nil_keys.contains(&"filament_retraction_length".to_owned()));
    assert!(!r.config.contains("filament_retraction_length"));
    assert_eq!(get_json(&r.config, "nozzle_temperature"), json!([220, 220]));
}

#[test]
fn every_fixture_profile_imports_cleanly() {
    let all = vendors();
    let mut names: Vec<&String> = all.keys().collect();
    names.sort();
    assert_eq!(names, ["demo"]);
    let mut count = 0;
    for (vendor, by_name) in &all {
        let load = |n: &str| {
            by_name
                .get(n)
                .map(|rel| read_json(&format!("fixtures/profiles/{rel}")))
        };
        for name in by_name.keys() {
            let r = import_orca(&load(name).unwrap(), &|n| load(n)).unwrap();
            assert!(r.unknown_keys.is_empty(), "{vendor}/{name}: {:?}", r.unknown_keys);
            assert!(r.invalid_keys.is_empty(), "{vendor}/{name}: {:?}", r.invalid_keys);
            count += 1;
        }
    }
    assert_eq!(count, 14);
}

#[test]
fn errors() {
    let a = json!({"name": "a", "inherits": "b"});
    let b = json!({"name": "b", "inherits": "a"});
    let cyc = import_orca(&a, &|n| Some(if n == "b" { b.clone() } else { a.clone() }));
    assert!(matches!(cyc, Err(Error::Cycle(_))));
    let missing = import_orca(&json!({"name": "x", "inherits": "nope"}), &|_| None);
    assert!(matches!(missing, Err(Error::MissingParent { ref parent, .. }) if parent == "nope"));
    assert_eq!(import_orca(&json!([]), &|_| None), Err(Error::NotObject));
    assert_eq!(import_orca(&json!("x"), &|_| None), Err(Error::NotObject));
}

#[test]
fn legacy_keys_and_values() {
    let r = import_orca(
        &json!({"name": "old", "type": "process", "enable_wipe_tower": "1", "support_type": "tree", "wall_infill_order": "outer wall/inner wall/infill"}),
        &|_| None,
    )
    .unwrap();
    assert_eq!(r.config.get("enable_prime_tower"), Some(&Value::Bool(true)));
    assert_eq!(
        r.config.get("support_type"),
        Some(&Value::Str("tree(manual)".into()))
    );
    assert_eq!(
        r.config.get("wall_sequence"),
        Some(&Value::Str("outer wall/inner wall".into()))
    );
    assert!(r.unknown_keys.is_empty());
}

/// The printer maker's `ensure_vertical_shell_thickness` values: `enabled` is our `ensure_all`, and `disabled` stays
/// `disabled`, which the engine reads as shells under and over flat surfaces without the band along a leaning wall.
#[test]
fn ensure_vertical_shell_thickness_values() {
    for (from, to) in [("enabled", "ensure_all"), ("disabled", "disabled")] {
        let r = import_orca(
            &json!({"name": "p", "type": "process", "ensure_vertical_shell_thickness": from}),
            &|_| None,
        )
        .unwrap();
        assert_eq!(
            r.config.get("ensure_vertical_shell_thickness"),
            Some(&Value::Str(to.into())),
            "{from}"
        );
        assert!(
            r.unknown_keys.is_empty() && r.invalid_keys.is_empty(),
            "{from}: {:?}",
            r.invalid_keys
        );
    }
}

/// Bambu Studio's per-feature filament names: `wall_filament` is both walls, and its numbers are filaments (1 is
/// filament 1, 0 the object's own). `OrcaSlicer`'s older and `PrusaSlicer`'s names keep 1 as the object's own.
#[test]
fn feature_filament_names() {
    let r = |v: serde_json::Value| {
        let mut p = json!({"name": "p", "type": "process"});
        p.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
        import_orca(&p, &|_| None).unwrap().config
    };
    let c = r(json!({"wall_filament": "2", "sparse_infill_filament": "1", "solid_infill_filament": "0"}));
    assert_eq!(get_json(&c, "outer_wall_filament_id"), json!(2));
    assert_eq!(get_json(&c, "inner_wall_filament_id"), json!(2));
    assert_eq!(get_json(&c, "sparse_infill_filament_id"), json!(1));
    assert_eq!(get_json(&c, "internal_solid_filament_id"), json!(0));
    let c = r(json!({"infill_extruder": "1", "perimeter_extruder": "1", "solid_infill_extruder": "3"}));
    assert_eq!(get_json(&c, "sparse_infill_filament_id"), json!(0));
    assert_eq!(get_json(&c, "outer_wall_filament_id"), json!(0));
    assert_eq!(get_json(&c, "internal_solid_filament_id"), json!(3));
    // our own name in the same file wins
    let c = r(
        json!({"wall_filament": "2", "inner_wall_filament_id": "3", "sparse_infill_filament": "2", "sparse_infill_filament_id": "1"}),
    );
    assert_eq!(get_json(&c, "outer_wall_filament_id"), json!(2));
    assert_eq!(get_json(&c, "inner_wall_filament_id"), json!(3));
    assert_eq!(get_json(&c, "sparse_infill_filament_id"), json!(1));
}

#[test]
fn bambu_infill_retraction_mode() {
    let read = |extra: serde_json::Value| {
        let mut p = json!({"name": "p", "type": "process"});
        if let (Some(o), Some(e)) = (p.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        let r = import_orca(&p, &|_| None).unwrap();
        (r.config.get("reduce_infill_retraction").cloned(), r.ignored_keys)
    };
    let on = Some(Value::Bool(true));
    let off = Some(Value::Bool(false));
    // Auto skips the retraction for low stickiness filaments; "None" (untested) counts as low.
    let (v, ignored) = read(
        json!({"reduce_infill_retraction_mode": "Auto", "filament_metal_stickiness": ["None", "Low", "None", "None"]}),
    );
    assert_eq!(v, on);
    assert!(!ignored.iter().any(|k| k.starts_with("reduce_infill_retraction")));
    assert_eq!(read(json!({"reduce_infill_retraction_mode": "Auto"})).0, on);
    // A medium or high stickiness filament (PETG) keeps the retraction on Auto.
    assert_eq!(
        read(json!({"reduce_infill_retraction_mode": "Auto", "filament_metal_stickiness": ["Low", "High"]}))
            .0,
        off
    );
    assert_eq!(
        read(json!({"reduce_infill_retraction_mode": "Auto", "filament_metal_stickiness": "Medium"})).0,
        off
    );
    assert_eq!(
        read(json!({"reduce_infill_retraction_mode": "Enabled", "filament_metal_stickiness": ["High"]})).0,
        on
    );
    assert_eq!(read(json!({"reduce_infill_retraction_mode": "Disabled"})).0, off);
    // The mode wins over the old switch when a file has both.
    assert_eq!(
        read(json!({"reduce_infill_retraction_mode": "Disabled", "reduce_infill_retraction": "1"})).0,
        off
    );
    // The old switch alone reads as before, and a mode of another name leaves it alone.
    assert_eq!(read(json!({"reduce_infill_retraction": "1"})).0, on);
    assert_eq!(read(json!({"reduce_infill_retraction": "0"})).0, off);
    assert_eq!(
        read(json!({"reduce_infill_retraction_mode": "Sometimes", "reduce_infill_retraction": "1"})).0,
        on
    );
    assert_eq!(read(json!({})).0, None);
}

#[test]
fn bambu_top_one_wall_type() {
    let read = |extra: serde_json::Value| {
        let mut p = json!({"name": "p", "type": "process"});
        if let (Some(o), Some(e)) = (p.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        let r = import_orca(&p, &|_| None).unwrap();
        (r.config.get("only_one_wall_top").cloned(), r.unknown_keys)
    };
    let on = Some(Value::Bool(true));
    let off = Some(Value::Bool(false));
    // All top and topmost give one wall, not apply keeps every wall, whatever only_one_wall_top says.
    let (v, unknown) = read(json!({"top_one_wall_type": "all top", "only_one_wall_top": "0"}));
    assert_eq!(v, on);
    assert!(unknown.is_empty(), "{unknown:?}");
    assert_eq!(
        read(json!({"top_one_wall_type": "topmost", "only_one_wall_top": "0"})).0,
        on
    );
    assert_eq!(
        read(json!({"top_one_wall_type": ["not apply"], "only_one_wall_top": "1"})).0,
        off
    );
    assert_eq!(read(json!({"top_one_wall_type": "not apply"})).0, off);
    // The switch alone reads as before, and a type of another name leaves it alone.
    assert_eq!(read(json!({"only_one_wall_top": "1"})).0, on);
    assert_eq!(read(json!({"only_one_wall_top": "0"})).0, off);
    let (v, unknown) = read(json!({"top_one_wall_type": "sometimes", "only_one_wall_top": "1"}));
    assert_eq!(v, on);
    assert_eq!(unknown, ["top_one_wall_type"]);
    assert_eq!(read(json!({})).0, None);
}

#[test]
fn bambu_prime_tower_rib_wall() {
    // Bambu Studio's switch for the prime tower's rib wall is our wall type: 1 the rib wall, 0 the plain one.
    let read = |extra: serde_json::Value| {
        let mut p = json!({"name": "p", "type": "process"});
        if let (Some(o), Some(e)) = (p.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        let r = import_orca(&p, &|_| None).unwrap();
        assert!(r.unknown_keys.is_empty(), "{:?}", r.unknown_keys);
        assert!(r.invalid_keys.is_empty(), "{:?}", r.invalid_keys);
        get_json(&r.config, "wipe_tower_wall_type")
    };
    assert_eq!(read(json!({"prime_tower_rib_wall": "1"})), json!("rib"));
    assert_eq!(read(json!({"prime_tower_rib_wall": "0"})), json!("rectangle"));
    assert_eq!(read(json!({"prime_tower_rib_wall": "true"})), json!("rib"));
    assert_eq!(read(json!({"prime_tower_rib_wall": "false"})), json!("rectangle"));
    // The file's own wall type wins when it has both.
    assert_eq!(
        read(json!({"prime_tower_rib_wall": "1", "wipe_tower_wall_type": "rectangle"})),
        json!("rectangle")
    );
    assert_eq!(
        read(json!({"prime_tower_rib_wall": "0", "wipe_tower_wall_type": "rib"})),
        json!("rib")
    );
    // A profile without either sets no wall type.
    assert_eq!(read(json!({})), serde_json::Value::Null);
}

#[test]
fn bambu_auto_sentinels() {
    // Bambu Studio writes -1 for auto: its raft first layer grows 2 mm, and its auto wall count is Orca's 0.
    let r = import_orca(
        &json!({"name": "bambu", "type": "process", "raft_first_layer_expansion": "-1", "tree_support_wall_count": "-1", "support_interface_bottom_layers": "-1"}),
        &|_| None,
    )
    .unwrap();
    assert_eq!(
        get_json(&r.config, "raft_first_layer_expansion").as_f64(),
        Some(2.0)
    );
    assert_eq!(get_json(&r.config, "tree_support_wall_count"), json!(0));
    assert_eq!(get_json(&r.config, "support_interface_bottom_layers"), json!(-1));
    assert!(r.invalid_keys.is_empty());
}

#[test]
fn unknown_and_bad_values_are_reported_not_guessed() {
    let r = import_orca(&json!({"name": "p", "type": "process", "made_up_key": "1", "layer_height": "thick", "wall_loops": "3"}), &|_| None).unwrap();
    assert_eq!(r.unknown_keys, ["made_up_key"]);
    assert_eq!(r.invalid_keys, ["layer_height"]);
    assert_eq!(r.config.get("wall_loops"), Some(&Value::Int(3)));
}

#[test]
fn comma_strings_percents_and_one_entry_lists() {
    let r = import_orca(&json!({"name": "p", "type": "machine", "machine_min_travel_rate": "0,0", "sparse_infill_density": "25%", "layer_height": ["0.16"]}), &|_| None).unwrap();
    assert_eq!(
        r.config.get("machine_min_travel_rate"),
        Some(&Value::Floats(vec![0.0, 0.0]))
    );
    assert_eq!(r.config.get("sparse_infill_density"), Some(&Value::Float(25.0)));
    assert_eq!(r.config.get("layer_height"), Some(&Value::Float(0.16)));
}

#[test]
fn export_round_trips() {
    let r = load_profile("demo", "0.20mm Standard @Demo");
    let json = export_orca(&r.config, "copy", Section::Process, Some(&r.chain[0]));
    assert_eq!(json["layer_height"], "0.2");
    assert_eq!(json["sparse_infill_density"], "15%");
    assert_eq!(json["enable_support"], "0");
    let all = vendors();
    let by_name = all.get("demo").unwrap();
    let again = import_orca(&json, &|n| {
        by_name
            .get(n)
            .map(|rel| read_json(&format!("fixtures/profiles/{rel}")))
    })
    .unwrap();
    assert!(again.unknown_keys.is_empty());
    for (k, v) in r.config.iter() {
        if let Some(w) = again.config.get(k) {
            assert_eq!(v.to_json(), w.to_json(), "{k}");
        }
    }
}

#[test]
fn easy_on_a_merged_real_setup_and_contract_fixture() {
    let cfg = PrintConfig::merged(&[
        &load_profile("demo", "Demo Printer 0.4 nozzle").config,
        &load_profile("demo", "Demo PLA").config,
        &load_profile("demo", "0.20mm Standard @Demo").config,
    ]);
    let out = apply_easy(&EasySettings::default(), &cfg);
    let j = out.to_json();
    assert_eq!(j["layer_height"], json!(0.2));
    assert_eq!(j["wall_loops"], json!(2));
    assert_eq!(j["sparse_infill_density"], json!(15));
    assert_eq!(j["top_shell_layers"], json!(5));
    assert_eq!(j["bottom_shell_layers"], json!(3));
    assert_eq!(j["brim_type"], json!("auto_brim"));
    // Round trip fixture for packages/contracts: a merged X1C setup and the Easy result.
    let dir = common::root().join("../contracts/fixtures");
    if dir.is_dir() {
        let body = json!({"comment": "Written by packages/settings/tests/import.rs. A merged demo setup and its Easy result for the default controls.", "base": cfg.to_json(), "easy": EasySettings::default(), "result": j});
        std::fs::write(
            dir.join("settings-config.json"),
            serde_json::to_string_pretty(&body).unwrap() + "\n",
        )
        .unwrap();
    }
}

/// An object, a part and a height range say `initial_layer_flow_ratio` as the project does: the first layer's own on a
/// Bambu Lab printer, the bottom surface's elsewhere.
#[test]
fn a_projects_printer_reads_its_objects_first_layer_flow() {
    let flow = r#"<metadata key="initial_layer_flow_ratio" value="0.9"/>"#;
    let model = format!(
        r#"<config><object id="8">{flow}<part id="1" subtype="normal_part">{flow}</part></object></config>"#
    );
    let ranges = r#"<objects><object id="1"><range min_z="0" max_z="2"><option opt_key="initial_layer_flow_ratio">0.9</option></range></object></objects>"#;
    for (printer, own, not) in [
        (
            "Bambu Lab A1",
            "initial_layer_flow_ratio",
            "bottom_solid_infill_flow_ratio",
        ),
        (
            "Generic Klipper Printer",
            "bottom_solid_infill_flow_ratio",
            "initial_layer_flow_ratio",
        ),
    ] {
        let p = sx_settings::import_project(&json!({"printer_model": printer}), Some(&model), Some(ranges))
            .expect("imports");
        let object = &p.objects[0];
        for c in [
            &object.overrides,
            &object.parts[0].overrides,
            &p.layer_ranges[0].overrides,
        ] {
            assert_eq!(get_json(c, own), json!(0.9), "{printer}");
            assert!(c.get(not).is_none(), "{printer}");
        }
    }
}

/// Bambu Studio prints a project's own `wall_filament`, `sparse_infill_filament` and `solid_infill_filament` on
/// nothing, so the import leaves them out; an object's own still count.
#[test]
fn a_projects_own_feature_filaments_are_left_unread() {
    let model = r#"<config><object id="1"><metadata key="name" value="box"/><metadata key="wall_filament" value="2"/></object></config>"#;
    let p = sx_settings::import_project(
        &serde_json::json!({"wall_filament": "1", "sparse_infill_filament": "3", "solid_infill_filament": "2"}),
        Some(model),
        None,
    )
    .expect("imports");
    for k in [
        "outer_wall_filament_id",
        "inner_wall_filament_id",
        "sparse_infill_filament_id",
        "internal_solid_filament_id",
    ] {
        assert!(p.config.get(k).is_none(), "{k}");
    }
    assert!(p.extras.is_empty());
    let own = &p.objects[0].overrides;
    assert!(own.get("outer_wall_filament_id").is_some());
    assert!(own.get("inner_wall_filament_id").is_some());
}

#[test]
fn an_orca_export_writes_a_ramp_lift_as_a_slope_lift() {
    // A ramp lift is SlicerX's own lift type and the filament's travel slope a key of ours: an export for OrcaSlicer
    // or Bambu Studio writes the ramp as a slope lift and leaves the filament's slope out.
    let filament = import_orca(
        &json!({"name": "Ramp PLA", "type": "filament", "filament_z_hop": ["0.6"], "filament_z_hop_types": ["Ramp Lift"], "filament_travel_slope": ["1"]}),
        &|_| None,
    )
    .unwrap();
    let json = export_orca(&filament.config, "Ramp PLA", Section::Filament, None);
    assert_eq!(json["filament_z_hop_types"], json!(["Slope Lift"]));
    assert_eq!(json["filament_z_hop"], json!(["0.6"]));
    assert!(json.get("filament_travel_slope").is_none(), "{json}");
    let printer = import_orca(
        &json!({"name": "Ramp printer", "type": "machine", "z_hop_types": ["Ramp Lift", "Spiral Lift"], "travel_slope": ["1", "3"]}),
        &|_| None,
    )
    .unwrap();
    let json = export_orca(&printer.config, "Ramp printer", Section::Printer, None);
    assert_eq!(json["z_hop_types"], json!(["Slope Lift", "Spiral Lift"]));
    assert_eq!(json["travel_slope"], json!(["1", "3"]));
}

#[test]
fn an_orca_export_leaves_out_the_prusaslicer_nozzle_check_flags() {
    // The abrasive filament and high flow nozzle flags are PrusaSlicer's, which OrcaSlicer and Bambu Studio do not
    // read: an export for them leaves both out.
    let filament = import_orca(
        &json!({"name": "CF PETG", "type": "filament", "filament_abrasive": ["1"], "nozzle_temperature": ["215"]}),
        &|_| None,
    )
    .unwrap();
    let json = export_orca(&filament.config, "CF PETG", Section::Filament, None);
    assert!(json.get("filament_abrasive").is_none(), "{json}");
    assert_eq!(json["nozzle_temperature"], json!(["215"]));
    let printer = import_orca(
        &json!({"name": "HF printer", "type": "machine", "nozzle_high_flow": ["1"], "nozzle_diameter": ["0.6"]}),
        &|_| None,
    )
    .unwrap();
    let json = export_orca(&printer.config, "HF printer", Section::Printer, None);
    assert!(json.get("nozzle_high_flow").is_none(), "{json}");
    assert_eq!(json["nozzle_diameter"], json!(["0.6"]));
}
