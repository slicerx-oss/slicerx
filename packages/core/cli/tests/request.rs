// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! `sx slice --request` and `sx schema`: the CLI's JSON surface.

use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn sx() -> Command {
    Command::new(env!("CARGO_BIN_EXE_sx"))
}

fn fixture(name: &str) -> String {
    format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
}

/// A temp dir that is removed when it drops, so a failed assert does not leave it behind.
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl std::ops::Deref for TempDir {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl AsRef<Path> for TempDir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<OsStr> for TempDir {
    fn as_ref(&self) -> &OsStr {
        self.0.as_os_str()
    }
}

fn temp_dir(name: String) -> TempDir {
    TempDir(std::env::temp_dir().join(name))
}

#[test]
fn request_file_round_trip() {
    let dir = temp_dir(format!("sx-cli-test-{}", std::process::id()));
    let out = sx()
        .args(["slice", "--request", &fixture("cube-request.json"), "--out-dir"])
        .arg(&dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["schemaVersion"], 1);
    assert_eq!(v["engine"], "sx");
    assert_eq!(v["layerCount"], 50);
    assert_eq!(v["layerZ"].as_array().unwrap().len(), 50);
    let gcode = std::fs::read(dir.join("slice.gcode")).unwrap();
    assert_eq!(v["gcodeBytes"], gcode.len());
    assert!(String::from_utf8_lossy(&gcode).contains("SET_PRINT_STATS_INFO TOTAL_LAYER=50"));
}

#[test]
fn preview_format_flag_writes_v2_and_refuses_other_values() {
    let read = |format: &str| {
        let dir = temp_dir(format!("sx-cli-pf-{format}-{}", std::process::id()));
        let out = sx()
            .args([
                "slice",
                "--request",
                &fixture("cube-request.json"),
                "--preview-format",
                format,
                "--out-dir",
            ])
            .arg(&dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let preview = std::fs::read(dir.join("slice.sxpv")).unwrap();
        assert_eq!(v["previewBytes"], preview.len());
        (preview, std::fs::read(dir.join("slice.gcode")).unwrap())
    };
    let (v1, g1) = read("v1");
    let (v2, g2) = read("v2");
    assert_eq!(&v1[4..6], &1u16.to_le_bytes());
    assert_eq!(&v2[4..6], &2u16.to_le_bytes());
    assert_eq!(g1, g2);
    assert_eq!(sx_core::preview_v2::decode(&v2).unwrap(), v1);
    let bad = sx()
        .args([
            "slice",
            "--request",
            &fixture("cube-request.json"),
            "--preview-format",
            "v3",
        ])
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("use v1 or v2"));
}

#[test]
fn request_from_stdin_and_bad_input() {
    let body = std::fs::read_to_string(fixture("cube-request.json"))
        .unwrap()
        .replace("\"cube.stl\"", &format!("{:?}", fixture("cube.stl")));
    let mut child = sx()
        .args(["slice", "--request", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(body.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["gcodeSha256"].as_str().unwrap().len(), 64);

    let mut child = sx()
        .args(["slice", "--request", "-"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"{\"plate\":").unwrap();
    assert_eq!(child.wait_with_output().unwrap().status.code(), Some(3));
}

#[test]
fn a_request_naming_plates_is_refused_with_the_way_to_name_one() {
    // options.plates belongs to the cloud service; here one request is one slice, so sx says how to pick a plate.
    let body = std::fs::read_to_string(fixture("cube-request.json"))
        .unwrap()
        .replace("\"cube.stl\"", &format!("{:?}", fixture("cube.stl")));
    let mut req: serde_json::Value = serde_json::from_str(&body).unwrap();
    req["options"]["plates"] = serde_json::json!([1, 2]);
    for cmd in ["slice", "check"] {
        let mut child = sx()
            .args([cmd, "--request", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(req.to_string().as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(3), "{cmd}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("options.plates is read by the cloud service"),
            "{cmd}: {err}"
        );
        assert!(err.contains("file.3mf#N"), "{cmd}: {err}");
    }
}

#[test]
fn schemas_are_json() {
    for which in ["request", "result"] {
        let out = sx().args(["schema", which]).output().unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["$schema"], "https://json-schema.org/draft/2020-12/schema");
    }
    assert_eq!(
        sx().args(["schema", "nope"]).output().unwrap().status.code(),
        Some(2)
    );
}

#[test]
fn slice_stdout_is_only_gcode() {
    let out = sx().args(["slice", &fixture("cube.stl")]).output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.starts_with("; generated by SlicerX"),
        "{}",
        &text[..40.min(text.len())]
    );
    assert!(sx_core::extras::LAYER_MARKS.iter().any(|m| text.contains(m)));
    assert!(String::from_utf8_lossy(&out.stderr).contains("50 layers"));
}

#[test]
fn plain_slice_summary_uses_final_file_time() {
    let dir = temp_dir(format!("sx-cli-final-time-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("config.json");
    let target = dir.join("slice.gcode");
    for numbered in [false, true] {
        let settings = serde_json::json!({
            "machine_start_gcode": "G4 S120",
            "gcode_add_line_number": numbered,
        });
        std::fs::write(&config, settings.to_string()).unwrap();
        let mut command = sx();
        command.args(["slice", &fixture("cube.stl"), "--config"]);
        command.arg(&config);
        if numbered {
            command.arg("-o").arg(&target);
        }
        let out = command.output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{stderr}");
        let gcode = if numbered {
            assert!(out.stdout.is_empty());
            std::fs::read(&target).unwrap()
        } else {
            out.stdout
        };
        let total = sx_core::firmware::footer_time(&gcode).expect("final file estimate");
        assert!(total >= 120.0, "start wait is included: {total}");
        assert!(
            stderr.contains(&format!(", {total:.0} s estimated,")),
            "summary differs from final file ({total} s): {stderr}"
        );
    }
}

#[test]
fn plain_slice_preview_includes_end_wait() {
    let dir = temp_dir(format!("sx-cli-preview-time-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("config.json");
    let preview = dir.join("slice.sxpv");
    let mut runs = Vec::new();
    for wait in [0, 120] {
        let settings = serde_json::json!({"machine_end_gcode": format!("M104 S0\nM140 S0\nG4 S{wait}")});
        std::fs::write(&config, settings.to_string()).unwrap();
        let out = sx()
            .args(["slice", &fixture("cube.stl"), "--config"])
            .arg(&config)
            .arg("--preview")
            .arg(&preview)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let total = sx_core::firmware::footer_time(&out.stdout).expect("final file estimate");
        let bytes = std::fs::read(&preview).unwrap();
        let info = sx_core::preview::read_info(&bytes).unwrap();
        let times: Vec<f32> = (0..info.layers)
            .map(|i| {
                let at = info.layer_time + i * 4;
                f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
            })
            .collect();
        runs.push((total, times));
    }
    let (plain_total, plain) = runs.first().unwrap();
    let (wait_total, waited) = runs.get(1).unwrap();
    assert_eq!(plain.len(), waited.len());
    assert!(plain.len() > 1);
    assert!((wait_total - plain_total - 120.0).abs() < 1.0);
    assert!(
        (waited.last().unwrap() - plain.last().unwrap() - 120.0).abs() < 0.001,
        "preview omitted end wait: {plain:?} -> {waited:?}"
    );
    assert_eq!(&plain[..plain.len() - 1], &waited[..waited.len() - 1]);
}

#[test]
fn plain_slice_first_layer_headers_agree() {
    let dir = temp_dir(format!("sx-cli-first-layer-time-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("config.json");
    let settings = serde_json::json!({
        "gcode_flavor": "bambu",
        "machine_start_gcode": "G4 S120",
    });
    std::fs::write(&config, settings.to_string()).unwrap();
    let out = sx()
        .args(["slice", &fixture("cube.stl"), "--config"])
        .arg(&config)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let gcode = String::from_utf8(out.stdout).unwrap();
    let first: Vec<&str> = gcode
        .lines()
        .filter(|s| s.starts_with("; estimated first layer printing time (normal mode) = "))
        .collect();
    assert_eq!(first.len(), 2, "header and footer: {first:?}");
    assert_eq!(first.first(), first.last(), "header and footer disagree");
}

#[test]
fn metadata_of_a_plain_3mf_is_empty() {
    let path = format!("{}/../bench/models/x-mark-2color.3mf", env!("CARGO_MANIFEST_DIR"));
    let out = sx().args(["metadata", &path]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(v.get("modelSettings").is_some());
    assert!(v.get("projectSettings").is_none());
    assert_eq!(
        sx().args(["metadata", &fixture("cube.stl")])
            .output()
            .unwrap()
            .status
            .code(),
        Some(1)
    );
}

/// A Bambu Studio project's own settings, as `sx metadata` hands them over, slice with its -1s for auto
/// (bambu-auto.3mf: a 20 mm cube and the negative values Bambu Studio writes).
#[test]
fn a_bambu_projects_auto_values_slice() {
    let path = fixture("bambu-auto.3mf");
    let out = sx().args(["metadata", &path]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let settings = meta["projectSettings"].clone();
    assert_eq!(settings["raft_first_layer_expansion"], "-1");
    let dir = temp_dir(format!("sx-cli-bambu-auto-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let run = |extra: &[(&str, &str)]| {
        let mut config = settings.clone();
        for (k, v) in extra {
            config[*k] = serde_json::Value::String((*v).to_owned());
        }
        let req = serde_json::json!({
            "schemaVersion": 1,
            "meshes": {"p": path},
            "plate": {"objects": [{"id": "p", "mesh": "p"}]},
            "config": config,
        });
        let file = dir.join("request.json");
        std::fs::write(&file, req.to_string()).unwrap();
        sx().args(["slice", "--request"]).arg(&file).output().unwrap()
    };
    // no raft, no supports, then a raft that grows its first layer on auto
    for extra in [&[][..], &[("raft_layers", "2")][..]] {
        let out = run(extra);
        assert!(
            out.status.success(),
            "{extra:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(v["layerCount"].as_u64().unwrap() > 90, "{v}");
    }
}

/// A 3MF plate given as one mesh prints as its objects: by object each one finishes before the
/// next starts, and objects too close for the toolhead are refused as bad input.
#[test]
fn a_3mf_plate_slices_as_its_objects() {
    let dir = temp_dir(format!("sx-cli-3mf-objects-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let run = |radius: u32, rod: u32, allow: bool| {
        let req = serde_json::json!({
            "schemaVersion": 1,
            "meshes": {"p": fixture("two-boxes.3mf")},
            "plate": {"objects": [{"id": "p", "mesh": "p"}]},
            "config": {
                "print_sequence": "by object", "layer_height": 0.2, "initial_layer_print_height": 0.2,
                "brim_width": 0, "skirt_loops": 0, "extruder_clearance_radius": radius,
                "extruder_clearance_height_to_rod": rod
            },
        });
        let path = dir.join(format!("request-{radius}-{rod}.json"));
        std::fs::write(&path, req.to_string()).unwrap();
        let mut cmd = sx();
        cmd.args(["slice", "--request"]).arg(&path);
        if allow {
            cmd.arg("--allow-collisions");
        }
        cmd.output().unwrap()
    };
    // a 10 mm and a 4 mm box, 80 mm apart: one after the other, so 50 and 20 layers
    let out = run(40, 40, false);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["layerCount"], 70);
    assert!(v.get("collisions").is_none());
    // closer than a 90 mm radius, but the head itself clears: sliced, with the close call listed
    let out = run(90, 40, false);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["collisions"][0]["severity"], "close");
    // a gantry 3 mm over the nozzle passes through the 10 mm box while the 4 mm one prints: refused
    let out = run(40, 3, false);
    assert_eq!(out.status.code(), Some(3));
    // the hits as data on stdout, naming the two objects the file holds by their ids
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["refused"], "collision", "{v}");
    let hit = &v["collisions"][0];
    assert_eq!(hit["kind"], "gantry", "{v}");
    let ids = [hit["objectId"].as_str().unwrap(), hit["hitId"].as_str().unwrap()];
    assert!(ids.iter().all(|id| *id == "p-1" || *id == "p-2"), "{v}");
    assert_ne!(ids[0], ids[1], "{v}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("printing by object is not safe: The gantry hits tall."),
        "{err}"
    );
    // the fixes the engine offers, and the way past the refusal
    // both boxes stand over the 3 mm gantry, so no order clears it: printing by layer does
    assert!(err.contains("To fix it: print by layer."), "{err}");
    assert!(
        err.contains("To slice it anyway, add --allow-collisions."),
        "{err}"
    );
    // sliced anyway, the result still lists the hits, each naming the part struck and the region struck
    let out = run(40, 3, true);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let hit = &v["collisions"][0];
    assert_eq!(hit["kind"], "gantry", "{v}");
    assert_eq!(hit["damagedId"], hit["hitId"], "{hit}");
    assert!(
        hit["contactMin"].is_array() && hit["contactMax"].is_array(),
        "{hit}"
    );
}

/// Paths into a zone the printer keeps clear are the plate's own, in any print order: refused in their own words,
/// not as a by-object clearance. Here the travels between the cube and the table cross an excluded band from edge to
/// edge of the bed, with no travel lift to clear it.
#[test]
fn keep_out_paths_are_refused_in_their_own_words() {
    let mut req: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(fixture("features-request.json")).unwrap()).unwrap();
    req["meshes"]["c"] = serde_json::Value::String(fixture("cube.stl"));
    req["meshes"]["t"] = serde_json::Value::String(fixture("table.stl"));
    req["config"]["printable_area"] = serde_json::json!(["0x0", "256x0", "256x256", "0x256"]);
    req["config"]["bed_exclude_area"] = serde_json::json!(["140x0", "145x0", "145x256", "140x256"]);
    req["config"]["z_hop"] = serde_json::json!([0]);
    req["config"]["skirt_loops"] = serde_json::json!(0);
    let dir = temp_dir(format!("sx-cli-keep-out-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("request.json");
    std::fs::write(&path, req.to_string()).unwrap();
    let out = sx().args(["slice", "--request"]).arg(&path).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "{err}");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["collisions"][0]["kind"], "keep_out", "{v}");
    assert_eq!(v["collisions"][0]["hitId"], "exclusion-area", "{v}");
    assert!(
        err.contains("A print path or travel enters the exclusion area: "),
        "{err}"
    );
    assert!(!err.contains("printing by object"), "{err}");
    let out = sx()
        .args(["slice", "--request"])
        .arg(&path)
        .arg("--allow-collisions")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// An object in an A1 style nozzle wrap check corner prints there with no refusal and no words about the corner: the
/// printer skips its check on such a plate.
#[test]
fn an_object_in_the_wrap_check_corner_is_not_refused() {
    let mut req: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(fixture("features-request.json")).unwrap()).unwrap();
    req["meshes"]["c"] = serde_json::Value::String(fixture("cube.stl"));
    req["meshes"]["t"] = serde_json::Value::String(fixture("table.stl"));
    // the corner over the cube
    req["config"]["head_wrap_detect_zone"] = serde_json::json!(["80x95", "115x95", "115x125", "80x125"]);
    req["config"]["skirt_loops"] = serde_json::json!(0);
    let dir = temp_dir(format!("sx-cli-wrap-corner-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("request.json");
    std::fs::write(&path, req.to_string()).unwrap();
    let out = sx().args(["slice", "--request"]).arg(&path).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(!err.contains("wrap check corner"), "{err}");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        !v["collisions"]
            .as_array()
            .is_some_and(|c| c.iter().any(|c| c["hitId"] == "wrap-check-zone")),
        "{v}"
    );
}

/// An ASCII STL of a box from `lo` to `hi`, mm.
fn box_stl(lo: [f64; 3], hi: [f64; 3]) -> String {
    use std::fmt::Write as _;
    // corner k takes `hi` on the axes whose bit is set: x 1, y 2, z 4
    let corner = |k: usize| [0, 1, 2].map(|axis| if (k >> axis) & 1 == 1 { hi[axis] } else { lo[axis] });
    let faces = [
        [0, 3, 1],
        [0, 2, 3],
        [4, 5, 7],
        [4, 7, 6],
        [0, 1, 5],
        [0, 5, 4],
        [1, 3, 7],
        [1, 7, 5],
        [3, 2, 6],
        [3, 6, 7],
        [2, 0, 4],
        [2, 4, 6],
    ];
    let mut s = String::from("solid box\n");
    for f in faces {
        s.push_str("facet normal 0 0 0\nouter loop\n");
        for k in f {
            let [x, y, z] = corner(k);
            let _ = writeln!(s, "vertex {x} {y} {z}");
        }
        s.push_str("endloop\nendfacet\n");
    }
    s.push_str("endsolid box\n");
    s
}

/// The G-code `sx slice <model> --config` writes with `config`, without its comments.
fn plain_moves(name: &str, model: &[u8], config: &serde_json::Value) -> String {
    let dir = temp_dir(format!("sx-cli-gaps-{}-{}", std::process::id(), rand_tag()));
    std::fs::create_dir_all(&dir).unwrap();
    let (file, preset) = (dir.join(name), dir.join("config.json"));
    std::fs::write(&file, model).unwrap();
    std::fs::write(&preset, config.to_string()).unwrap();
    let out = sx()
        .arg("slice")
        .arg(&file)
        .arg("--config")
        .arg(&preset)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.starts_with(';'))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A `--config` with a layer height and no support gaps prints supports one layer off the part, as `auto` does.
#[test]
fn a_config_file_without_support_gaps_follows_its_layer_height() {
    let with = |gap: Option<serde_json::Value>| {
        let mut c = serde_json::json!({"layer_height": 0.08, "enable_support": true});
        if let Some(g) = gap {
            c["support_top_z_distance"] = g.clone();
            c["support_bottom_z_distance"] = g;
        }
        c
    };
    // A post with a plate on top that reaches past it.
    let stl = box_stl([0.0, 0.0, 0.0], [6.0, 6.0, 2.0]) + &box_stl([0.0, 0.0, 2.0], [16.0, 6.0, 3.0]);
    let bare = plain_moves("post.stl", stl.as_bytes(), &with(None));
    let auto = plain_moves("post.stl", stl.as_bytes(), &with(Some("auto".into())));
    let wide = plain_moves("post.stl", stl.as_bytes(), &with(Some(0.2.into())));
    assert_ne!(auto, wide, "the gap makes no difference to this part");
    assert!(bare == auto, "no gaps given prints other moves than auto");
}

/// `sx slice --request` of two boxes, `twoa` and `twob`, each `[lo, hi]` in its own file, centered on the bed (no
/// transforms) or where its file places it (identity transforms), with `twob_settings` as twob's own settings.
fn two_boxes(
    name: &str,
    boxes: [[[f64; 3]; 2]; 2],
    centered: bool,
    twob_settings: &serde_json::Value,
) -> std::process::Output {
    let dir = temp_dir(format!("sx-cli-two-boxes-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("twoa.stl");
    let b = dir.join("twob.stl");
    std::fs::write(&a, box_stl(boxes[0][0], boxes[0][1])).unwrap();
    std::fs::write(&b, box_stl(boxes[1][0], boxes[1][1])).unwrap();
    let mut objects = vec![
        serde_json::json!({"id": "o0", "name": "twoa", "mesh": "m0"}),
        serde_json::json!({"id": "o1", "name": "twob", "mesh": "m1"}),
    ];
    if !twob_settings.is_null() {
        objects[1]["settings"] = twob_settings.clone();
    }
    if !centered {
        for o in &mut objects {
            o["transform"] = serde_json::json!([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]);
        }
    }
    let req = serde_json::json!({
        "schemaVersion": 1,
        "meshes": {"m0": a.to_str().unwrap(), "m1": b.to_str().unwrap()},
        "plate": {"bed": {"widthMm": 250, "depthMm": 210, "heightMm": 220}, "objects": objects},
        "config": {"layer_height": 0.2, "initial_layer_print_height": 0.2, "brim_width": 0, "skirt_loops": 0},
    });
    let path = dir.join("request.json");
    std::fs::write(&path, req.to_string()).unwrap();
    sx().args(["slice", "--request"])
        .arg(&path)
        .arg("--out-dir")
        .arg(dir.join("out"))
        .output()
        .unwrap()
}

/// A 12 x 20 mm box 3 mm tall and one 6 mm tall, 6 mm apart in their files.
const TWO_BOXES: [[[f64; 3]; 2]; 2] = [
    [[110.0, 95.0, 0.0], [122.0, 115.0, 3.0]],
    [[128.0, 95.0, 0.0], [140.0, 115.0, 6.0]],
];

/// A 20 mm cube and a 6 mm cube sunk 3 mm into its corner.
const SUNK_CUBE: [[[f64; 3]; 2]; 2] = [
    [[118.0, 118.0, 0.0], [138.0, 138.0, 10.0]],
    [[135.0, 135.0, 0.0], [141.0, 141.0, 6.0]],
];

/// The `objects_overlap` notes of a slice's JSON.
fn overlap_notes(v: &serde_json::Value) -> Vec<String> {
    v["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|w| w["code"] == "objects_overlap")
        .map(|w| w["message"].as_str().unwrap_or("").to_owned())
        .collect()
}

/// Objects sliced together that overlap print as one region, the overlap as part of the first: sliced with a note
/// naming the two and the layers, not refused. Two boxes without transforms are both centered on the bed, so the
/// shorter one lies wholly inside the taller one.
#[test]
fn overlapping_objects_slice_with_a_note() {
    let none = serde_json::Value::Null;
    for (name, boxes, centered, note) in [
        (
            "centered",
            TWO_BOXES,
            true,
            r#""twob" overlaps "twoa" on layers 1 to 15; the overlap prints once, as part of "twoa"."#,
        ),
        (
            "sunk",
            SUNK_CUBE,
            false,
            r#""twob" overlaps "twoa" on layers 1 to 30; the overlap prints once, as part of "twoa"."#,
        ),
    ] {
        let out = two_boxes(name, boxes, centered, &none);
        assert!(
            out.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(overlap_notes(&v), [note], "{name}: {v}");
        assert!(v.get("collisions").is_none(), "{name}: {v}");
    }
}

/// With settings of its own an object is sliced apart from the others, so where it overlaps one their walls cross:
/// refused as crossing paths, with no overlap note.
#[test]
fn overlapping_objects_sliced_apart_are_refused_as_crossing_paths() {
    let out = two_boxes(
        "sunk-apart",
        SUNK_CUBE,
        false,
        &serde_json::json!({"wall_loops": 3}),
    );
    assert_eq!(
        out.status.code(),
        Some(3),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["collisions"][0]["kind"], "path_conflict", "{v}");
    assert!(overlap_notes(&v).is_empty(), "{v}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("Paths cross: twob and twoa on layers 1 to"), "{err}");
}

/// The two boxes where their files place them, 6 mm apart: no note and nothing to report.
#[test]
fn objects_side_by_side_slice_without_a_note() {
    let out = two_boxes("apart", TWO_BOXES, false, &serde_json::Value::Null);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(overlap_notes(&v).is_empty(), "{v}");
    assert!(v.get("collisions").is_none(), "{v}");
    assert_eq!(v["layerCount"], 30, "{v}");
}

#[test]
fn untrusted_start_gcode_names_the_preflight_once() {
    let mut req: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(fixture("cube-request.json")).unwrap()).unwrap();
    req["meshes"]["cube"] = serde_json::Value::String(fixture("cube.stl"));
    req["config"]["machine_start_gcode"] = serde_json::Value::String("G28\nM500 ; save\n".to_owned());
    let mut child = sx()
        .args(["slice", "--request", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(req.to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr).trim_end(),
        "sx slice: blocked by the safety preflight: custom G-code: line 2: M500 writes settings to the printer's memory (eeprom_write)"
    );
}

/// The stock start G-code `SlicerX` ships for a printer (packages/profiles/gcode.json), as a Bambu project saves it.
fn shipped_start(model: &str) -> String {
    let doc: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../profiles/gcode.json")).unwrap(),
    )
    .unwrap();
    let family = doc["models"][model].as_str().unwrap();
    doc["families"][family]["start"].as_str().unwrap().to_owned()
}

fn slice_with(config: &[(&str, serde_json::Value)], options: &serde_json::Value) -> std::process::Output {
    let mut req: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(fixture("cube-request.json")).unwrap()).unwrap();
    req["meshes"]["cube"] = serde_json::Value::String(fixture("cube.stl"));
    for (k, v) in config {
        req["config"][*k] = v.clone();
    }
    for (k, v) in options.as_object().into_iter().flatten() {
        req["options"][k] = v.clone();
    }
    let mut child = sx()
        .args(["slice", "--request", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(req.to_string().as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[cfg(feature = "stock-gcode")]
#[test]
fn a_projects_stock_start_gcode_runs_as_the_maker_wrote_it() {
    let p1s = shipped_start("bambu-p1s");
    assert!(
        p1s.lines().any(|l| l.trim_start().starts_with("M500")),
        "the P1S start saves calibration data"
    );
    // Named the way a Bambu project names its printer, by profile or by model.
    for name in [
        ("printer_settings_id", "Bambu Lab P1S 0.4 nozzle"),
        ("printer_model", "Bambu Lab P1S"),
        ("inherits", "Bambu Lab P1S 0.6 nozzle"),
    ] {
        let out = slice_with(
            &[
                (name.0, serde_json::Value::String(name.1.to_owned())),
                (
                    "machine_start_gcode",
                    serde_json::Value::String(p1s.replace('\n', "\r\n")),
                ),
            ],
            &serde_json::json!({}),
        );
        assert!(
            out.status.success(),
            "{name:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// A project that names its printer by `profile`, as Bambu Studio saves it, with `start` as its start G-code.
#[cfg(feature = "stock-gcode")]
fn slice_named(profile: &str, start: &str) -> std::process::Output {
    slice_with(
        &[
            (
                "printer_settings_id",
                serde_json::Value::String(profile.to_owned()),
            ),
            ("machine_start_gcode", serde_json::Value::String(start.to_owned())),
        ],
        &serde_json::json!({}),
    )
}

/// The X2D and the H2D Pro starts turn the soft endstops off (`M211 X0 Y0 Z0`) and save calibration data
/// (`M500`), which only the maker's own unchanged text may do. sx finds these printers by the name their
/// projects give them, so their stock start runs.
#[cfg(feature = "stock-gcode")]
#[test]
fn x2d_and_h2d_pro_projects_run_their_stock_start() {
    let mut refused = Vec::new();
    for (model, profile) in [
        ("bambu-x2d", "Bambu Lab X2D 0.4 nozzle"),
        ("bambu-h2d-pro", "Bambu Lab H2D Pro 0.4 nozzle"),
    ] {
        let start = shipped_start(model);
        assert!(
            start.lines().any(|l| l.trim_start().starts_with("M211 X0 Y0 Z0"))
                && start.lines().any(|l| l.trim_start().starts_with("M500")),
            "{model}: the start turns the endstops off and saves calibration data"
        );
        let out = slice_named(profile, &start);
        if !out.status.success() {
            refused.push(format!(
                "{model}: {}",
                String::from_utf8_lossy(&out.stderr).trim_end()
            ));
        }
    }
    assert!(refused.is_empty(), "{}", refused.join("\n"));
}

/// Trust stays exact: one changed command line in the X2D start, and its endstop and memory lines are refused.
#[cfg(feature = "stock-gcode")]
#[test]
fn an_edited_x2d_start_is_still_refused() {
    let stock = shipped_start("bambu-x2d");
    let edited = stock.replacen("\nM400 S1\n", "\nM400 S2\n", 1);
    assert_ne!(edited, stock, "the X2D start has the line this test edits");
    let out = slice_named("Bambu Lab X2D 0.4 nozzle", &edited);
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(err.matches("blocked by the safety preflight").count(), 1, "{err}");
    assert!(err.contains("M211 changes the software endstops"), "{err}");
    assert!(
        err.contains("M500 writes settings to the printer's memory"),
        "{err}"
    );
    // Each refused line is named by its line in the project's text, not in the rendered start, whose `{if}`
    // blocks drop lines. sx knows the printer, so there is no note about it.
    for (i, line) in edited.lines().enumerate() {
        let line = line.trim_start();
        if line.starts_with("M211 X0") || line.starts_with("M500") {
            let command = line.split_whitespace().next().unwrap_or_default();
            assert!(err.contains(&format!("line {}: {command} ", i + 1)), "{err}");
        }
    }
    assert!(!err.contains("doesn't know the printer"), "{err}");
}

/// When sx doesn't know the printer a project names, the refusal says so in one more line, since then even the
/// maker's text is checked as custom G-code. Its line numbers are the project's own.
#[cfg(feature = "stock-gcode")]
#[test]
fn a_refusal_names_a_printer_sx_does_not_know() {
    let start = "G28\n{if layer_height > 1}\nG1 X1\nG1 X2\n{endif}\nM500 ; save\n";
    let want = "blocked by the safety preflight: custom G-code: line 6: M500 writes settings to the printer's memory (eeprom_write)\nsx doesn't know the printer this project names (Someone's Printer 0.4 nozzle), so its G-code is checked as custom G-code.";
    let out = slice_named("Someone's Printer 0.4 nozzle", start);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr).trim_end(),
        format!("sx slice: {want}")
    );

    // The same from a project file.
    let dir = temp_dir(format!("sx-cli-unknown-printer-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let project = dir.join("project.3mf");
    let settings = serde_json::json!({
        "printer_settings_id": "Someone's Printer 0.4 nozzle",
        "machine_start_gcode": start,
    });
    std::fs::write(&project, box_3mf(Some(&settings))).unwrap();
    let out = sx()
        .arg("slice")
        .arg(&project)
        .args(["-o", "-"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.trim_end().ends_with(&format!("sx: {want}")), "{err}");
}

/// A known printer whose start is its stock text with one line changed: the refusal keeps its reason and says, in one
/// more line, that the text matches no stock version, needs a person's review and how a yes is given. A request
/// with that yes slices; a line no one can approve gets no such hint.
#[cfg(feature = "stock-gcode")]
#[test]
fn a_changed_stock_start_says_it_needs_a_persons_review() {
    let stock = shipped_start("bambu-p1s");
    let edited = stock.replacen("\nG28 X ; re-home XY\n", "\nG28 ; re-home XY\n", 1);
    assert_ne!(edited, stock, "the P1S start has the line this test edits");
    let note = "This project's G-code for Bambu Lab P1S 0.4 nozzle matches no known stock version, so a person has to review it. After their yes, slice a request with \"trustedGcode\": true; if only comments or spacing changed, --script-printer <model-id> --script-firmware <flavor> recognizes it.";
    let want = format!(
        "blocked by the safety preflight: custom G-code: line 194: M500 writes settings to the printer's memory (eeprom_write)\n{note}"
    );

    // A request.
    let out = slice_named("Bambu Lab P1S 0.4 nozzle", &edited);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr).trim_end(),
        format!("sx slice: {want}")
    );

    // The same from a project file.
    let dir = temp_dir(format!("sx-cli-changed-stock-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let project = dir.join("project.3mf");
    let settings = serde_json::json!({
        "printer_settings_id": "Bambu Lab P1S 0.4 nozzle",
        "machine_start_gcode": edited,
    });
    std::fs::write(&project, box_3mf(Some(&settings))).unwrap();
    let out = sx()
        .arg("slice")
        .arg(&project)
        .args(["-o", "-"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.trim_end().ends_with(&format!("sx: {want}")), "{err}");

    // The yes the note names lets it run.
    let out = slice_with(
        &[
            (
                "printer_settings_id",
                serde_json::Value::String("Bambu Lab P1S 0.4 nozzle".to_owned()),
            ),
            ("machine_start_gcode", serde_json::Value::String(edited.clone())),
        ],
        &serde_json::json!({ "trustedGcode": true }),
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

    // A line no one can approve: no hint, as a yes would not let it run.
    let reset = edited.replacen("\nG28 ; re-home XY\n", "\nM502\n", 1);
    let out = slice_named("Bambu Lab P1S 0.4 nozzle", &reset);
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("M502 resets the printer to factory settings"),
        "{err}"
    );
    assert!(!err.contains("matches no known stock version"), "{err}");
}

#[test]
fn stock_text_is_trusted_only_for_its_own_printer_and_only_as_written() {
    let p1s = shipped_start("bambu-p1s");
    let blocked = |out: &std::process::Output| {
        assert_eq!(
            out.status.code(),
            Some(1),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(err.matches("blocked by the safety preflight").count(), 1, "{err}");
        assert!(
            err.contains("M500 writes settings to the printer's memory"),
            "{err}"
        );
    };
    let model = (
        "printer_model",
        serde_json::Value::String("Bambu Lab X1 Carbon".to_owned()),
    );
    let start = ("machine_start_gcode", serde_json::Value::String(p1s.clone()));
    blocked(&slice_with(&[model, start], &serde_json::json!({})));
    let edited = format!("{p1s}\nG1 X10\n");
    let model = (
        "printer_model",
        serde_json::Value::String("Bambu Lab P1S".to_owned()),
    );
    blocked(&slice_with(
        &[model, ("machine_start_gcode", serde_json::Value::String(edited))],
        &serde_json::json!({}),
    ));
}

#[test]
fn a_line_no_one_can_approve_stays_blocked_when_trusted() {
    let out = slice_with(
        &[(
            "machine_start_gcode",
            serde_json::Value::String("G28\nM502\n".to_owned()),
        )],
        &serde_json::json!({ "trustedGcode": true }),
    );
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("M502 resets the printer to factory settings"),
        "{err}"
    );
    assert_eq!(err.matches("blocked by the safety preflight").count(), 1, "{err}");
}

/// Two band objects of the two-color x-mark overlap on layer 33 (z 5.92): a turn of one object's internal solid there
/// would cross a short internal solid path of the other near X91.5 Y134.9. A join never crosses another object's path,
/// so it is a travel, and the plate slices without a collision (the MCP integrator's A1 request).
#[test]
fn a_solid_join_never_crosses_another_objects_path() {
    let out = sx()
        .args(["slice", "--request", &fixture("xmark-2color-a1-request.json")])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let collisions = v["collisions"].as_array().cloned().unwrap_or_default();
    assert!(collisions.is_empty(), "{collisions:?}");
}

/// Slices a request body (mesh paths relative to the fixtures) and gives the result.
fn slice_body(body: &serde_json::Value) -> (std::process::ExitStatus, serde_json::Value, String) {
    let dir = temp_dir(format!("sx-cli-paint-{}-{}", std::process::id(), rand_tag()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("request.json");
    std::fs::write(&path, serde_json::to_vec(body).unwrap()).unwrap();
    let out = sx()
        .args(["slice", "--request"])
        .arg(&path)
        .arg("--out-dir")
        .arg(dir.join("out"))
        .output()
        .unwrap();
    let v = serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null);
    (out.status, v, String::from_utf8_lossy(&out.stderr).into_owned())
}

fn rand_tag() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed)
}

/// The painted fixture's request with `paint` on its mesh entry.
fn painted_body(paint: Option<serde_json::Value>) -> serde_json::Value {
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(fixture("painted-request.json")).unwrap()).unwrap();
    let file = fixture("painted.3mf");
    v["meshes"]["p"] = match paint {
        Some(p) => serde_json::json!({ "file": file, "paint": p }),
        None => serde_json::json!(file),
    };
    v
}

/// The fixture's own paint, in the request's shape.
fn fixture_paint() -> serde_json::Value {
    let mesh =
        sx_core::api::load_mesh(&std::fs::read(fixture("painted.3mf")).unwrap(), "painted.3mf").unwrap();
    let mut out = serde_json::Map::new();
    for (k, p) in mesh.parts.iter().enumerate() {
        let mut layers = serde_json::Map::new();
        for (layer, tri, text) in &p.paint_texts {
            let name = sx_core::mesh::PAINT_LAYERS[usize::from(*layer)];
            layers
                .entry(name)
                .or_insert_with(|| serde_json::json!({}))
                .as_object_mut()
                .unwrap()
                .insert(tri.to_string(), serde_json::json!(text));
        }
        if !layers.is_empty() {
            out.insert(k.to_string(), serde_json::Value::Object(layers));
        }
    }
    serde_json::Value::Object(out)
}

#[test]
fn paint_in_the_request_is_written_over_the_files_paint() {
    let (ok, plain, err) = slice_body(&painted_body(None));
    assert!(ok.success(), "{err}");
    let sha = plain["gcodeSha256"].as_str().unwrap().to_owned();
    let own = fixture_paint();
    assert!(
        own.as_object().is_some_and(|o| !o.is_empty()),
        "the fixture is painted"
    );

    // The file's own paint, given again: the same G-code.
    let (ok, again, err) = slice_body(&painted_body(Some(own.clone())));
    assert!(ok.success(), "{err}");
    assert_eq!(again["gcodeSha256"], sha);

    // Every painted triangle cleared: other G-code, and fewer filament changes.
    let mut cleared = own.clone();
    for layers in cleared.as_object_mut().unwrap().values_mut() {
        for texts in layers.as_object_mut().unwrap().values_mut() {
            for t in texts.as_object_mut().unwrap().values_mut() {
                *t = serde_json::json!("");
            }
        }
    }
    let (ok, bare, err) = slice_body(&painted_body(Some(cleared)));
    assert!(ok.success(), "{err}");
    assert_ne!(bare["gcodeSha256"], sha);
    let changes = |v: &serde_json::Value| v["stats"]["toolChanges"].as_u64().unwrap_or(0);
    assert!(
        changes(&bare) < changes(&plain),
        "{} {}",
        changes(&bare),
        changes(&plain)
    );

    // Bad paint is refused as bad input, by name.
    for (bad, says) in [
        (
            serde_json::json!({ "99": { "color": { "0": "8" } } }),
            "paint part 99",
        ),
        (serde_json::json!({ "0": { "glitter": { "0": "8" } } }), "glitter"),
        (
            serde_json::json!({ "0": { "color": { "999999": "8" } } }),
            "triangle 999999",
        ),
        (
            serde_json::json!({ "0": { "color": { "0": "zz" } } }),
            "does not read",
        ),
    ] {
        let (ok, _, err) = slice_body(&painted_body(Some(bad)));
        assert_eq!(ok.code(), Some(3), "{err}");
        assert!(err.contains(says), "{err}");
    }
}

#[test]
fn settings_the_engine_does_not_use_are_listed_and_strict_refuses() {
    let body = std::fs::read_to_string(fixture("cube-request.json"))
        .unwrap()
        .replace("\"cube.stl\"", &format!("{:?}", fixture("cube.stl")));
    let mut req: serde_json::Value = serde_json::from_str(&body).unwrap();
    req["config"]["zz_made_up_key"] = serde_json::json!(1);
    req["config"]["wall_loops"] = serde_json::json!("abc");
    let text = req.to_string();
    let run = |extra: &[&str]| {
        let mut child = sx()
            .args(["slice", "--request", "-"])
            .args(extra)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
        child.wait_with_output().unwrap()
    };
    let out = run(&[]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("sx: settings not used:"), "{err}");
    assert!(err.contains("sx: walls: "), "{err}");
    assert!(err.contains("not used zz_made_up_key"), "{err}");
    assert!(err.contains("invalid wall_loops = \"abc\""), "{err}");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        v["configReport"]["notApplied"],
        serde_json::json!(["zz_made_up_key"])
    );
    assert_eq!(v["configReport"]["invalid"][0]["key"], "wall_loops");
    let out = run(&["--strict"]);
    assert_eq!(out.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&out.stderr).contains("zz_made_up_key"));
    // The plain path reads a config file the same way.
    let dir = temp_dir(format!("sx-cli-strict-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = dir.join("cfg.json");
    std::fs::write(&cfg, req["config"].to_string()).unwrap();
    let out = sx()
        .args(["slice", &fixture("cube.stl"), "--config"])
        .arg(&cfg)
        .args(["-o", "-", "--strict"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(3),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A stored ZIP of the given entries.
fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut c = 0xffff_ffffu32;
        for &b in data {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = if c & 1 == 1 {
                    0xedb8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
        }
        !c
    }
    let len = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = len(out.len());
        let crc = crc32(data);
        for (dst, sig) in [(&mut out, 0x0403_4b50u32), (&mut central, 0x0201_4b50u32)] {
            dst.extend_from_slice(&sig.to_le_bytes());
            if sig == 0x0201_4b50 {
                dst.extend_from_slice(&20u16.to_le_bytes());
            }
            dst.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            dst.extend_from_slice(&crc.to_le_bytes());
            dst.extend_from_slice(&len(data.len()).to_le_bytes());
            dst.extend_from_slice(&len(data.len()).to_le_bytes());
            dst.extend_from_slice(&u16::try_from(name.len()).unwrap_or(0).to_le_bytes());
            dst.extend_from_slice(&0u16.to_le_bytes());
            if sig == 0x0201_4b50 {
                dst.extend_from_slice(&[0; 10]);
                dst.extend_from_slice(&offset.to_le_bytes());
            }
            dst.extend_from_slice(name.as_bytes());
        }
        out.extend_from_slice(data);
    }
    let at = len(out.len());
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    let n = u16::try_from(entries.len()).unwrap_or(0).to_le_bytes();
    out.extend_from_slice(&n);
    out.extend_from_slice(&n);
    out.extend_from_slice(&len(central.len()).to_le_bytes());
    out.extend_from_slice(&at.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out
}

/// A 20 x 20 x 10 mm box as a 3MF, with `settings` as its `Metadata/project_settings.config` when given.
fn box_3mf(settings: Option<&serde_json::Value>) -> Vec<u8> {
    box_3mf_with(settings, &[])
}

/// [`box_3mf`] with more files of the project, such as its brim ears or layer marks.
fn box_3mf_with(settings: Option<&serde_json::Value>, extra: &[(&str, &str)]) -> Vec<u8> {
    let text = settings.map(ToString::to_string);
    box_3mf_raw(text.as_deref().map(str::as_bytes), extra)
}

/// [`box_3mf_with`] with `settings` as the bytes of its `Metadata/project_settings.config`, JSON or not.
fn box_3mf_raw(settings: Option<&[u8]>, extra: &[(&str, &str)]) -> Vec<u8> {
    box_3mf_by(Some("BambuStudio-01.10.02.73"), settings, extra)
}

/// [`box_3mf_raw`] as `app` wrote it (the model's `Application` metadata), or with no app named.
fn box_3mf_by(app: Option<&str>, settings: Option<&[u8]>, extra: &[(&str, &str)]) -> Vec<u8> {
    let app = app.map_or_else(String::new, |a| {
        format!(r#"<metadata name="Application">{a}</metadata>"#)
    });
    let model = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">{app}<resources><object id="1" type="model"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="20" y="0" z="0"/><vertex x="20" y="20" z="0"/><vertex x="0" y="20" z="0"/><vertex x="0" y="0" z="10"/><vertex x="20" y="0" z="10"/><vertex x="20" y="20" z="10"/><vertex x="0" y="20" z="10"/></vertices><triangles><triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="3" v3="2"/><triangle v1="4" v2="5" v3="6"/><triangle v1="4" v2="6" v3="7"/><triangle v1="0" v2="1" v3="5"/><triangle v1="0" v2="5" v3="4"/><triangle v1="1" v2="2" v3="6"/><triangle v1="1" v2="6" v3="5"/><triangle v1="2" v2="3" v3="7"/><triangle v1="2" v2="7" v3="6"/><triangle v1="3" v2="0" v3="4"/><triangle v1="3" v2="4" v3="7"/></triangles></mesh></object></resources><build><item objectid="1" transform="1 0 0 0 1 0 0 0 1 100 100 0"/></build></model>"#
    );
    let mut entries: Vec<(&str, &[u8])> = vec![("3D/3dmodel.model", model.as_bytes())];
    if let Some(s) = settings {
        entries.push(("Metadata/project_settings.config", s));
    }
    entries.extend(extra.iter().map(|(n, t)| (*n, t.as_bytes())));
    zip(&entries)
}

/// A Bambu Studio project of one 20 mm cube on filament `slot`, with `settings` as its project settings and `own` as
/// the object's own settings in `Metadata/model_settings.config`.
fn bambu_cube_3mf(settings: &serde_json::Value, slot: u8, own: &[(&str, &str)]) -> Vec<u8> {
    bambu_3mf(BAMBU_CUBE, settings, slot, own)
}

/// A 20 mm cube as Bambu Studio 2.8 writes it.
const BAMBU_CUBE: &str = r#"<?xml version="1.0" encoding="UTF-8"?><model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><metadata name="Application">BambuStudio-02.08.02.61</metadata><resources><object id="1" type="model"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="20" y="0" z="0"/><vertex x="20" y="20" z="0"/><vertex x="0" y="20" z="0"/><vertex x="0" y="0" z="20"/><vertex x="20" y="0" z="20"/><vertex x="20" y="20" z="20"/><vertex x="0" y="20" z="20"/></vertices><triangles><triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="3" v3="2"/><triangle v1="4" v2="5" v3="6"/><triangle v1="4" v2="6" v3="7"/><triangle v1="0" v2="1" v3="5"/><triangle v1="0" v2="5" v3="4"/><triangle v1="1" v2="2" v3="6"/><triangle v1="1" v2="6" v3="5"/><triangle v1="2" v2="3" v3="7"/><triangle v1="2" v2="7" v3="6"/><triangle v1="3" v2="0" v3="4"/><triangle v1="3" v2="4" v3="7"/></triangles></mesh></object></resources><build><item objectid="1" transform="1 0 0 0 1 0 0 0 1 100 100 0"/></build></model>"#;

/// A Bambu Studio project of `model` on filament `slot`, with `settings` as its project settings and `own` as the
/// object's own settings in `Metadata/model_settings.config`.
fn bambu_3mf(model: &str, settings: &serde_json::Value, slot: u8, own: &[(&str, &str)]) -> Vec<u8> {
    let meta: String = own
        .iter()
        .map(|(k, v)| [r#"<metadata key=""#, k, r#"" value=""#, v, r#""/>"#].concat())
        .collect();
    let objects = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><config><object id="1"><metadata key="name" value="cube"/><metadata key="extruder" value="{slot}"/>{meta}</object></config>"#
    );
    let settings = settings.to_string();
    zip(&[
        ("3D/3dmodel.model", model.as_bytes()),
        ("Metadata/project_settings.config", settings.as_bytes()),
        ("Metadata/model_settings.config", objects.as_bytes()),
    ])
}

/// A Bambu Studio project plate of two 20 mm boxes, 10 and 4 mm tall, 80 mm apart, on filaments 1 and 2, with
/// `settings` as its project settings.
fn bambu_two_boxes_3mf(settings: &serde_json::Value) -> Vec<u8> {
    let object = |id: u32, h: u32| {
        format!(
            r#"<object id="{id}" type="model"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="20" y="0" z="0"/><vertex x="20" y="20" z="0"/><vertex x="0" y="20" z="0"/><vertex x="0" y="0" z="{h}"/><vertex x="20" y="0" z="{h}"/><vertex x="20" y="20" z="{h}"/><vertex x="0" y="20" z="{h}"/></vertices><triangles><triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="3" v3="2"/><triangle v1="4" v2="5" v3="6"/><triangle v1="4" v2="6" v3="7"/><triangle v1="0" v2="1" v3="5"/><triangle v1="0" v2="5" v3="4"/><triangle v1="1" v2="2" v3="6"/><triangle v1="1" v2="6" v3="5"/><triangle v1="2" v2="3" v3="7"/><triangle v1="2" v2="7" v3="6"/><triangle v1="3" v2="0" v3="4"/><triangle v1="3" v2="4" v3="7"/></triangles></mesh></object>"#
        )
    };
    let model = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><metadata name="Application">BambuStudio-02.08.02.61</metadata><resources>{}{}</resources><build><item objectid="1" transform="1 0 0 0 1 0 0 0 1 50 100 0"/><item objectid="2" transform="1 0 0 0 1 0 0 0 1 150 100 0"/></build></model>"#,
        object(1, 10),
        object(2, 4)
    );
    let objects = r#"<?xml version="1.0" encoding="UTF-8"?><config><object id="1"><metadata key="name" value="tall"/><metadata key="extruder" value="1"/></object><object id="2"><metadata key="name" value="short"/><metadata key="extruder" value="2"/></object><plate><metadata key="plater_id" value="1"/><model_instance><metadata key="object_id" value="1"/></model_instance><model_instance><metadata key="object_id" value="2"/></model_instance></plate></config>"#;
    let settings = settings.to_string();
    zip(&[
        ("3D/3dmodel.model", model.as_bytes()),
        ("Metadata/project_settings.config", settings.as_bytes()),
        ("Metadata/model_settings.config", objects.as_bytes()),
    ])
}

/// Filament changes in G-code text (`T<n>` lines that change the tool), and the filaments (1-based) the lines of
/// `feature` print with.
fn changes_and_tools(gcode: &str, feature: &str) -> (usize, std::collections::BTreeSet<u8>) {
    let (mut tool, mut changes, mut here, mut on) = (None::<u8>, 0, false, std::collections::BTreeSet::new());
    for l in gcode.lines() {
        if let Some(n) = l
            .strip_prefix('T')
            .and_then(|t| t.split_whitespace().next())
            .and_then(|n| n.parse::<u8>().ok())
        {
            if tool.is_some_and(|t| t != n) {
                changes += 1;
            }
            tool = Some(n);
        } else if let Some(f) = l.strip_prefix("; FEATURE: ").or_else(|| l.strip_prefix(";TYPE:")) {
            here = f.trim() == feature;
        } else if here && l.starts_with("G1 ") && l.contains(" E") && (l.contains(" X") || l.contains(" Y")) {
            on.extend(tool.map(|t| t + 1));
        }
    }
    (changes, on)
}

/// Bambu Studio writes the per-feature filaments under its own names, as strings. `sx slice project.3mf` prints the
/// features on an object's own values, as Studio 2.8 does for the same cube: 92 changes with the sparse infill on
/// filament 2, 100 with both walls on it, and filament 1 for the infill of a cube on filament 2 when the infill asks
/// for "1". The project's own values print on nothing, as in Studio.
#[test]
fn a_bambu_studio_projects_feature_filaments_print_on_their_filament() {
    let dir = temp_dir(format!("sx-cli-feature-filaments-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let base = |extra: serde_json::Value| {
        let mut c = serde_json::json!({"printer_model": "Bambu Lab X2D", "filament_colour": ["#ff0000", "#00ff00"],
            "nozzle_temperature": ["220", "225"], "enable_prime_tower": "1", "brim_width": "0",
            // Bambu Studio's 0.20 mm Standard shells and infill, so the layers with each feature are Studio's.
            "top_shell_layers": "5", "top_shell_thickness": "1", "bottom_shell_layers": "3",
            "sparse_infill_density": "15%", "sparse_infill_pattern": "grid"});
        c.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        c
    };
    let run = |name: &str, bytes: Vec<u8>, feature: &str| {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        let out = sx().arg("slice").arg(&path).args(["-o", "-"]).output().unwrap();
        assert!(
            out.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        changes_and_tools(&String::from_utf8_lossy(&out.stdout), feature)
    };
    let project = run(
        "project.3mf",
        bambu_cube_3mf(&base(serde_json::json!({"sparse_infill_filament": "2"})), 1, &[]),
        "Sparse infill",
    );
    assert_eq!(project.0, 0, "the project's own setting: {project:?}");
    let own = run(
        "own.3mf",
        bambu_cube_3mf(
            &base(serde_json::json!({})),
            1,
            &[("sparse_infill_filament", "2")],
        ),
        "Sparse infill",
    );
    assert_eq!(own, (92, [2].into()), "the object's own setting");
    let walls = run(
        "walls.3mf",
        bambu_cube_3mf(&base(serde_json::json!({})), 1, &[("wall_filament", "2")]),
        "Inner wall",
    );
    assert_eq!(walls, (100, [2].into()));
    let one = run(
        "one.3mf",
        bambu_cube_3mf(
            &base(serde_json::json!({})),
            2,
            &[("sparse_infill_filament", "1")],
        ),
        "Sparse infill",
    );
    assert_eq!(one, (92, [1].into()));
}

/// Bambu Studio writes `wall_filament`, `sparse_infill_filament` and `solid_infill_filament` as "1" in every project,
/// painted or not. A cube on filament 1 with one side painted in filament 2 prints that side in filament 2 with those
/// stock values, as it does without them: the stock "1" does not put the painted walls and infill back on filament 1.
#[test]
fn a_painted_bambu_studio_project_keeps_its_colors_with_the_stock_feature_filaments() {
    let dir = temp_dir(format!("sx-cli-painted-feature-filaments-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // The +x side (both of its triangles) painted in filament 2.
    let painted = BAMBU_CUBE
        .replace(
            r#"<triangle v1="1" v2="2" v3="6"/>"#,
            r#"<triangle v1="1" v2="2" v3="6" paint_color="8"/>"#,
        )
        .replace(
            r#"<triangle v1="1" v2="6" v3="5"/>"#,
            r#"<triangle v1="1" v2="6" v3="5" paint_color="8"/>"#,
        );
    assert_eq!(painted.matches("paint_color").count(), 2);
    let settings = |stock: bool| {
        let mut c = serde_json::json!({"printer_model": "Bambu Lab X2D", "filament_colour": ["#ff0000", "#00ff00"],
            "nozzle_temperature": ["220", "225"], "enable_prime_tower": "1", "brim_width": "0"});
        if stock {
            c.as_object_mut().unwrap().extend(
                serde_json::json!({"wall_filament": "1", "sparse_infill_filament": "1", "solid_infill_filament": "1"})
                    .as_object()
                    .unwrap()
                    .clone(),
            );
        }
        c
    };
    let run = |name: &str, stock: bool| {
        let path = dir.join(name);
        std::fs::write(&path, bambu_3mf(&painted, &settings(stock), 1, &[])).unwrap();
        let out = sx().arg("slice").arg(&path).args(["-o", "-"]).output().unwrap();
        assert!(
            out.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let gcode = String::from_utf8_lossy(&out.stdout).into_owned();
        (
            changes_and_tools(&gcode, "Outer wall"),
            changes_and_tools(&gcode, "Sparse infill").1,
        )
    };
    let plain = run("painted.3mf", false);
    assert!(plain.0.0 > 0, "the painted side changes filament: {plain:?}");
    assert_eq!(plain.0.1, [1, 2].into(), "the outer wall prints both colors");
    let stock = run("painted-stock.3mf", true);
    assert_eq!(stock, plain, "the stock feature filaments leave the paint alone");
}

/// The mesh of a box from `lo` to `hi` in a 3MF's own markup, with its front (-y) face painted in filament 4 when
/// `painted`.
fn box_mesh(lo: [i32; 3], hi: [i32; 3], painted: bool) -> String {
    use std::fmt::Write as _;
    let ([x0, y0, z0], [x1, y1, z1]) = (lo, hi);
    let v = [
        [x0, y0, z0],
        [x1, y0, z0],
        [x1, y1, z0],
        [x0, y1, z0],
        [x0, y0, z1],
        [x1, y0, z1],
        [x1, y1, z1],
        [x0, y1, z1],
    ];
    let t: [([u8; 3], bool); 12] = [
        ([0, 2, 1], false),
        ([0, 3, 2], false),
        ([4, 5, 6], false),
        ([4, 6, 7], false),
        ([0, 1, 5], true),
        ([0, 5, 4], true),
        ([1, 2, 6], false),
        ([1, 6, 5], false),
        ([2, 3, 7], false),
        ([2, 7, 6], false),
        ([3, 0, 4], false),
        ([3, 4, 7], false),
    ];
    let mut vertices = String::new();
    for [x, y, z] in v {
        let _ = write!(vertices, r#"<vertex x="{x}" y="{y}" z="{z}"/>"#);
    }
    let mut triangles = String::new();
    for ([a, b, c], front) in t {
        let paint = if painted && front {
            r#" paint_color="1C""#
        } else {
            ""
        };
        let _ = write!(triangles, r#"<triangle v1="{a}" v2="{b}" v3="{c}"{paint}/>"#);
    }
    format!("<mesh><vertices>{vertices}</vertices><triangles>{triangles}</triangles></mesh>")
}

/// Where a case of the painted box sets its per-feature filaments: on the object, on a modifier part over the right
/// half of the box (x 0 to 20 mm, through its whole height and past its front and back), or in a height range of the
/// object (`Metadata/layer_config_ranges.xml`, from and to z in mm).
#[derive(Clone, Copy)]
enum Own<'a> {
    Object(&'a [(&'a str, &'a str)]),
    Modifier(&'a [(&'a str, &'a str)]),
    Range(f64, f64, &'a [(&'a str, &'a str)]),
}

/// A 30 x 30 x 20 mm box centered on a Bambu Studio 2.8 project's bed, on filament `slot`, with its front (-y) face
/// painted in filament 4 when `painted`, `settings` as the project's settings and `own` as its own.
fn bambu_box_3mf(painted: bool, settings: &serde_json::Value, slot: u8, own: Own<'_>) -> Vec<u8> {
    let meta = |keys: &[(&str, &str)]| -> String {
        keys.iter()
            .map(|(k, v)| [r#"<metadata key=""#, k, r#"" value=""#, v, r#""/>"#].concat())
            .collect()
    };
    let body = box_mesh([-15, -15, 0], [15, 15, 20], painted);
    let head = r#"<?xml version="1.0" encoding="UTF-8"?><model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><metadata name="Application">BambuStudio-02.08.02.61</metadata>"#;
    let item = r#"transform="1 0 0 0 1 0 0 0 1 128 128 0""#;
    let (model, objects) = if let Own::Modifier(keys) = own {
        let modifier = box_mesh([0, -20, -1], [20, 20, 21], false);
        let ident = "1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 1";
        (
            format!(
                r#"{head}<resources><object id="1" type="model">{body}</object><object id="2" type="model">{modifier}</object><object id="3" type="model"><components><component objectid="1"/><component objectid="2"/></components></object></resources><build><item objectid="3" {item}/></build></model>"#
            ),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><config><object id="3"><metadata key="name" value="box"/><metadata key="extruder" value="{slot}"/><part id="1" subtype="normal_part"><metadata key="name" value="body"/><metadata key="matrix" value="{ident}"/></part><part id="2" subtype="modifier_part"><metadata key="name" value="modifier"/><metadata key="matrix" value="{ident}"/>{}</part></object></config>"#,
                meta(keys)
            ),
        )
    } else {
        let keys = match own {
            Own::Object(keys) => keys,
            _ => &[],
        };
        (
            format!(
                r#"{head}<resources><object id="1" type="model">{body}</object></resources><build><item objectid="1" {item}/></build></model>"#
            ),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><config><object id="1"><metadata key="name" value="box"/><metadata key="extruder" value="{slot}"/>{}</object></config>"#,
                meta(keys)
            ),
        )
    };
    let settings = settings.to_string();
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("3D/3dmodel.model", model.as_bytes()),
        ("Metadata/project_settings.config", settings.as_bytes()),
        ("Metadata/model_settings.config", objects.as_bytes()),
    ];
    // As Bambu Studio writes a range: the layer height first (the project's, unless the case sets its own), then the
    // range's own keys.
    let ranges = match own {
        Own::Range(z0, z1, keys) => {
            let height = if keys.iter().any(|(k, _)| *k == "layer_height") {
                ""
            } else {
                r#"<option opt_key="layer_height">0.2</option>"#
            };
            let options: String = keys
                .iter()
                .map(|(k, v)| [r#"<option opt_key=""#, k, r#"">"#, v, "</option>"].concat())
                .collect();
            format!(
                r#"<?xml version="1.0" encoding="utf-8"?><objects><object id="1"><range min_z="{z0}" max_z="{z1}">{height}{options}</range></object></objects>"#
            )
        }
        _ => String::new(),
    };
    if !ranges.is_empty() {
        entries.push(("Metadata/layer_config_ranges.xml", ranges.as_bytes()));
    }
    zip(&entries)
}

/// The project settings of the painted box: Bambu Studio's 0.20 mm Standard on a P1S with four filaments, and
/// `extra`.
fn box_settings(extra: &serde_json::Value) -> serde_json::Value {
    let mut settings = serde_json::json!({"printer_model": "Bambu Lab P1S",
        "filament_colour": ["#FFFFFF", "#FF0000", "#00A0FF", "#202020"], "nozzle_temperature": ["220", "220", "220", "220"],
        "enable_prime_tower": "1", "brim_width": "0", "layer_height": "0.2", "initial_layer_print_height": "0.2",
        // Bambu Studio's 0.20 mm Standard shells and infill, so the layers with each feature are Studio's.
        "top_shell_layers": "5", "top_shell_thickness": "1", "bottom_shell_layers": "3",
        "sparse_infill_density": "15%", "sparse_infill_pattern": "grid"});
    settings
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    settings
}

/// Slices a project with `sx slice`, and returns its G-code.
fn slice_project(dir: &std::path::Path, name: &str, bytes: &[u8]) -> String {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    let out = sx().arg("slice").arg(&path).args(["-o", "-"]).output().unwrap();
    assert!(
        out.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The filaments (1-based) the lines of `feature` print with on each side of x = `split` (bed coordinates): below it
/// and at or above it. G-code of one filament selects none, so lines before any tool change count as filament 1.
fn sides(gcode: &str, feature: &str, split: f64) -> [std::collections::BTreeSet<u8>; 2] {
    let (mut tool, mut here) = (0u8, false);
    let mut on: [std::collections::BTreeSet<u8>; 2] = Default::default();
    for l in gcode.lines() {
        if let Some(n) = l
            .strip_prefix('T')
            .and_then(|t| t.split_whitespace().next())
            .and_then(|n| n.parse::<u8>().ok())
        {
            tool = n;
        } else if let Some(f) = l.strip_prefix("; FEATURE: ").or_else(|| l.strip_prefix(";TYPE:")) {
            here = f.trim() == feature;
        } else if here && l.starts_with("G1 ") && l.contains(" E") {
            let x = l
                .split_whitespace()
                .find_map(|w| w.strip_prefix('X'))
                .and_then(|x| x.parse::<f64>().ok());
            if let Some(x) = x {
                on[usize::from(x >= split)].insert(tool + 1);
            }
        }
    }
    on
}

/// A modifier part with a wall filament of its own prints the object's walls inside it on that filament, painted or
/// not: Bambu Studio's key and ours alike. Its walls used to join the walls of the rest of the object, which printed
/// them all on the object's filament.
#[test]
fn a_modifiers_wall_filament_prints_the_walls_inside_it() {
    let dir = temp_dir(format!("sx-cli-modifier-walls-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let settings = box_settings(&serde_json::json!({}));
    for (name, keys) in [
        ("bambu", &[("wall_filament", "3")][..]),
        (
            "ours",
            &[("outer_wall_filament_id", "3"), ("inner_wall_filament_id", "3")][..],
        ),
    ] {
        let gcode = slice_project(
            &dir,
            &format!("{name}.3mf"),
            &bambu_box_3mf(false, &settings, 1, Own::Modifier(keys)),
        );
        for feature in ["Outer wall", "Inner wall"] {
            // The modifier starts at x 128 on the bed, where the walls of both sides end half a line width away.
            let [left, right] = sides(&gcode, feature, 128.0);
            assert_eq!(left, [1].into(), "{name}: {feature} left of the modifier");
            assert!(
                right.contains(&3),
                "{name}: {feature} inside the modifier: {right:?}"
            );
        }
        let (changes, _) = changes_and_tools(&gcode, "Outer wall");
        assert!(changes > 0, "{name}: no filament changes");
        assert_eq!(
            sides(&gcode, "Sparse infill", 128.0),
            [[1].into(), [1].into()],
            "{name}: the infill stays on the object's filament"
        );
    }
}

/// A modifier part with a filament of its own (`extruder`) and nothing else prints the region inside it on that
/// filament, as the slicer that wrote the file does; a feature filament the modifier also sets keeps its feature.
#[test]
fn a_modifiers_own_filament_prints_the_region_inside_it() {
    let dir = temp_dir(format!("sx-cli-modifier-filament-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let settings = box_settings(&serde_json::json!({}));
    for (name, keys, wall) in [
        ("alone", &[("extruder", "2")][..], 2),
        ("with-walls", &[("extruder", "2"), ("wall_filament", "3")][..], 3),
    ] {
        let gcode = slice_project(
            &dir,
            &format!("{name}.3mf"),
            &bambu_box_3mf(false, &settings, 1, Own::Modifier(keys)),
        );
        for (feature, inside) in [
            ("Outer wall", wall),
            ("Sparse infill", 2),
            ("Internal solid infill", 2),
            ("Top surface", 2),
        ] {
            let [left, right] = sides(&gcode, feature, 128.0);
            assert_eq!(left, [1].into(), "{name}: {feature} left of the modifier");
            assert!(
                right.contains(&inside),
                "{name}: {feature} inside the modifier: {right:?}"
            );
        }
    }
}

/// The filaments (1-based) the lines of `feature` print with in the layers whose middle lies in `lo..hi` mm, and in the
/// other layers. G-code of one filament selects none, so lines before any tool change count as filament 1.
fn in_heights(gcode: &str, feature: &str, lo: f64, hi: f64) -> [std::collections::BTreeSet<u8>; 2] {
    let (mut tool, mut here, mut inside) = (0u8, false, false);
    let mut on: [std::collections::BTreeSet<u8>; 2] = Default::default();
    for l in gcode.lines() {
        if let Some(n) = l
            .strip_prefix('T')
            .and_then(|t| t.split_whitespace().next())
            .and_then(|n| n.parse::<u8>().ok())
        {
            tool = n;
        } else if let Some(z) = l
            .strip_prefix("; Z_HEIGHT:")
            .and_then(|z| z.trim().parse::<f64>().ok())
        {
            // The layers are 0.2 mm; a layer is cut at its middle.
            inside = (lo..hi).contains(&(z - 0.1));
        } else if let Some(f) = l.strip_prefix("; FEATURE: ").or_else(|| l.strip_prefix(";TYPE:")) {
            here = f.trim() == feature;
        } else if here && l.starts_with("G1 ") && l.contains(" E") && (l.contains(" X") || l.contains(" Y")) {
            on[usize::from(!inside)].insert(tool + 1);
        }
    }
    on
}

/// A height range of a project's object (`Metadata/layer_config_ranges.xml`) with a wall filament of its own prints
/// the object's walls in its heights on that filament, with `sx slice project.3mf` and with a request whose mesh is the
/// project. The range's own layer height, the same as the project's, gets no note, and a key a range cannot change is
/// named.
#[test]
fn a_height_ranges_wall_filament_prints_the_walls_in_its_heights() {
    let dir = temp_dir(format!("sx-cli-range-walls-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let settings = box_settings(&serde_json::json!({}));
    let project = bambu_box_3mf(
        false,
        &settings,
        1,
        Own::Range(
            8.0,
            14.0,
            &[("wall_filament", "3"), ("sparse_infill_density", "40%")],
        ),
    );
    let path = dir.join("range.3mf");
    std::fs::write(&path, &project).unwrap();
    let out = sx().arg("slice").arg(&path).args(["-o", "-"]).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{err}");
    let cli = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        err.contains("sparse_infill_density is not applied by this engine (height range)"),
        "{err}"
    );
    assert!(!err.contains("layer_height is not applied"), "{err}");
    let out_dir = dir.join("out");
    let request = dir.join("request.json");
    let req = serde_json::json!({
        "schemaVersion": 1,
        "meshes": {"p": path},
        "plate": {"objects": [{"id": "p", "mesh": "p"}]},
        "config": settings,
        "options": {"emitGcode": true},
    });
    std::fs::write(&request, req.to_string()).unwrap();
    let out = sx()
        .args(["slice", "--request"])
        .arg(&request)
        .arg("--out-dir")
        .arg(&out_dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let via_request = std::fs::read_to_string(out_dir.join("slice.gcode")).unwrap();
    for (name, gcode) in [("sx slice", &cli), ("request", &via_request)] {
        for feature in ["Outer wall", "Inner wall"] {
            assert_eq!(
                in_heights(gcode, feature, 8.0, 14.0),
                [[3].into(), [1].into()],
                "{name}: {feature} in and out of the range"
            );
        }
        assert_eq!(
            in_heights(gcode, "Sparse infill", 8.0, 14.0),
            [[1].into(), [1].into()],
            "{name}: the infill stays on the object's filament"
        );
        // One change on each of the 30 layers in it: a layer starts on the filament the layer below ended on.
        assert_eq!(changes_and_tools(gcode, "Outer wall").0, 30, "{name}");
    }
}

/// The tops of a G-code's layers (`; Z_HEIGHT:`), mm.
fn z_heights(gcode: &str) -> Vec<f64> {
    gcode
        .lines()
        .filter_map(|l| l.strip_prefix("; Z_HEIGHT:"))
        .filter_map(|z| z.trim().parse().ok())
        .collect()
}

/// A height range's own layer height plans the layers, as the app plans them: on the 20 mm box at 0.2 mm, a range of
/// 0.1 mm layers from 5 to 10 mm gives 0.2 mm layers up to 5 mm, 0.1 mm layers from there to 10 mm and 0.2 mm layers
/// to the top, 125 in all, with `sx slice project.3mf`, with a request whose mesh is the project and with the app's
/// request for it (the range's layer height in `options.heightRanges`). They are the layers of a request that sends
/// the tops the app planned for the same project before (`options.layerTopsMm`), and the range's layer height gets
/// no note.
#[test]
fn a_height_ranges_layer_height_plans_the_layers_as_the_app_does() {
    let dir = temp_dir(format!("sx-cli-range-layer-height-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let settings = box_settings(&serde_json::json!({"enable_prime_tower": "0"}));
    let path = dir.join("range.3mf");
    std::fs::write(
        &path,
        bambu_box_3mf(
            false,
            &settings,
            1,
            Own::Range(5.0, 10.0, &[("layer_height", "0.1")]),
        ),
    )
    .unwrap();
    let out = sx().arg("slice").arg(&path).args(["-o", "-"]).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{err}");
    assert!(!err.contains("layer_height is not applied"), "{err}");
    assert!(!err.contains("layer height"), "{err}");
    let cli = z_heights(&String::from_utf8_lossy(&out.stdout));
    // The app's tops for this project: every 0.2 mm to 5, every 0.1 mm to 10, every 0.2 mm to 20.
    let every = |from: u32, to: u32, step: u32| {
        (from / step + 1..=to / step).map(move |i| f64::from(i * step) / 100.0)
    };
    let app: Vec<f64> = every(0, 500, 20)
        .chain(every(500, 1000, 10))
        .chain(every(1000, 2000, 20))
        .collect();
    assert_eq!(app.len(), 125);
    let near =
        |a: &[f64], b: &[f64]| a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6);
    assert!(near(&cli, &app), "sx slice: {cli:?}");
    let steps: Vec<f64> = cli
        .windows(2)
        .map(|w| ((w[1] - w[0]) * 1000.0).round() / 1000.0)
        .collect();
    // A layer's height is the range's when its bottom lies in it.
    for (i, step) in steps.iter().enumerate() {
        let bottom = cli[i];
        let want = if (5.0 - 1e-6..10.0 - 1e-6).contains(&bottom) {
            0.1
        } else {
            0.2
        };
        assert!((step - want).abs() < 1e-9, "layer from {bottom} mm is {step} mm");
    }
    // A request whose mesh is the project, the app's request (the range's layer height by height), and one that sends
    // the app's former tops for the project without its ranges.
    let plain = dir.join("plain.3mf");
    std::fs::write(&plain, bambu_box_3mf(false, &settings, 1, Own::Object(&[]))).unwrap();
    for (name, mesh, options) in [
        ("project", &path, serde_json::json!({"emitGcode": true})),
        (
            "app ranges",
            &plain,
            serde_json::json!({"emitGcode": true, "heightRanges": [
                {"zFromMm": 5.0, "zToMm": 10.0, "settings": {"layer_height": 0.1}, "objects": ["p"]}
            ]}),
        ),
        (
            "app tops",
            &plain,
            serde_json::json!({"emitGcode": true, "layerTopsMm": app}),
        ),
    ] {
        let out_dir = dir.join(name.replace(' ', "-"));
        let request = dir.join(format!("{}.json", name.replace(' ', "-")));
        let req = serde_json::json!({
            "schemaVersion": 1,
            "meshes": {"p": mesh},
            "plate": {"objects": [{"id": "p", "mesh": "p"}]},
            "config": settings,
            "options": options,
        });
        std::fs::write(&request, req.to_string()).unwrap();
        let out = sx()
            .args(["slice", "--request"])
            .arg(&request)
            .arg("--out-dir")
            .arg(&out_dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let gcode = std::fs::read_to_string(out_dir.join("slice.gcode")).unwrap();
        assert!(near(&z_heights(&gcode), &app), "{name}: {:?}", z_heights(&gcode));
    }
}

/// Bambu Studio's per-feature filament names on an object, on a modifier or on a request's object print (the tests
/// above), so no note calls them not applied. A key the engine does not read still gets one.
#[test]
fn applied_feature_filament_names_get_no_not_applied_note() {
    let dir = temp_dir(format!("sx-cli-feature-notes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let settings = box_settings(&serde_json::json!({}));
    let own: &[(&str, &str)] = &[
        ("wall_filament", "2"),
        ("sparse_infill_filament", "3"),
        ("outer_wall_filament_id", "2"),
        ("no_such_key", "1"),
    ];
    for (name, own) in [("object", Own::Object(own)), ("modifier", Own::Modifier(own))] {
        let path = dir.join(format!("{name}.3mf"));
        std::fs::write(&path, bambu_box_3mf(false, &settings, 1, own)).unwrap();
        let out = sx().arg("slice").arg(&path).args(["-o", "-"]).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{name}: {err}");
        assert!(!err.contains("filament is not applied"), "{name}: {err}");
        assert!(!err.contains("filament_id is not applied"), "{name}: {err}");
        assert!(
            err.contains("no_such_key is not applied by this engine (project part or object setting)"),
            "{name}: {err}"
        );
    }
    let mesh = dir.join("box.3mf");
    std::fs::write(&mesh, bambu_box_3mf(false, &settings, 1, Own::Object(&[]))).unwrap();
    let request = dir.join("request.json");
    let req = serde_json::json!({
        "schemaVersion": 1,
        "meshes": {"p": mesh},
        "plate": {"objects": [{"id": "p", "mesh": "p",
            "settings": {"wall_filament": "2", "inner_wall_filament_id": 3, "no_such_key": 1}}]},
        "config": settings,
        "options": {"emitGcode": false},
    });
    std::fs::write(&request, req.to_string()).unwrap();
    let out = sx()
        .args(["slice", "--request"])
        .arg(&request)
        .arg("--out-dir")
        .arg(dir.join("out"))
        .output()
        .unwrap();
    let text = [out.stdout.as_slice(), out.stderr.as_slice()].concat();
    let text = String::from_utf8_lossy(&text);
    assert!(out.status.success(), "{text}");
    assert!(!text.contains("filament is not applied"), "{text}");
    assert!(!text.contains("filament_id is not applied"), "{text}");
    assert!(
        text.contains("no_such_key is not applied by this engine (object setting)"),
        "{text}"
    );
}

/// A case of [`painted_facets_win_over_the_feature_filaments_as_bambu_studio_prints_them`]: its name, whether the box is
/// painted, the object's filament, the project's keys, the box's own keys and Bambu Studio's tool changes.
type PaintCase<'a> = (&'a str, bool, u8, serde_json::Value, Own<'a>, usize);

/// The cases of [`painted_facets_win_over_the_feature_filaments_as_bambu_studio_prints_them`].
#[allow(clippy::too_many_lines, reason = "a table of cases")]
fn paint_cases() -> Vec<PaintCase<'static>> {
    let all = |v: &str| serde_json::json!({"wall_filament": v, "sparse_infill_filament": v, "solid_infill_filament": v});
    let none = serde_json::json!({});
    vec![
        ("a", true, 1, none.clone(), Own::Object(&[]), 98),
        ("b", true, 1, all("1"), Own::Object(&[]), 98),
        ("b-x3", true, 3, all("1"), Own::Object(&[]), 98),
        (
            "c",
            true,
            1,
            serde_json::json!({"wall_filament": "2"}),
            Own::Object(&[]),
            98,
        ),
        (
            "d",
            true,
            1,
            serde_json::json!({"sparse_infill_filament": "3"}),
            Own::Object(&[]),
            98,
        ),
        (
            "e",
            true,
            1,
            none.clone(),
            Own::Object(&[("wall_filament", "2")]),
            198,
        ),
        (
            "e1-x3",
            true,
            3,
            none.clone(),
            Own::Object(&[("wall_filament", "1")]),
            198,
        ),
        (
            "e-all",
            true,
            1,
            none.clone(),
            Own::Object(&[
                ("wall_filament", "2"),
                ("sparse_infill_filament", "3"),
                ("solid_infill_filament", "2"),
            ]),
            190,
        ),
        (
            "f",
            true,
            1,
            none.clone(),
            Own::Range(8.0, 14.0, &[("wall_filament", "3")]),
            128,
        ),
        (
            "f1-x3",
            true,
            3,
            none.clone(),
            Own::Range(8.0, 14.0, &[("wall_filament", "1")]),
            128,
        ),
        (
            "f2",
            true,
            1,
            none.clone(),
            Own::Modifier(&[("wall_filament", "3")]),
            198,
        ),
        (
            "uc",
            false,
            1,
            serde_json::json!({"wall_filament": "2"}),
            Own::Object(&[]),
            0,
        ),
        (
            "ue",
            false,
            1,
            none.clone(),
            Own::Object(&[("wall_filament", "2")]),
            100,
        ),
        (
            "ue1-x3",
            false,
            3,
            none.clone(),
            Own::Object(&[("wall_filament", "1")]),
            100,
        ),
        (
            "ue0-x3",
            false,
            3,
            none,
            Own::Object(&[("wall_filament", "0")]),
            0,
        ),
    ]
}

/// Painted facets against the per-feature filaments, on a box with its front face painted in filament 4 (and the same
/// box unpainted), with the tool changes Bambu Studio 2.8 makes for each (its walls, sparse infill and solid infill in
/// the painted part print with the paint's filament in every case):
/// - paint always wins: the painted regions keep their filament whatever the project, the object, a modifier or a
///   height range asks for;
/// - the project's own `wall_filament`, `sparse_infill_filament` and `solid_infill_filament` print on nothing, "1" and
///   others alike;
/// - the object's own move the unpainted regions' features, where "1" is filament 1 and "0" the object's own; a
///   modifier's and a height range's do the same inside its volume or its heights.
#[test]
fn painted_facets_win_over_the_feature_filaments_as_bambu_studio_prints_them() {
    let dir = temp_dir(format!("sx-cli-paint-features-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, painted, slot, project, own, studio) in paint_cases() {
        let gcode = slice_project(
            &dir,
            &format!("{name}.3mf"),
            &bambu_box_3mf(painted, &box_settings(&project), slot, own),
        );
        let (changes, walls) = changes_and_tools(&gcode, "Outer wall");
        assert_eq!(changes, studio, "{name}: walls on {walls:?}");
        if painted {
            assert!(
                walls.contains(&4),
                "{name}: the painted walls print with the paint: {walls:?}"
            );
        }
    }
}

/// `sx slice project.3mf --plate 1` slices a plate's build items as objects of their own, as `sx slice --request`
/// does. Printed by object, two boxes on two filaments change filament once, between the boxes, and need no prime
/// tower even though the project turns it on and stands it between them; one merged mesh would change filament on
/// every layer and print a tower. A `--config` file keeps that.
#[test]
fn a_by_object_project_plate_changes_filament_between_its_objects() {
    let dir = temp_dir(format!("sx-cli-by-object-plate-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let settings = serde_json::json!({
        "print_sequence": "by object", "enable_prime_tower": "1", "wipe_tower_x": ["110"], "wipe_tower_y": ["100"],
        "filament_colour": ["#ff0000", "#00ff00"], "nozzle_temperature": ["220", "225"],
        "layer_height": "0.2", "initial_layer_print_height": "0.2", "brim_width": "0", "skirt_loops": "0"
    });
    let project = dir.join("two.3mf");
    std::fs::write(&project, bambu_two_boxes_3mf(&settings)).unwrap();
    let preset = dir.join("preset.json");
    std::fs::write(&preset, r#"{"wall_loops": 3}"#).unwrap();
    for extra in [&[][..], &["--config", preset.to_str().unwrap()][..]] {
        let out = sx()
            .arg("slice")
            .arg(&project)
            .args(["--plate", "1"])
            .args(extra)
            .args(["-o", "-"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{extra:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        // 50 layers of the tall box, then 20 of the short one
        assert_eq!(layers(&out.stderr), 70, "{extra:?}");
        let gcode = String::from_utf8_lossy(&out.stdout);
        assert!(
            !gcode.contains("; FEATURE: Prime tower"),
            "{extra:?}: a prime tower was printed"
        );
        assert_eq!(
            changes_and_tools(&gcode, "Outer wall"),
            (1, [1, 2].into()),
            "{extra:?}"
        );
    }
}

/// A project whose `project_settings.config` is not JSON still slices: an empty one as a plain 3MF, JSON after a byte
/// order mark with its own settings, and INI style lines or a damaged file with the defaults and a note saying the
/// settings were left out. `--strict` refuses those, and `sx metadata` gives the reason.
#[test]
fn a_project_whose_settings_are_not_json_still_slices() {
    let dir = temp_dir(format!("sx-cli-project-not-json-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let json = b"{\"layer_height\": \"0.3\", \"initial_layer_print_height\": \"0.3\"}\n";
    let bom = [&b"\xEF\xBB\xBF"[..], json].concat();
    let ini = b"; an older export\n\nlayer_height = 0.3\ninitial_layer_print_height = 0.3\nnozzle_diameter = 0.4,0.4\n";
    let run = |name: &str, settings: Option<&[u8]>, extra: &[&str]| {
        let path = dir.join(name);
        std::fs::write(&path, box_3mf_raw(settings, &[])).unwrap();
        sx().arg("slice")
            .arg(&path)
            .args(["-o", "-"])
            .args(extra)
            .output()
            .unwrap()
    };
    let ok = |name: &str, settings: Option<&[u8]>| {
        let out = run(name, settings, &[]);
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{name}: {err}");
        (layers(&out.stderr), err)
    };
    let (plain, _) = ok("plain.3mf", None);
    for (name, blank) in [("empty.3mf", &b""[..]), ("blank.3mf", b" \r\n\t\n")] {
        let (n, err) = ok(name, Some(blank));
        assert_eq!(n, plain, "{name}: {err}");
        assert!(!err.contains("left out"), "{name}: {err}");
    }
    assert_eq!(ok("bom.3mf", Some(&bom)).0, 33);
    let (n, err) = ok("ini.3mf", Some(ini));
    assert_eq!(n, plain, "{err}");
    assert!(
        err.contains(
            "ini.3mf: Metadata/project_settings.config holds INI style settings (key = value lines), not JSON, so the \
             project's print settings were left out"
        ),
        "{err}"
    );
    let (n, err) = ok("cut.3mf", Some(&json[..30]));
    assert_eq!(n, plain, "{err}");
    assert!(
        err.contains("cut.3mf: Metadata/project_settings.config is not JSON (EOF while parsing"),
        "{err}"
    );
    let strict = run("ini.3mf", Some(ini), &["--strict"]);
    let err = String::from_utf8_lossy(&strict.stderr);
    assert_eq!(strict.status.code(), Some(3), "{err}");
    assert!(
        err.contains("--strict") && err.contains("INI style settings"),
        "{err}"
    );
    let meta = sx().arg("metadata").arg(dir.join("ini.3mf")).output().unwrap();
    assert!(meta.status.success(), "{}", String::from_utf8_lossy(&meta.stderr));
    let v: serde_json::Value = serde_json::from_slice(&meta.stdout).unwrap();
    assert!(v.get("projectSettings").is_none(), "{v}");
    assert!(
        v["settingsSkipped"]
            .as_str()
            .is_some_and(|s| s.contains("INI style settings")),
        "{v}"
    );
}

/// The prime tower's width and depth on layer 10 of a box on an A1 tower (type 1) with its infill in a second
/// filament, so every layer purges on the tower: the box as a project `app` wrote with `extra` in its settings, sliced
/// with `config` as its `--config` preset when given.
fn rib_tower(
    dir: &Path,
    name: &str,
    app: Option<&str>,
    extra: &serde_json::Value,
    config: Option<&serde_json::Value>,
) -> [f64; 2] {
    rib_tower_with(dir, name, app, extra, config, &[])
}

/// The settings [`rib_tower`] slices with, `extra` over them.
fn tower_settings(extra: &serde_json::Value) -> serde_json::Value {
    let mut s = serde_json::json!({
        "printer_model": "Bambu Lab A1",
        "sparse_infill_filament_id": "2",
        "enable_prime_tower": "1",
        "prime_tower_auto_position": "0",
        "wipe_tower_x": ["15"],
        "wipe_tower_y": ["220"],
        "prime_tower_width": "35",
        "prime_tower_brim_width": "0",
    });
    if let (Some(o), Some(e)) = (s.as_object_mut(), extra.as_object()) {
        o.extend(e.clone());
    }
    s
}

/// [`rib_tower`] with more files in the project, such as its `Metadata/model_settings.config`.
fn rib_tower_with(
    dir: &Path,
    name: &str,
    app: Option<&str>,
    extra: &serde_json::Value,
    config: Option<&serde_json::Value>,
    files: &[(&str, &str)],
) -> [f64; 2] {
    let path = dir.join(format!("{name}.3mf"));
    let text = tower_settings(extra).to_string();
    std::fs::write(&path, box_3mf_by(app, Some(text.as_bytes()), files)).unwrap();
    let mut cmd = sx();
    cmd.arg("slice").arg(&path).args(["-o", "-"]);
    if let Some(c) = config {
        let preset = dir.join(format!("{name}-preset.json"));
        std::fs::write(&preset, c.to_string()).unwrap();
        cmd.arg("--config").arg(&preset);
    }
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    tower_size(name, &String::from_utf8_lossy(&out.stdout))
}

/// The prime tower's width and depth on layer 10 of `gcode`.
fn tower_size(name: &str, gcode: &str) -> [f64; 2] {
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    let (mut layer, mut on) = (0, false);
    for l in gcode.lines() {
        if l == "; CHANGE_LAYER" {
            layer += 1;
        } else if let Some(f) = l.strip_prefix("; FEATURE: ") {
            on = f == "Prime tower";
        } else if on && layer == 10 && l.starts_with("G1 X") && l.contains(" E") && !l.contains(" E-") {
            let at = |axis: char| {
                l.split(' ')
                    .find_map(|w| w.strip_prefix(axis))
                    .and_then(|v| v.parse::<f64>().ok())
            };
            if let (Some(x), Some(y)) = (at('X'), at('Y')) {
                lo = [lo[0].min(x), lo[1].min(y)];
                hi = [hi[0].max(x), hi[1].max(y)];
            }
        }
    }
    assert!(hi[0] > lo[0], "{name}: no prime tower on layer 10");
    [hi[0] - lo[0], hi[1] - lo[1]]
}

/// The rib wall's tower is square; the plain one is `prime_tower_width` wide and as deep as its purges.
fn is_rib([w, d]: [f64; 2]) -> bool {
    (w - d).abs() < 1.0 && w < 30.0
}

fn is_plain([w, d]: [f64; 2]) -> bool {
    w > 30.0 && d < w - 10.0
}

/// Two footprints the same to a micron (the G-code writes 3 decimals).
fn same_size(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6
}

/// Bambu Studio turns the prime tower's rib wall on and off with `prime_tower_rib_wall`, and its project saved
/// before that switch existed means the rib wall, that app's default. A project of another app with neither the
/// switch nor `wipe_tower_wall_type` keeps the engine's plain wall.
#[test]
fn a_projects_rib_wall_switch_picks_its_prime_tower_wall() {
    let dir = temp_dir(format!("sx-cli-project-rib-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let tower = |app: &str, rib: Option<&str>| {
        let extra = rib.map_or_else(
            || serde_json::json!({}),
            |r| serde_json::json!({"prime_tower_rib_wall": r}),
        );
        rib_tower(
            &dir,
            &format!("{app}-{}", rib.unwrap_or("none")),
            Some(app),
            &extra,
            None,
        )
    };
    for app in ["BambuStudio-02.03.00.70", "OrcaSlicer-2.3.1"] {
        let on = tower(app, Some("1"));
        assert!(is_rib(on), "{app} switch on: {on:?}");
        let off = tower(app, Some("0"));
        assert!(is_plain(off), "{app} switch off: {off:?}");
    }
    let bambu = tower("BambuStudio-02.03.00.70", None);
    assert!(
        is_rib(bambu),
        "a Bambu Studio project without the switch: {bambu:?}"
    );
    let orca = tower("OrcaSlicer-2.3.1", None);
    assert!(
        is_plain(orca),
        "an OrcaSlicer project without the switch: {orca:?}"
    );
}

/// The `M204 S` values of the first layer's travels in a project that `app` wrote with `settings`, and the header's
/// `initial_layer_travel_acceleration` line (Bambu Lab printers' headers list the settings).
fn first_layer_travel_accels(
    dir: &Path,
    name: &str,
    app: Option<&str>,
    settings: &serde_json::Value,
) -> (Vec<String>, String) {
    let path = dir.join(format!("{name}.3mf"));
    let text = settings.to_string();
    std::fs::write(&path, box_3mf_by(app, Some(text.as_bytes()), &[])).unwrap();
    let out = sx().arg("slice").arg(&path).args(["-o", "-"]).output().unwrap();
    assert!(
        out.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let gcode = String::from_utf8_lossy(&out.stdout).into_owned();
    let header = gcode
        .lines()
        .find(|l| l.starts_with("; initial_layer_travel_acceleration = "))
        .unwrap_or_default()
        .to_owned();
    let (mut layer, mut accel, mut seen) = (0, String::new(), Vec::new());
    for l in gcode.lines() {
        // Bambu Lab printers mark a layer `; CHANGE_LAYER`, others `;LAYER_CHANGE`.
        if l == "; CHANGE_LAYER" || l == ";LAYER_CHANGE" {
            layer += 1;
        } else if let Some(a) = l.strip_prefix("M204 S") {
            a.clone_into(&mut accel);
        } else if layer == 1 && l.starts_with("G0 X") && !seen.contains(&accel) {
            seen.push(accel.clone());
        }
    }
    (seen, header)
}

/// A Bambu Studio project without `initial_layer_travel_acceleration` travels the first layer at 500 mm/s2, as Bambu
/// Studio reads the missing key; with the key, its value; a project from another app keeps the travel acceleration.
#[test]
fn a_bambu_studio_project_without_first_layer_travel_acceleration_travels_at_500() {
    let dir = temp_dir(format!("sx-cli-first-travel-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let settings = |extra: serde_json::Value| {
        let mut s = serde_json::json!({
            "printer_model": "Bambu Lab A1",
            "gcode_flavor": "marlin",
            "default_acceleration": ["6000"],
            "initial_layer_acceleration": ["1500"],
            "outer_wall_acceleration": ["5000"],
            "travel_acceleration": ["10000"],
        });
        if let (Some(o), Some(e)) = (s.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        s
    };
    let bambu = Some("BambuStudio-02.03.00.70");
    let (unset, header) =
        first_layer_travel_accels(&dir, "bambu-unset", bambu, &settings(serde_json::json!({})));
    assert_eq!(unset, ["500"], "{header}");
    assert_eq!(header, "; initial_layer_travel_acceleration = 500");
    let (set, _) = first_layer_travel_accels(
        &dir,
        "bambu-set",
        bambu,
        &settings(serde_json::json!({"initial_layer_travel_acceleration": ["6000"]})),
    );
    assert_eq!(set, ["6000"]);
    // Another app's project, on another printer or none named: the travel acceleration, as before.
    let generic = settings(serde_json::json!({"printer_model": "Generic Marlin"}));
    for (name, app) in [("orca", Some("OrcaSlicer-2.3.1")), ("none", None)] {
        let (travel, _) = first_layer_travel_accels(&dir, name, app, &generic);
        assert_eq!(travel, ["10000"], "{name}");
    }
}

/// The printer maker's app prints internal bridges at the bridge speed and its presets have no `internal_bridge_speed`:
/// its project without the key gets 100 percent, one with the key keeps it, and another app's project keeps our
/// default (150 percent).
#[test]
fn a_bambu_studio_project_without_internal_bridge_speed_bridges_at_the_bridge_speed() {
    let dir = temp_dir(format!("sx-cli-internal-bridge-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let header = |name: &str, app: Option<&str>, extra: serde_json::Value| {
        let mut s = serde_json::json!({"printer_model": "Bambu Lab A1", "gcode_flavor": "marlin", "bridge_speed": ["50"]});
        if let (Some(o), Some(e)) = (s.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        let path = dir.join(format!("{name}.3mf"));
        std::fs::write(&path, box_3mf_by(app, Some(s.to_string().as_bytes()), &[])).unwrap();
        let out = sx().arg("slice").arg(&path).args(["-o", "-"]).output().unwrap();
        assert!(
            out.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .find(|l| l.starts_with("; internal_bridge_speed = "))
            .unwrap_or_default()
            .to_owned()
    };
    let bambu = Some("BambuStudio-02.03.00.70");
    assert_eq!(
        header("ib-unset", bambu, serde_json::json!({})),
        "; internal_bridge_speed = 100%"
    );
    assert_eq!(
        header(
            "ib-set",
            bambu,
            serde_json::json!({"internal_bridge_speed": ["120%"]})
        ),
        "; internal_bridge_speed = 120%"
    );
    assert_eq!(
        header("ib-orca", Some("OrcaSlicer-2.3.1"), serde_json::json!({})),
        "; internal_bridge_speed = 150%"
    );
}

/// Bambu Studio's rib keys (`prime_tower_rib_width`, and the switch) shape the tower whether they come in a project
/// or in a `--config` preset; a key under our own name keeps its value.
#[test]
fn bambu_rib_keys_shape_the_tower_from_a_project_or_a_preset() {
    let dir = temp_dir(format!("sx-cli-rib-keys-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bambu = Some("BambuStudio-02.03.00.70");
    let width = |w: &str| serde_json::json!({"prime_tower_rib_wall": "1", "prime_tower_rib_width": w});
    // From the project: narrower ribs make a smaller tower than the 8 mm default.
    let wide = rib_tower(
        &dir,
        "project-8",
        bambu,
        &serde_json::json!({"prime_tower_rib_wall": "1"}),
        None,
    );
    let narrow = rib_tower(&dir, "project-4", bambu, &width("4"), None);
    assert!(is_rib(narrow), "{narrow:?}");
    assert!(
        narrow[0] < wide[0] - 1.0,
        "rib width 4 {narrow:?} against 8 {wide:?}"
    );
    // Our own key wins over Bambu Studio's in the same settings.
    let mut ours = width("4");
    ours["wipe_tower_rib_width"] = serde_json::json!("8");
    assert!(same_size(
        rib_tower(&dir, "project-ours", bambu, &ours, None),
        wide
    ));
    // From a preset, on a project that names no app and no wall: the switch picks the wall, the width its size.
    let none = serde_json::json!({});
    let on = rib_tower(
        &dir,
        "preset-1",
        None,
        &none,
        Some(&serde_json::json!({"prime_tower_rib_wall": "1"})),
    );
    assert!(same_size(on, wide));
    let off = rib_tower(
        &dir,
        "preset-0",
        None,
        &none,
        Some(&serde_json::json!({"prime_tower_rib_wall": "0"})),
    );
    assert!(is_plain(off), "{off:?}");
    assert!(same_size(
        rib_tower(&dir, "preset-4", None, &none, Some(&width("4"))),
        narrow
    ));
    // A preset's switch also turns off the rib wall a Bambu Studio project has by default.
    let off = rib_tower(
        &dir,
        "bambu-preset-0",
        bambu,
        &none,
        Some(&serde_json::json!({"prime_tower_rib_wall": "0"})),
    );
    assert!(is_plain(off), "{off:?}");
}

/// A `Metadata/model_settings.config` that gives the box (object 1) `settings` as its own.
fn object_settings(settings: &[(&str, &str)]) -> String {
    use std::fmt::Write as _;
    let mut keys = String::new();
    for (k, v) in settings {
        let _ = write!(keys, r#"<metadata key="{k}" value="{v}"/>"#);
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><config><object id="1"><metadata key="name" value="box"/>{keys}</object></config>"#
    )
}

/// [`rib_tower`] for `sx slice --request`: the box from a project with no settings and no app, `object` as its own
/// settings, and [`rib_tower`]'s settings with `extra` over them as the request's config.
fn request_tower(dir: &Path, name: &str, extra: &serde_json::Value, object: &[(&str, &str)]) -> [f64; 2] {
    request_tower_with(
        dir,
        name,
        extra,
        object,
        &serde_json::json!({}),
        &serde_json::json!({}),
    )
    .0
}

/// [`request_tower`] with `own` as the request's own settings for the object and `options` as its options; the
/// tower and the slice's JSON result.
fn request_tower_with(
    dir: &Path,
    name: &str,
    extra: &serde_json::Value,
    object: &[(&str, &str)],
    own: &serde_json::Value,
    options: &serde_json::Value,
) -> ([f64; 2], serde_json::Value) {
    let model = dir.join(format!("{name}.3mf"));
    let settings = object_settings(object);
    let files: &[(&str, &str)] = if object.is_empty() {
        &[]
    } else {
        &[("Metadata/model_settings.config", settings.as_str())]
    };
    std::fs::write(&model, box_3mf_by(None, None, files)).unwrap();
    let req = serde_json::json!({
        "schemaVersion": 1,
        "meshes": {"box": model.display().to_string()},
        "plate": {
            "bed": {"widthMm": 256, "depthMm": 256, "heightMm": 256},
            "objects": [{"id": "box", "mesh": "box", "settings": own}],
        },
        "config": tower_settings(extra),
        "options": options,
    });
    let request = dir.join(format!("{name}.json"));
    std::fs::write(&request, req.to_string()).unwrap();
    let out_dir = dir.join(name);
    let out = sx()
        .args(["slice", "--request"])
        .arg(&request)
        .arg("--out-dir")
        .arg(&out_dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let gcode = std::fs::read(out_dir.join("slice.gcode")).unwrap();
    (
        tower_size(name, &String::from_utf8_lossy(&gcode)),
        serde_json::from_slice(&out.stdout).unwrap(),
    )
}

/// A hand-written request's config may name the rib keys as Bambu Studio does: the switch picks the tower's wall and
/// the rib width its size, and a key under our own name keeps its value.
#[test]
fn a_requests_bambu_rib_keys_shape_the_tower() {
    let dir = temp_dir(format!("sx-cli-request-rib-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let tower = |name: &str, extra: serde_json::Value| request_tower(&dir, name, &extra, &[]);
    let plain = tower("none", serde_json::json!({}));
    assert!(is_plain(plain), "no rib keys: {plain:?}");
    let wide = tower("rib-1", serde_json::json!({"prime_tower_rib_wall": 1}));
    assert!(is_rib(wide), "switch 1: {wide:?}");
    let ours = tower("ours-rib", serde_json::json!({"wipe_tower_wall_type": "rib"}));
    assert!(same_size(wide, ours), "{wide:?} against our key's {ours:?}");
    let off = tower("rib-0", serde_json::json!({"prime_tower_rib_wall": 0}));
    assert!(same_size(off, plain), "switch 0: {off:?}");
    let narrow = tower(
        "rib-1-width-4",
        serde_json::json!({"prime_tower_rib_wall": 1, "prime_tower_rib_width": 4}),
    );
    assert!(is_rib(narrow), "{narrow:?}");
    assert!(
        narrow[0] < wide[0] - 1.0,
        "rib width 4 {narrow:?} against 8 {wide:?}"
    );
    // Our own keys win over Bambu Studio's in the same config.
    let both = tower(
        "both",
        serde_json::json!({
            "prime_tower_rib_wall": 0,
            "wipe_tower_wall_type": "rib",
            "prime_tower_rib_width": 4,
            "wipe_tower_rib_width": 8,
        }),
    );
    assert!(same_size(both, wide), "{both:?} against {wide:?}");
}

/// An object's own settings in its project may name the rib keys as Bambu Studio does, in a request and in
/// `sx slice <project.3mf>`: they are the plate's settings, over the request's config or the project's.
#[test]
fn an_objects_own_bambu_rib_keys_shape_the_tower() {
    let dir = temp_dir(format!("sx-cli-object-rib-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let none = serde_json::json!({});
    let rib = serde_json::json!({"wipe_tower_wall_type": "rib"});
    let narrow_keys = [("prime_tower_rib_wall", "1"), ("prime_tower_rib_width", "4")];
    // A request: the object's switch and width over a config with neither.
    let wide = request_tower(&dir, "req-ours", &rib, &[]);
    let narrow = request_tower(&dir, "req-object-4", &none, &narrow_keys);
    assert!(is_rib(narrow), "{narrow:?}");
    assert!(
        narrow[0] < wide[0] - 1.0,
        "the object's rib width 4 {narrow:?} against 8 {wide:?}"
    );
    // The object's switch 0 turns off the rib wall the request's config asks for.
    let off = request_tower(&dir, "req-object-0", &rib, &[("prime_tower_rib_wall", "0")]);
    assert!(is_plain(off), "{off:?}");
    // A project slice: the object's settings over the project's, which name no app and no wall.
    let project = |name: &str, object: &[(&str, &str)]| {
        let settings = object_settings(object);
        rib_tower_with(
            &dir,
            name,
            None,
            &none,
            None,
            &[("Metadata/model_settings.config", settings.as_str())],
        )
    };
    let ours = |name: &str, extra: serde_json::Value| rib_tower(&dir, name, None, &extra, None);
    let project_wide = ours("project-ours", rib);
    let project_narrow = ours(
        "project-ours-4",
        serde_json::json!({"wipe_tower_wall_type": "rib", "wipe_tower_rib_width": "4"}),
    );
    let on = project("project-object-1", &[("prime_tower_rib_wall", "1")]);
    assert!(same_size(on, project_wide), "{on:?} against {project_wide:?}");
    let small = project("project-object-4", &narrow_keys);
    assert!(
        same_size(small, project_narrow),
        "{small:?} against {project_narrow:?}"
    );
}

/// A request's own settings for its object may name the rib keys as Bambu Studio does, over the request's config.
#[test]
fn a_requests_own_object_settings_read_bambu_rib_keys() {
    let dir = temp_dir(format!("sx-cli-own-rib-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let none = serde_json::json!({});
    let rib = serde_json::json!({"wipe_tower_wall_type": "rib"});
    let tower = |name: &str, extra: &serde_json::Value, own: serde_json::Value| {
        request_tower_with(&dir, name, extra, &[], &own, &none).0
    };
    let wide = tower("own-ours", &rib, none.clone());
    let narrow = tower(
        "own-4",
        &none,
        serde_json::json!({"prime_tower_rib_wall": 1, "prime_tower_rib_width": 4}),
    );
    assert!(is_rib(narrow), "{narrow:?}");
    assert!(
        narrow[0] < wide[0] - 1.0,
        "the object's rib width 4 {narrow:?} against 8 {wide:?}"
    );
    let off = tower("own-0", &rib, serde_json::json!({"prime_tower_rib_wall": 0}));
    assert!(is_plain(off), "{off:?}");
}

/// Bambu Studio's rib keys in a request's config take effect, so `options.strict` does not refuse them and the config
/// report does not list them as unused, alone or next to our own names. A key the engine never reads still is.
#[test]
fn a_requests_bambu_rib_keys_pass_strict_and_the_config_report() {
    let dir = temp_dir(format!("sx-cli-strict-rib-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let none = serde_json::json!({});
    let options = serde_json::json!({"strict": true, "configReport": true});
    for (name, extra) in [
        (
            "strict-1",
            serde_json::json!({"prime_tower_rib_wall": 1, "prime_tower_rib_width": 4}),
        ),
        (
            "strict-both",
            serde_json::json!({
                "prime_tower_rib_wall": 1,
                "wipe_tower_wall_type": "rib",
                "prime_tower_rib_width": 4,
                "wipe_tower_rib_width": 4,
            }),
        ),
    ] {
        let (size, result) = request_tower_with(&dir, name, &extra, &[], &none, &options);
        assert!(is_rib(size), "{name}: {size:?}");
        let report = result["configReport"].to_string();
        assert!(!report.contains("prime_tower_"), "{name}: {report}");
        let warnings = result["warnings"].to_string();
        assert!(!warnings.contains("prime_tower_"), "{name}: {warnings}");
    }
    let request = dir.join("strict-unknown.json");
    let mut req: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("strict-1.json")).unwrap()).unwrap();
    req["config"]["prime_tower_rib_made_up"] = serde_json::json!(1);
    std::fs::write(&request, req.to_string()).unwrap();
    let out = sx()
        .args(["slice", "--request"])
        .arg(&request)
        .arg("--out-dir")
        .arg(dir.join("strict-unknown"))
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "a key the engine never reads passed strict"
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("prime_tower_rib_made_up"), "{err}");
}

/// The layer count `sx slice` reports on stderr ("N layers, ...").
fn layers(stderr: &[u8]) -> u32 {
    let text = String::from_utf8_lossy(stderr);
    text.lines()
        .find_map(|l| l.split_once(" layers, ").and_then(|(n, _)| n.trim().parse().ok()))
        .unwrap_or_else(|| panic!("no layer count in {text}"))
}

/// What a project paints or marks on its own travels with it: the brim ears it paints on an object and the pause it sets
/// at a height are in the G-code, as they are when the project is sliced in the app.
#[test]
fn a_project_slices_with_its_painted_ears_and_layer_marks() {
    let dir = temp_dir(format!("sx-cli-project-marks-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // The box stands at 100, 100 in the file; its ears are in the box's own space, at two corners of its foot.
    let ears = "brim_points_format_version=0\nobject_id=1|0 0 0 5 20 20 0 5\n";
    let marks = r#"<?xml version="1.0"?><custom_gcodes_per_layer><plate><plate_info id="1"/><layer top_z="4.0" type="1" extruder="1" color="" extra="" gcode="M601"/></plate></custom_gcodes_per_layer>"#;
    let slice = |name: &str, extra: &[(&str, &str)]| {
        let path = dir.join(name);
        std::fs::write(&path, box_3mf_with(None, extra)).unwrap();
        let out_dir = dir.join(format!("out-{name}"));
        let req = serde_json::json!({
            "schemaVersion": 1,
            "meshes": {"p": path},
            "plate": {"objects": [{"id": "p", "mesh": "p"}]},
            "config": {
                "layer_height": 0.2, "initial_layer_print_height": 0.2, "brim_type": "painted", "brim_width": 6,
                "skirt_loops": 0
            },
            "options": {"emitGcode": true},
        });
        let request = dir.join(format!("request-{name}.json"));
        std::fs::write(&request, req.to_string()).unwrap();
        let out = sx()
            .args(["slice", "--request"])
            .arg(&request)
            .arg("--out-dir")
            .arg(&out_dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        std::fs::read_to_string(out_dir.join("slice.gcode")).unwrap()
    };
    let bare = slice("bare.3mf", &[]);
    assert!(!bare.contains(";TYPE:Brim"), "ears came from nowhere");
    assert!(!bare.contains("M601"));
    let marked = slice(
        "marked.3mf",
        &[
            ("Metadata/brim_ear_points.txt", ears),
            ("Metadata/custom_gcode_per_layer.xml", marks),
        ],
    );
    assert!(marked.contains(";TYPE:Brim"), "the painted ears are not printed");
    assert_eq!(marked.matches("M601").count(), 1, "the pause is not written once");
}

/// The layers (from 0) on which `gcode` writes the line `text`.
fn layers_with(gcode: &str, text: &str) -> Vec<usize> {
    let mut layer: Option<usize> = None;
    let mut at = Vec::new();
    for l in gcode.lines() {
        if l.starts_with(";LAYER_CHANGE") || l.starts_with("; CHANGE_LAYER") {
            layer = Some(layer.map_or(0, |n| n + 1));
        } else if l.trim() == text
            && let Some(n) = layer
        {
            at.push(n);
        }
    }
    at
}

/// `sx slice project.3mf` writes the pause and the color change a project marks on its plate's layers on the layers
/// `sx slice --request` writes them with the same project as its mesh, on a Bambu Lab A1 and on Klipper. Both are the
/// printer's pause, so the filament is swapped by hand at a color change. A request's own `layerGcode` goes in instead
/// of the project's marks.
#[test]
fn a_project_slice_writes_its_layer_marks_where_a_request_does() {
    let dir = temp_dir(format!("sx-cli-plain-marks-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // A pause on the layer that reaches 2 mm and a color change on the one that reaches 6 mm, on 0.2 mm layers.
    let marks = r##"<?xml version="1.0"?><custom_gcodes_per_layer><plate><plate_info id="1"/><layer top_z="2.0" type="1" extruder="1" color="" extra="" gcode="M601"/><layer top_z="6.0" type="0" extruder="1" color="#00FF00" extra="" gcode="M600"/></plate></custom_gcodes_per_layer>"##;
    let project = dir.join("marked.3mf");
    std::fs::write(
        &project,
        box_3mf_with(None, &[("Metadata/custom_gcode_per_layer.xml", marks)]),
    )
    .unwrap();
    let by_request = |config: &serde_json::Value, options: serde_json::Value, name: &str| {
        let out_dir = dir.join(format!("out-{name}"));
        let req = serde_json::json!({
            "schemaVersion": 1,
            "meshes": {"p": project},
            "plate": {"objects": [{"id": "p", "mesh": "p"}]},
            "config": config,
            "options": options,
        });
        let request = dir.join(format!("request-{name}.json"));
        std::fs::write(&request, req.to_string()).unwrap();
        let out = sx()
            .args(["slice", "--request"])
            .arg(&request)
            .arg("--out-dir")
            .arg(&out_dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        std::fs::read_to_string(out_dir.join("slice.gcode")).unwrap()
    };
    // The A1 with its own pause text; Klipper with none, so the pause is M601.
    let mut a1 = bambu_a1();
    a1["machine_pause_gcode"] = "M400 U1".into();
    for (name, printer, pause) in [("a1", a1, "M400 U1"), ("klipper", klipper(), "M601")] {
        let mut config = printer;
        for (k, v) in [
            ("layer_height", 0.2),
            ("initial_layer_print_height", 0.2),
            ("skirt_loops", 0.0),
        ] {
            config[k] = v.into();
        }
        let plain = plain_slice(&dir, &project, &config, &[]);
        let request = by_request(&config, serde_json::json!({"emitGcode": true}), name);
        assert_eq!(
            layers_with(&plain, pause),
            [9, 29],
            "{name}: pause and color change"
        );
        assert!(layers_with(&plain, "M600").is_empty(), "{name}: M600");
        assert_eq!(
            layers_with(&request, pause),
            layers_with(&plain, pause),
            "{name}: pause and color change"
        );
        let own = by_request(
            &config,
            serde_json::json!({"emitGcode": true, "layerGcode": [{"zMm": 4.0, "kind": "pause"}]}),
            &format!("{name}-own"),
        );
        assert_eq!(
            layers_with(&own, pause),
            [19],
            "{name}: the request's own pause, without the project's marks"
        );
    }
}
/// The first layer's brim runs of `gcode` as bounding boxes, and the box of its outer wall.
fn first_brim(gcode: &str) -> (Vec<[f64; 4]>, [f64; 4]) {
    let num = |l: &str, k: char| -> Option<f64> {
        l.split_whitespace()
            .find_map(|w| w.strip_prefix(k).and_then(|v| v.parse().ok()))
    };
    let grow = |b: &mut [f64; 4], p: (f64, f64)| {
        *b = [b[0].min(p.0), b[1].min(p.1), b[2].max(p.0), b[3].max(p.1)];
    };
    let empty = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    let (mut runs, mut cur, mut wall) = (Vec::new(), None::<[f64; 4]>, empty);
    let (mut pos, mut kind, mut layer) = ((0.0, 0.0), String::new(), 0);
    for l in gcode.lines() {
        if l.starts_with(";LAYER_CHANGE") || l.starts_with("; CHANGE_LAYER") {
            layer += 1;
        }
        if layer > 1 {
            break;
        }
        if let Some(t) = l.strip_prefix(";TYPE:") {
            t.clone_into(&mut kind);
            runs.extend(cur.take());
        } else if (l.starts_with("G1 ") || l.starts_with("G0 ")) && (l.contains(" X") || l.contains(" Y")) {
            let to = (num(l, 'X').unwrap_or(pos.0), num(l, 'Y').unwrap_or(pos.1));
            let printing = l.contains(" E") && !l.contains(" E-");
            if printing && kind == "Brim" {
                let b = cur.get_or_insert([pos.0, pos.1, pos.0, pos.1]);
                grow(b, to);
            } else {
                runs.extend(cur.take());
            }
            if printing && kind == "Outer wall" {
                grow(&mut wall, pos);
                grow(&mut wall, to);
            }
            pos = to;
        }
    }
    runs.extend(cur);
    (runs, wall)
}

/// A project set to mouse ears that paints ears on its object prints those ears and no automatic ones, whether it is
/// sliced as a file or from a request naming it; with nothing painted, the automatic ears stay at all four corners.
#[test]
fn a_mouse_ear_project_prints_the_ears_it_paints() {
    let dir = temp_dir(format!("sx-cli-ear-points-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let settings = serde_json::json!({
        "layer_height": "0.2", "initial_layer_print_height": "0.2", "brim_type": "brim_ears", "brim_width": "6",
        "skirt_loops": "0",
    });
    // Two opposite corners of the box's foot, in its own space.
    let ears = "brim_points_format_version=0\nobject_id=1|0 0 0 6 20 20 0 6\n";
    let painted = dir.join("painted.3mf");
    std::fs::write(
        &painted,
        box_3mf_with(Some(&settings), &[("Metadata/brim_ear_points.txt", ears)]),
    )
    .unwrap();
    let bare = dir.join("bare.3mf");
    std::fs::write(&bare, box_3mf_with(Some(&settings), &[])).unwrap();
    let as_file = |path: &std::path::Path, name: &str| {
        let out_path = dir.join(format!("{name}.gcode"));
        let out = sx()
            .arg("slice")
            .arg(path)
            .arg("-o")
            .arg(&out_path)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        std::fs::read_to_string(out_path).unwrap()
    };
    let as_request = |path: &std::path::Path, name: &str| {
        let out_dir = dir.join(format!("out-{name}"));
        let req = serde_json::json!({
            "schemaVersion": 1,
            "meshes": {"p": path},
            "plate": {"objects": [{"id": "p", "mesh": "p"}]},
            "config": {
                "layer_height": 0.2, "initial_layer_print_height": 0.2, "brim_type": "brim_ears", "brim_width": 6,
                "skirt_loops": 0
            },
            "options": {"emitGcode": true},
        });
        let request = dir.join(format!("request-{name}.json"));
        std::fs::write(&request, req.to_string()).unwrap();
        let out = sx()
            .args(["slice", "--request"])
            .arg(&request)
            .arg("--out-dir")
            .arg(&out_dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        std::fs::read_to_string(out_dir.join("slice.gcode")).unwrap()
    };
    let near = |b: &[f64; 4], x: f64, y: f64| {
        (f64::midpoint(b[0], b[2]) - x).abs() < 4.5 && (f64::midpoint(b[1], b[3]) - y).abs() < 4.5
    };
    for (how, g) in [
        ("file", as_file(&painted, "painted")),
        ("request", as_request(&painted, "painted")),
    ] {
        let (runs, w) = first_brim(&g);
        assert!(
            w[2] - w[0] > 19.0 && w[3] - w[1] > 19.0,
            "{how}: no outer wall on the first layer {w:?}"
        );
        assert!(
            runs.iter().any(|b| near(b, w[0], w[1])),
            "{how}: no ear at the first point {runs:?} {w:?}"
        );
        assert!(
            runs.iter().any(|b| near(b, w[2], w[3])),
            "{how}: no ear at the second point {runs:?} {w:?}"
        );
        assert!(
            runs.iter().all(|b| near(b, w[0], w[1]) || near(b, w[2], w[3])),
            "{how}: an ear away from the painted points {runs:?} {w:?}"
        );
    }
    // The same file set to painted ears prints the same ears (the file path used to leave them out).
    let mut painted_settings = settings.clone();
    painted_settings["brim_type"] = serde_json::json!("painted");
    let painted_type = dir.join("painted-type.3mf");
    std::fs::write(
        &painted_type,
        box_3mf_with(Some(&painted_settings), &[("Metadata/brim_ear_points.txt", ears)]),
    )
    .unwrap();
    assert_eq!(
        first_brim(&as_file(&painted_type, "painted-type")).0,
        first_brim(&as_file(&painted, "painted")).0
    );
    for (how, g) in [
        ("file", as_file(&bare, "bare")),
        ("request", as_request(&bare, "bare")),
    ] {
        let (runs, w) = first_brim(&g);
        for (x, y) in [(w[0], w[1]), (w[2], w[1]), (w[0], w[3]), (w[2], w[3])] {
            assert!(
                runs.iter().any(|b| near(b, x, y)),
                "{how}: no automatic ear at {x} {y}: {runs:?}"
            );
        }
    }
}

/// A project whose `Metadata/model_settings.config` has no `<plate>` entry is one plate, numbered 1, as a plain 3MF is:
/// `--plate 1` and a `#1` mesh reference slice it, and any other plate is refused as one the file does not have.
#[test]
fn a_project_without_plate_entries_slices_as_plate_1() {
    let dir = temp_dir(format!("sx-cli-no-plates-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let settings = r#"<?xml version="1.0" encoding="UTF-8"?><config><object id="1"><metadata key="name" value="box"/><metadata key="extruder" value="1"/></object></config>"#;
    let path = dir.join("no-plates.3mf");
    std::fs::write(
        &path,
        box_3mf_with(None, &[("Metadata/model_settings.config", settings)]),
    )
    .unwrap();
    let plate = |n: &str| {
        sx().arg("slice")
            .arg(&path)
            .args(["--plate", n, "-o"])
            .arg(dir.join(format!("plate-{n}.gcode")))
            .output()
            .unwrap()
    };
    let out = plate("1");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(layers(&out.stderr), 50);
    let out = plate("2");
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("has no plate 2"), "{err}");
    let req = serde_json::json!({
        "schemaVersion": 1,
        "meshes": {"p": format!("{}#1", path.display())},
        "plate": {"objects": [{"id": "p", "mesh": "p"}]},
        "config": {"layer_height": 0.2, "initial_layer_print_height": 0.2},
    });
    let request = dir.join("request.json");
    std::fs::write(&request, req.to_string()).unwrap();
    let out = sx().args(["slice", "--request"]).arg(&request).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["layerCount"], 50);
}

/// A project of three 20 mm boxes, 4, 6 and 8 mm tall, one on each of plates 1 to 3, and an empty plate 4.
fn three_plate_3mf() -> Vec<u8> {
    let object = |id: u32, h: u32| {
        format!(
            r#"<object id="{id}" type="model"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="20" y="0" z="0"/><vertex x="20" y="20" z="0"/><vertex x="0" y="20" z="0"/><vertex x="0" y="0" z="{h}"/><vertex x="20" y="0" z="{h}"/><vertex x="20" y="20" z="{h}"/><vertex x="0" y="20" z="{h}"/></vertices><triangles><triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="3" v3="2"/><triangle v1="4" v2="5" v3="6"/><triangle v1="4" v2="6" v3="7"/><triangle v1="0" v2="1" v3="5"/><triangle v1="0" v2="5" v3="4"/><triangle v1="1" v2="2" v3="6"/><triangle v1="1" v2="6" v3="5"/><triangle v1="2" v2="3" v3="7"/><triangle v1="2" v2="7" v3="6"/><triangle v1="3" v2="0" v3="4"/><triangle v1="3" v2="4" v3="7"/></triangles></mesh></object>"#
        )
    };
    let model = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources>{}{}{}</resources><build><item objectid="1" transform="1 0 0 0 1 0 0 0 1 100 100 0"/><item objectid="2" transform="1 0 0 0 1 0 0 0 1 400 100 0"/><item objectid="3" transform="1 0 0 0 1 0 0 0 1 700 100 0"/></build></model>"#,
        object(1, 4),
        object(2, 6),
        object(3, 8)
    );
    let plate = |n: u32, object: Option<u32>| {
        let instance = object.map_or_else(String::new, |o| {
            format!(r#"<model_instance><metadata key="object_id" value="{o}"/></model_instance>"#)
        });
        format!(r#"<plate><metadata key="plater_id" value="{n}"/>{instance}</plate>"#)
    };
    let objects = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><config><object id="1"><metadata key="name" value="low"/></object><object id="2"><metadata key="name" value="mid"/></object><object id="3"><metadata key="name" value="high"/></object>{}{}{}{}</config>"#,
        plate(1, Some(1)),
        plate(2, Some(2)),
        plate(3, Some(3)),
        plate(4, None)
    );
    zip(&[
        ("3D/3dmodel.model", model.as_bytes()),
        ("Metadata/model_settings.config", objects.as_bytes()),
    ])
}

/// `sx slice project.3mf` on a project of more than one plate slices plate 1 and says on stderr, in one line, how many
/// plates have something to print and how to pick another; `--plate N` and a project of one plate say nothing. A
/// request naming the project without `#N` lists it in `projectPlates`, and a `#N` reference does not.
#[test]
fn a_multi_plate_project_names_its_plate_count() {
    let dir = temp_dir(format!("sx-cli-plate-count-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let three = dir.join("three.3mf");
    std::fs::write(&three, three_plate_3mf()).unwrap();
    let one = dir.join("one.3mf");
    std::fs::write(&one, bambu_two_boxes_3mf(&serde_json::json!({}))).unwrap();
    let slice = |path: &Path, extra: &[&str]| {
        let out = sx()
            .arg("slice")
            .arg(path)
            .args(extra)
            .arg("-o")
            .arg(dir.join("out.gcode"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        (
            layers(&out.stderr),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let hint = "sx: plates: this project has 3 plates; slicing plate 1 (--plate N picks another)\n";
    let (n, err) = slice(&three, &[]);
    assert_eq!(n, 20);
    assert_eq!(err.matches("sx: plates:").count(), 1, "{err}");
    assert!(err.contains(hint), "{err}");
    let (n, err) = slice(&three, &["--plate", "2"]);
    assert_eq!(n, 30);
    assert!(!err.contains("sx: plates:"), "{err}");
    let (_, err) = slice(&one, &[]);
    assert!(!err.contains("sx: plates:"), "{err}");

    let request = |mesh: String| {
        let req = serde_json::json!({
            "schemaVersion": 1,
            "meshes": {"p": mesh},
            "plate": {"objects": [{"id": "p", "mesh": "p"}]},
            "config": {"layer_height": 0.2, "initial_layer_print_height": 0.2},
        });
        let path = dir.join("request.json");
        std::fs::write(&path, req.to_string()).unwrap();
        let out = sx().args(["slice", "--request"]).arg(&path).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        (v, String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let (v, err) = request("three.3mf".into());
    assert_eq!(v["layerCount"], 20);
    let text = "three.3mf has 3 plates; slicing plate 1 (three.3mf#N picks another)";
    assert_eq!(
        v["projectPlates"],
        serde_json::json!([{"file": "three.3mf", "plates": 3, "sliced": 1, "text": text}])
    );
    assert!(err.contains(&format!("sx: plates: {text}\n")), "{err}");
    let (v, err) = request("three.3mf#3".into());
    assert_eq!(v["layerCount"], 40);
    assert!(v.get("projectPlates").is_none(), "{v}");
    assert!(!err.contains("sx: plates:"), "{err}");
    let (v, _) = request("one.3mf".into());
    assert!(v.get("projectPlates").is_none(), "{v}");
}

#[test]
fn a_project_slices_with_its_own_settings() {
    let dir = temp_dir(format!("sx-cli-project-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // As Bambu Studio writes them: strings, one entry per filament, and the keys the person changed listed apart.
    let settings = serde_json::json!({
        "printer_settings_id": "Bambu Lab X1 Carbon 0.4 nozzle",
        "layer_height": "0.3",
        "initial_layer_print_height": "0.3",
        "wall_loops": "3",
        "wall_generator": "classic",
        "brim_type": "no_brim",
        "skirt_loops": "0",
        "different_settings_to_system": ["layer_height;brim_type", "", ""]
    });
    let project = dir.join("project.3mf");
    std::fs::write(&project, box_3mf(Some(&settings))).unwrap();
    let plain = dir.join("plain.3mf");
    std::fs::write(&plain, box_3mf(None)).unwrap();
    let slice = |model: &std::path::Path, extra: &[&str]| {
        let out = sx()
            .arg("slice")
            .arg(model)
            .args(["-o", "-"])
            .args(extra)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        out
    };
    // The project's own 0.3 mm layers, and the classic walls it inherited.
    let own = slice(&project, &[]);
    assert_eq!(layers(&own.stderr), 33);
    let err = String::from_utf8_lossy(&own.stderr);
    assert!(!err.contains("Kept SlicerX's aegis walls"), "{err}");
    assert!(
        err.contains("sx: walls: classic walls, as the project has them"),
        "{err}"
    );
    // A white-label edition's resolved config names no SlicerX in the notes.
    let acme =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../edition-config/fixtures/acme/acme.json");
    let branded = sx()
        .env("SLICERX_CONFIG", &acme)
        .arg("slice")
        .arg(&project)
        .args(["-o", "-"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&branded.stderr);
    assert!(branded.status.success(), "{err}");
    assert!(err.contains("classic walls, as the project has them"), "{err}");
    assert!(!err.contains("SlicerX"), "{err}");
    // --config goes over the project.
    let cfg = dir.join("cfg.json");
    std::fs::write(&cfg, r#"{"layer_height":0.2,"initial_layer_print_height":0.2}"#).unwrap();
    assert_eq!(
        layers(&slice(&project, &["--config", cfg.to_str().unwrap()]).stderr),
        50
    );
    // --no-project-settings and a 3MF without settings slice with the defaults, as before.
    let defaults = layers(&slice(&project, &["--no-project-settings"]).stderr);
    let bare = slice(&plain, &[]);
    assert_eq!(layers(&bare.stderr), defaults);
    let bare_err = String::from_utf8_lossy(&bare.stderr);
    assert!(!bare_err.contains("settings not used"), "{bare_err}");
    assert!(
        bare_err.contains("sx: walls: aegis walls, the engine's default"),
        "{bare_err}"
    );
    // The project's own choice when it lists the generator as changed, and --config over either.
    let mut chosen = settings.clone();
    chosen["different_settings_to_system"] = serde_json::json!(["layer_height;wall_generator", "", ""]);
    let chosen_path = dir.join("chosen.3mf");
    std::fs::write(&chosen_path, box_3mf(Some(&chosen))).unwrap();
    let err = String::from_utf8_lossy(&slice(&chosen_path, &[]).stderr).into_owned();
    assert!(
        err.contains("sx: walls: classic walls, the project's own choice"),
        "{err}"
    );
    assert!(!err.contains("Kept SlicerX's aegis walls"), "{err}");
    let arachne = dir.join("arachne.json");
    std::fs::write(&arachne, r#"{"wall_generator":"arachne"}"#).unwrap();
    let err = String::from_utf8_lossy(&slice(&project, &["--config", arachne.to_str().unwrap()]).stderr)
        .into_owned();
    assert!(err.contains("sx: walls: arachne walls, set by --config"), "{err}");
}

/// A project for a printer we have no profile for (`fixtures/project-keeps-settings.json`, which the app's open test
/// reads too) slices with its own values and the classic walls it inherited. Its G-code has no config
/// block, so the walls come from the note on stderr; the precise outer wall default is covered by
/// `a_project_keeps_its_own_precise_outer_wall`.
#[test]
fn a_project_for_a_printer_without_a_profile_keeps_its_own_values() {
    let dir = temp_dir(format!("sx-cli-keeps-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let text = std::fs::read_to_string(fixture("project-keeps-settings.json")).unwrap();
    let settings: serde_json::Value = serde_json::from_str(&text).unwrap();
    let path = dir.join("acme.3mf");
    std::fs::write(&path, box_3mf(Some(&settings))).unwrap();
    let gcode = path.with_extension("gcode");
    let out = sx()
        .arg("slice")
        .arg(&path)
        .arg("-o")
        .arg(&gcode)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(
        err.contains("sx: walls: classic walls, as the project has them"),
        "{err}"
    );
    assert!(!err.contains("Kept SlicerX"), "{err}");
    let g = std::fs::read_to_string(&gcode).unwrap();
    assert!(
        g.lines().any(|l| l == "; wall_loops = 3"),
        "{}",
        &g[..1500.min(g.len())]
    );
}

#[test]
fn a_project_keeps_the_walls_it_inherited_on_every_printer() {
    let dir = temp_dir(format!("sx-cli-wallgen-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // The G-code's wall generator line and the walls note of a slice of a project for `printer` with `generator`,
    // listed as changed by the person or not.
    let slice = |printer: &str, generator: &str, listed: bool, name: &str| -> (String, String) {
        let changed = if listed {
            "brim_type;wall_generator"
        } else {
            "brim_type"
        };
        let settings = serde_json::json!({
            "printer_settings_id": format!("{printer} 0.4 nozzle"),
            "printer_model": printer,
            "gcode_flavor": "marlin",
            "brim_type": "no_brim",
            "skirt_loops": "0",
            "wall_generator": generator,
            "different_settings_to_system": [changed, "", ""]
        });
        let path = dir.join(name);
        std::fs::write(&path, box_3mf(Some(&settings))).unwrap();
        let gcode = path.with_extension("gcode");
        let out = sx()
            .arg("slice")
            .arg(&path)
            .arg("-o")
            .arg(&gcode)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{err}");
        let g = std::fs::read_to_string(&gcode).unwrap();
        let line = g
            .lines()
            .find(|l| l.starts_with("; wall_generator = "))
            .unwrap_or_default()
            .to_owned();
        let walls = err
            .lines()
            .find(|l| l.starts_with("sx: walls: "))
            .unwrap_or_default()
            .to_owned();
        (line, walls)
    };
    let bambu = "Bambu Lab X1 Carbon";
    let acme = "Acme Printer 9000";
    let elegoo = "Elegoo Centauri Carbon";
    // Inherited arachne walls stay arachne, with no kept note.
    let (line, walls) = slice(bambu, "arachne", false, "inherited-arachne.3mf");
    assert_eq!(line, "; wall_generator = arachne");
    assert_eq!(walls, "sx: walls: arachne walls, as the project has them");
    // A stock Bambu Lab project slices with the classic walls it inherited.
    let (line, walls) = slice(bambu, "classic", false, "bambu-inherited-classic.3mf");
    assert_eq!(line, "; wall_generator = classic");
    assert_eq!(walls, "sx: walls: classic walls, as the project has them");
    // Aegis walls a Bambu Lab project chose stay aegis.
    let (line, walls) = slice(bambu, "aegis", true, "bambu-picked-aegis.3mf");
    assert_eq!(line, "; wall_generator = aegis");
    assert_eq!(walls, "sx: walls: aegis walls, the project's own choice");
    // On other printers too: a stock Elegoo project keeps the classic walls of its presets. A printer we have no
    // profile for writes no config block, so the walls come from the note.
    let (line, walls) = slice(elegoo, "classic", false, "elegoo-inherited-classic.3mf");
    assert!(line.is_empty() || line == "; wall_generator = classic", "{line}");
    assert_eq!(walls, "sx: walls: classic walls, as the project has them");
    let (_, walls) = slice(acme, "classic", false, "inherited-classic.3mf");
    assert_eq!(walls, "sx: walls: classic walls, as the project has them");
    let (_, walls) = slice(acme, "aegis", true, "picked-aegis.3mf");
    assert_eq!(walls, "sx: walls: aegis walls, the project's own choice");
    // Classic walls the person picked stay classic.
    let (_, walls) = slice(acme, "classic", true, "picked-classic.3mf");
    assert_eq!(walls, "sx: walls: classic walls, the project's own choice");
}

#[test]
fn a_project_keeps_its_own_precise_outer_wall() {
    let dir = temp_dir(format!("sx-cli-precise-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let header = |settings: &serde_json::Value, name: &str| -> String {
        let path = dir.join(name);
        std::fs::write(&path, box_3mf(Some(settings))).unwrap();
        let gcode = path.with_extension("gcode");
        let out = sx()
            .arg("slice")
            .arg(&path)
            .arg("-o")
            .arg(&gcode)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let g = std::fs::read_to_string(&gcode).unwrap();
        g.lines()
            .find(|l| l.starts_with("; precise_outer_wall = "))
            .unwrap_or_default()
            .to_owned()
    };
    let base = serde_json::json!({
        "printer_settings_id": "Bambu Lab X1 Carbon 0.4 nozzle",
        "printer_model": "Bambu Lab X1 Carbon",
        "gcode_flavor": "marlin",
        "brim_type": "no_brim",
        "skirt_loops": "0",
        "different_settings_to_system": ["brim_type", "", ""]
    });
    // The project's own value, set by its preset and not listed as changed, stays.
    let mut off = base.clone();
    off["precise_outer_wall"] = serde_json::json!("0");
    assert_eq!(header(&off, "off.3mf"), "; precise_outer_wall = 0");
    let mut on = base.clone();
    on["precise_outer_wall"] = serde_json::json!("1");
    assert_eq!(header(&on, "on.3mf"), "; precise_outer_wall = 1");
    // A project that does not set it gets SlicerX's default, whether or not it lists its changes.
    assert_eq!(header(&base, "unset.3mf"), "; precise_outer_wall = 1");
    let mut unlisted = base.clone();
    unlisted
        .as_object_mut()
        .unwrap()
        .remove("different_settings_to_system");
    assert_eq!(header(&unlisted, "unlisted.3mf"), "; precise_outer_wall = 1");
}

#[test]
fn a_mesh_named_by_several_objects_and_a_volume_slices_for_each() {
    // The command line lets a mesh go once the last object or volume naming it has it, so every use must still
    // find it: two objects and a modifier on the first all name the same cube.
    let cube = fixture("cube.stl");
    let at = |x: f32| serde_json::json!([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, x, 128, 0, 1]);
    let body = serde_json::json!({
        "schemaVersion": 1,
        "meshes": {"c": cube},
        "plate": {"objects": [
            {"id": "a", "mesh": "c", "transform": at(80.0), "volumes": [
                {"name": "m", "role": "modifier", "mesh": "c", "settings": {"sparse_infill_density": 40}}
            ]},
            {"id": "b", "mesh": "c", "transform": at(176.0)}
        ]},
        "config": {"layer_height": 0.2, "brim_width": 0, "skirt_loops": 0},
    });
    let (status, v, err) = slice_body(&body);
    assert!(status.success(), "{err}");
    assert_eq!(v["gcodeSha256"].as_str().map(str::len), Some(64));
    let one = serde_json::json!({
        "schemaVersion": 1,
        "meshes": {"c": fixture("cube.stl")},
        "plate": {"objects": [{"id": "a", "mesh": "c", "transform": at(80.0)}]},
        "config": {"layer_height": 0.2, "brim_width": 0, "skirt_loops": 0},
    });
    let (status, single, err) = slice_body(&one);
    assert!(status.success(), "{err}");
    assert_eq!(v["layerCount"], single["layerCount"]);
}

#[test]
fn plain_and_request_slices_select_project_filament_variants() {
    let dir = temp_dir(format!("sx-cli-variants-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let config = serde_json::json!({
        "filament_settings_id": ["one"],
        "filament_self_index": [1, 1],
        "filament_extruder_variant": ["Direct Drive High Flow", "Direct Drive Standard"],
        "extruder_type": ["Direct Drive"],
        "nozzle_volume_type": ["Standard"],
        "nozzle_temperature": [245, 215],
        "machine_start_gcode": "; selected {nozzle_temperature[0]}",
        "layer_height": 0.3
    });
    let config_path = dir.join("config.json");
    std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    let gcode_path = dir.join("plain.gcode");
    let out = sx()
        .args(["slice", &fixture("cube.stl"), "--config"])
        .arg(&config_path)
        .arg("-o")
        .arg(&gcode_path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let plain = std::fs::read_to_string(&gcode_path).unwrap();
    assert!(plain.lines().any(|line| line == "; selected 215"));

    let mut req: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(fixture("cube-request.json")).unwrap()).unwrap();
    req["meshes"]["cube"] = fixture("cube.stl").into();
    req["config"] = config;
    req["options"]["strict"] = true.into();
    let request_path = dir.join("request.json");
    std::fs::write(&request_path, serde_json::to_vec(&req).unwrap()).unwrap();
    let out = sx()
        .args(["slice", "--request"])
        .arg(&request_path)
        .arg("--out-dir")
        .arg(dir.join("request"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let gcode = std::fs::read_to_string(dir.join("request/slice.gcode")).unwrap();
    assert!(gcode.lines().any(|line| line == "; selected 215"));
}

#[test]
fn raw_retraction_modes_match_the_switch_through_both_cli_inputs() {
    use serde_json::json;
    let dir = std::env::temp_dir().join(format!("sx-cli-retraction-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for request in [false, true] {
        let run = |extra: serde_json::Value| {
            let mut config = json!({
                "layer_height": 0.2,
                "wall_loops": 2,
                "sparse_infill_density": 15,
                "sparse_infill_pattern": "grid",
                "brim_width": 0,
                "wipe": false,
                "retraction_minimum_travel": 1,
            });
            config
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let input = dir.join("input.json");
            let gcode = dir.join("slice.gcode");
            let mut cmd = sx();
            if request {
                let body = json!({
                    "schemaVersion": 1,
                    "meshes": {"cube": fixture("cube.stl")},
                    "plate": {"objects": [{"id": "cube", "mesh": "cube"}]},
                    "config": config,
                    "options": {"configReport": true},
                });
                std::fs::write(&input, body.to_string()).unwrap();
                cmd.args(["slice", "--request"])
                    .arg(&input)
                    .arg("--out-dir")
                    .arg(&dir);
            } else {
                std::fs::write(&input, config.to_string()).unwrap();
                cmd.args(["slice", &fixture("cube.stl"), "--config"])
                    .arg(&input)
                    .arg("-o")
                    .arg(&gcode);
            }
            let out = cmd.arg("--strict").output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            std::fs::read_to_string(&gcode)
                .unwrap()
                .lines()
                .map(|l| l.split(';').next().unwrap_or("").trim())
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        };
        let enabled = run(json!({"reduce_infill_retraction": true}));
        let disabled = run(json!({"reduce_infill_retraction": false}));
        assert!(enabled.matches("G1 E-").count() < disabled.matches("G1 E-").count());
        for (mode, sticky, expected) in [
            ("Auto", json!(["None", "Low"]), &enabled),
            ("Auto", json!(["Low", "High"]), &disabled),
            ("Enabled", json!("High"), &enabled),
            ("Disabled", json!("Low"), &disabled),
        ] {
            let actual = run(json!({
                "reduce_infill_retraction_mode": mode,
                "filament_metal_stickiness": sticky,
            }));
            assert_eq!(
                &actual, expected,
                "request={request}, mode={mode}, sticky={sticky}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
// The check measures the output with the standard math functions; the engine's rounding rule is for G-code.
#[allow(clippy::disallowed_methods)]
fn lifts_climb_at_the_set_angle_from_where_the_nozzle_is() {
    // Slope lifts after a wiping retraction and at each layer change: every ramp starts where the nozzle really
    // is (the wipe's end, the layer below's height) and climbs at `travel_slope` degrees.
    use serde_json::json;
    let dir = std::env::temp_dir().join(format!("sx-cli-lifts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let input = dir.join("config.json");
    let gcode = dir.join("slice.gcode");
    let config = json!({
        "layer_height": 0.2,
        "wall_loops": 2,
        "sparse_infill_density": 15,
        "sparse_infill_pattern": "grid",
        "brim_width": 0,
        "retraction_minimum_travel": 1,
        "z_hop": 0.4,
        "z_hop_types": "Slope Lift",
        "travel_slope": 5,
        "retract_lift_above": 0,
        "retract_lift_below": 0,
        "retract_when_changing_layer": true,
        "wipe": true,
        "wipe_distance": 2,
    });
    std::fs::write(&input, config.to_string()).unwrap();
    let out = sx()
        .args(["slice", &fixture("cube.stl"), "--config"])
        .arg(&input)
        .arg("-o")
        .arg(&gcode)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = std::fs::read_to_string(&gcode).unwrap();
    let word = |line: &str, k: char| -> Option<f64> {
        line.split_whitespace()
            .skip(1)
            .find_map(|w| w.strip_prefix(k))
            .and_then(|v| v.parse().ok())
    };
    let mut at = [0.0f64; 3];
    let (mut ramps, mut layer_changes) = (0, 0);
    for line in text.lines().map(|l| l.split(';').next().unwrap_or("").trim()) {
        let cmd = line.split_whitespace().next().unwrap_or("");
        if !matches!(cmd, "G0" | "G1" | "G2" | "G3") {
            continue;
        }
        let before = at;
        for (i, k) in ['X', 'Y', 'Z'].into_iter().enumerate() {
            if let Some(v) = word(line, k) {
                at[i] = v;
            }
        }
        if cmd == "G1" && line.contains(" X") && line.contains(" Z") && !line.contains(" E") {
            let run = (at[0] - before[0]).hypot(at[1] - before[1]);
            let rise = at[2] - before[2];
            let angle = rise.atan2(run).to_degrees();
            assert!((angle - 5.0).abs() < 0.1, "{angle:.3} degrees: {line}");
            ramps += 1;
            if rise > 0.5 {
                layer_changes += 1;
            }
        }
    }
    assert!(ramps > 20, "{ramps} ramps");
    assert!(layer_changes > 10, "{layer_changes} ramps at a layer change");
    let _ = std::fs::remove_dir_all(dir);
}

/// A project whose start G-code reads `chamber_cooling_mode` slices, and stderr says which mode it used and where
/// it came from: the filaments, the project's own value, or `--config` over it.
#[test]
fn a_projects_chamber_cooling_mode_comes_from_its_filaments_or_its_settings() {
    let dir = temp_dir(format!("sx-cli-chamber-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let start = "{if chamber_cooling_mode==0}\n; chamber: keep warm\n{elsif chamber_cooling_mode==2}\n; chamber: strong cooling\n{else}\n; chamber: weak cooling\n{endif}\n";
    let project = |name: &str, extra: serde_json::Value| {
        let mut settings = serde_json::json!({
            "layer_height": "0.3",
            "initial_layer_print_height": "0.3",
            "machine_start_gcode": start,
            "filament_type": ["PLA"],
        });
        if let (Some(m), Some(e)) = (settings.as_object_mut(), extra.as_object()) {
            m.extend(e.clone());
        }
        let path = dir.join(name);
        std::fs::write(&path, box_3mf(Some(&settings))).unwrap();
        path
    };
    let slice = |model: &std::path::Path, extra: &[&str]| {
        let out = sx()
            .arg("slice")
            .arg(model)
            .args(["-o", "-"])
            .args(extra)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{err}");
        (String::from_utf8_lossy(&out.stdout).into_owned(), err)
    };
    let (gcode, err) = slice(&project("pla.3mf", serde_json::json!({})), &[]);
    assert!(gcode.contains("; chamber: strong cooling"), "{err}");
    assert!(
        err.contains("sx: chamber: chamber cooling mode 2, strong cooling (external circulation), from the filaments: PLA (source derived)"),
        "{err}"
    );
    let (gcode, err) = slice(
        &project("abs.3mf", serde_json::json!({"filament_type": ["ABS"]})),
        &[],
    );
    assert!(gcode.contains("; chamber: keep warm"), "{err}");
    let own = project("own.3mf", serde_json::json!({"chamber_cooling_mode": "0"}));
    let (gcode, err) = slice(&own, &[]);
    assert!(gcode.contains("; chamber: keep warm"), "{err}");
    assert!(
        err.contains("chamber cooling mode 0, set by the settings (source project)"),
        "{err}"
    );
    let preset = dir.join("preset.json");
    std::fs::write(&preset, r#"{"chamber_cooling_mode": 1}"#).unwrap();
    let (gcode, err) = slice(&own, &["--config", preset.to_str().unwrap()]);
    assert!(gcode.contains("; chamber: weak cooling"), "{err}");
    assert!(
        err.contains("chamber cooling mode 1, set by the settings (source preset)"),
        "{err}"
    );
}

/// The P1S fixture's request with `offset` as its `extruder_offset` (left out for None) and the x-mark
/// at plate X 128, Y `y`. Gives the exit status, the G-code and the error text.
fn p1s_slice(
    offset: Option<serde_json::Value>,
    y: f64,
    config: &[(&str, serde_json::Value)],
) -> (bool, String, String) {
    let mut req: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(fixture("xmark-p1s-request.json")).unwrap()).unwrap();
    req["meshes"]["m"] = serde_json::Value::String(format!(
        "{}/../bench/models/x-mark.stl",
        env!("CARGO_MANIFEST_DIR")
    ));
    req["plate"]["objects"][0]["transform"] =
        serde_json::json!([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 128, y, 0, 1]);
    let cfg = req["config"].as_object_mut().unwrap();
    match offset {
        Some(v) => cfg.insert("extruder_offset".to_owned(), v),
        None => cfg.remove("extruder_offset"),
    };
    for (k, v) in config {
        cfg.insert((*k).to_owned(), v.clone());
    }
    let dir = temp_dir(format!("sx-cli-offset-{}-{}", std::process::id(), rand_tag()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("request.json");
    std::fs::write(&path, serde_json::to_vec(&req).unwrap()).unwrap();
    let out = sx()
        .args(["slice", "--request"])
        .arg(&path)
        .arg("--out-dir")
        .arg(dir.join("out"))
        .output()
        .unwrap();
    let gcode = std::fs::read_to_string(dir.join("out").join("slice.gcode")).unwrap_or_default();
    (
        out.status.success(),
        gcode,
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The lines of a G-code file without its echo of `extruder_offset` and its `M73` progress lines, which sit at
/// byte positions and so move when a number gets a digit longer or shorter.
fn moves_and_text(gcode: &str) -> Vec<&str> {
    gcode
        .lines()
        .filter(|l| !l.starts_with("; extruder_offset = ") && !l.starts_with("M73 "))
        .collect()
}

/// The value of one word (`X`, `Y`, ...) on a G-code line.
fn word(line: &str, w: char) -> Option<f64> {
    line.split(';')
        .next()?
        .split_whitespace()
        .find_map(|t| t.strip_prefix(w).and_then(|v| v.parse().ok()))
}

/// Checks that `shifted` is `plain` with every generated move `dx`, `dy` further along X and Y: each line that
/// differs is a G0 to G3 move of the toolpaths whose X and Y differ by exactly that, with Z, E, F and the arc's
/// I and J the same, every such move with an X or a Y differs, and the start and end G-code are the same lines.
/// `end_marker` starts the end G-code.
fn assert_moves_shifted(shifted: &str, plain: &str, dx: f64, dy: f64, end_marker: &str) {
    let (a, b) = (moves_and_text(shifted), moves_and_text(plain));
    assert_eq!(a.len(), b.len());
    // Bambu Lab printers mark a layer change "; CHANGE_LAYER", others ";LAYER_CHANGE".
    let first_layer = b
        .iter()
        .position(|l| l.starts_with("; CHANGE_LAYER") || l.starts_with(";LAYER_CHANGE"))
        .unwrap();
    let end = b.iter().rposition(|l| l.starts_with(end_marker)).unwrap();
    let is_move = |l: &str| ["G0 ", "G1 ", "G2 ", "G3 "].iter().any(|g| l.starts_with(g));
    let mut moved = 0;
    for (i, (s, p)) in a.iter().zip(&b).enumerate() {
        if s == p {
            continue;
        }
        assert!(
            i > first_layer && i < end,
            "line {i} changed outside the toolpaths: {p:?} -> {s:?}"
        );
        assert!(is_move(p), "{p:?} -> {s:?}");
        for (w, d) in [('X', dx), ('Y', dy)] {
            match (word(s, w), word(p, w)) {
                (Some(sv), Some(pv)) => assert!((sv - (pv + d)).abs() < 1e-9, "{w}: {p:?} -> {s:?}"),
                (sv, pv) => assert_eq!(sv, pv, "{w}: {p:?} -> {s:?}"),
            }
        }
        for w in ['Z', 'E', 'F', 'I', 'J'] {
            assert_eq!(word(s, w), word(p, w), "{w}: {p:?} -> {s:?}");
        }
        moved += 1;
    }
    let plain_moves = b[first_layer..end]
        .iter()
        .filter(|l| {
            is_move(l) && ((dx != 0.0 && word(l, 'X').is_some()) || (dy != 0.0 && word(l, 'Y').is_some()))
        })
        .count();
    assert_eq!(moved, plain_moves, "every move with a shifted axis moves");
    assert!(moved > 500, "{moved}");
    // The start and end G-code are the profile's own text, written as it is.
    assert_eq!(a[..first_layer], b[..first_layer]);
    assert_eq!(a[end..], b[end..]);
}

#[test]
fn a_p1s_writes_every_move_at_the_plate_position_less_its_nozzle_offset() {
    let (ok, shifted, err) = p1s_slice(Some(serde_json::json!([[0, 2]])), 128.0, &[]);
    assert!(ok, "{err}");
    let (ok, plain, err) = p1s_slice(Some(serde_json::json!([[0, 0]])), 128.0, &[]);
    assert!(ok, "{err}");
    // Y is 2 mm less; X is the same. The end G-code is the profile's text, from its first line on.
    assert_moves_shifted(&shifted, &plain, 0.0, -2.0, ";===== date: 20230428");
    let b = moves_and_text(&plain);
    let first_layer = b.iter().position(|l| l.starts_with("; CHANGE_LAYER")).unwrap();
    assert!(
        b[..first_layer]
            .iter()
            .any(|l| l.starts_with("G1 X") && l.contains(" Y"))
    );
}

#[test]
fn a_printer_without_a_nozzle_offset_writes_the_same_bytes() {
    let (ok, zero, err) = p1s_slice(Some(serde_json::json!([[0, 0]])), 128.0, &[]);
    assert!(ok, "{err}");
    for other in [
        Some(serde_json::json!(["0X0"])),
        Some(serde_json::json!(["0x0"])),
        None,
    ] {
        let (ok, g, err) = p1s_slice(other.clone(), 128.0, &[]);
        assert!(ok, "{other:?}: {err}");
        let echo = |g: &str| -> Vec<String> {
            g.lines()
                .filter(|l| !l.starts_with("; extruder_offset = "))
                .map(str::to_owned)
                .collect()
        };
        assert_eq!(echo(&g), echo(&zero), "{other:?}");
    }
}

#[test]
fn an_elegoo_neptune_4_pro_writes_every_move_at_the_plate_position_less_its_nozzle_offset() {
    // Its profile's offset is -2.5x-3.5: every move goes out 2.5 mm further in X and 3.5 mm further in Y.
    let neptune = [
        ("printer_model", serde_json::json!("Elegoo Neptune 4 Pro")),
        ("gcode_flavor", serde_json::json!("klipper")),
    ];
    let (ok, offset, err) = p1s_slice(Some(serde_json::json!(["-2.5x-3.5"])), 128.0, &neptune);
    assert!(ok, "{err}");
    let (ok, zero, err) = p1s_slice(Some(serde_json::json!(["0x0"])), 128.0, &neptune);
    assert!(ok, "{err}");
    assert_moves_shifted(&offset, &zero, 2.5, 3.5, ";===== date: 20230428");
}

#[test]
fn a_printer_other_than_bambu_lab_or_the_neptune_4_keeps_its_moves_on_the_plate() {
    // A Neptune 3 Pro given an offset (its profile has none): its moves stay where they were.
    let neptune = [
        ("printer_model", serde_json::json!("Elegoo Neptune 3 Pro")),
        ("gcode_flavor", serde_json::json!("klipper")),
    ];
    let (ok, offset, err) = p1s_slice(Some(serde_json::json!(["-2.5x-3.5"])), 128.0, &neptune);
    assert!(ok, "{err}");
    let (ok, zero, err) = p1s_slice(Some(serde_json::json!(["0x0"])), 128.0, &neptune);
    assert!(ok, "{err}");
    let echo = |g: &str| -> Vec<String> {
        g.lines()
            .filter(|l| !l.starts_with("; extruder_offset = "))
            .map(str::to_owned)
            .collect()
    };
    assert_eq!(echo(&offset), echo(&zero));
}

/// The skirt's extrusion moves of a G-code file, as (X, Y) pairs.
fn skirt_points(gcode: &str) -> Vec<(f64, f64)> {
    let mut feature = "";
    let mut pts = Vec::new();
    for l in gcode.lines() {
        if let Some(f) = l.strip_prefix("; FEATURE: ").or_else(|| l.strip_prefix(";TYPE:")) {
            feature = f;
        } else if feature == "Skirt"
            && l.starts_with("G1 ")
            && word(l, 'E').is_some_and(|e| e > 0.0)
            && let (Some(x), Some(y)) = (word(l, 'X'), word(l, 'Y'))
        {
            pts.push((x, y));
        }
    }
    pts
}

/// The x-mark with an outer brim of 4 mm and two skirt loops 3 mm out, as the bed edge case was measured, on
/// `model` when given.
fn edge_skirt(model: Option<&str>) -> Vec<(&'static str, serde_json::Value)> {
    let mut v = vec![
        ("brim_type", serde_json::json!("outer_only")),
        ("brim_width", serde_json::json!(4)),
        ("skirt_loops", serde_json::json!(2)),
        ("skirt_distance", serde_json::json!(3)),
        ("skirt_height", serde_json::json!(1)),
    ];
    if let Some(m) = model {
        v.push(("printer_model", serde_json::json!(m)));
    }
    v
}

#[test]
fn a_bambu_lab_skirt_near_the_back_edge_is_cut_to_the_bed() {
    let config = edge_skirt(None);
    // At Y 238 the outer skirt loop would run about 0.7 mm past the back edge of the P1S bed. It is cut there.
    let (ok, gcode, err) = p1s_slice(Some(serde_json::json!([[0, 2]])), 238.0, &config);
    assert!(ok, "{err}");
    let (ok, inside, err) = p1s_slice(Some(serde_json::json!([[0, 2]])), 228.0, &config);
    assert!(ok, "{err}");
    let (edge, ref_pts) = (skirt_points(&gcode), skirt_points(&inside));
    assert!(ref_pts.len() > 20, "{}", ref_pts.len());
    // Plate Y is the G-code's plus the 2 mm nozzle offset: the skirt runs up to the bed's back edge, its centerline
    // half a line spacing inside it.
    let back = edge.iter().map(|p| p.1 + 2.0).fold(f64::MIN, f64::max);
    assert!(back > 255.5 && back <= 255.85, "{back}");
    // The front is where it is 10 mm further in, moved by those 10 mm.
    let front = |pts: &[(f64, f64)]| pts.iter().map(|p| p.1).fold(f64::MAX, f64::min);
    assert!((front(&edge) - front(&ref_pts) - 10.0).abs() < 2e-3);
}

#[test]
fn a_skirt_further_past_the_edge_or_on_another_printer_is_cut_too() {
    // About 2.1 mm past the back edge on the P1S, which was refused, and the plate at Y 238 on a printer that is not
    // a Bambu Lab one, which was refused too.
    let other = edge_skirt(Some("Voron 2.4 250"));
    for (offset, y, config) in [(2.0, 239.45, edge_skirt(None)), (0.0, 238.0, other)] {
        let (ok, gcode, err) = p1s_slice(Some(serde_json::json!([[0, offset]])), y, &config);
        assert!(ok, "{y}: {err}");
        let pts = skirt_points(&gcode);
        assert!(!pts.is_empty(), "{y}: a skirt");
        let back = pts.iter().map(|p| p.1 + offset).fold(f64::MIN, f64::max);
        assert!(back > 255.5 && back <= 255.85, "{y}: {back}");
    }
}

/// A plain 3MF of boxes (width, depth, height, mm) placed by build items: `objects` are the boxes, `items` an object's
/// index and the item's x and y each. Its objects have no names.
fn boxes_3mf(objects: &[[f32; 3]], items: &[(usize, f32, f32)]) -> Vec<u8> {
    use std::fmt::Write as _;
    const TRIANGLES: [[u8; 3]; 12] = [
        [0, 2, 1],
        [1, 2, 3],
        [4, 5, 6],
        [5, 7, 6],
        [0, 1, 4],
        [1, 5, 4],
        [2, 6, 3],
        [3, 6, 7],
        [0, 4, 2],
        [2, 4, 6],
        [1, 3, 5],
        [3, 7, 5],
    ];
    let mut res = String::new();
    for (i, [w, d, h]) in objects.iter().enumerate() {
        let (x, y) = (w / 2.0, d / 2.0);
        let _ = write!(res, r#"<object id="{}" type="model"><mesh><vertices>"#, i + 1);
        for z in [0.0, *h] {
            for (a, b) in [(-x, -y), (x, -y), (-x, y), (x, y)] {
                let _ = write!(res, r#"<vertex x="{a}" y="{b}" z="{z}"/>"#);
            }
        }
        res.push_str("</vertices><triangles>");
        for [a, b, c] in TRIANGLES {
            let _ = write!(res, r#"<triangle v1="{a}" v2="{b}" v3="{c}"/>"#);
        }
        res.push_str("</triangles></mesh></object>");
    }
    let mut build = String::new();
    for (o, x, y) in items {
        let _ = write!(
            build,
            r#"<item objectid="{}" transform="1 0 0 0 1 0 0 0 1 {x} {y} 0"/>"#,
            o + 1
        );
    }
    let model = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources>{res}</resources><build>{build}</build></model>"#
    );
    zip(&[("3D/3dmodel.model", model.as_bytes())])
}

/// Three different boxes, three build items.
const A3: [[f32; 3]; 3] = [[20.0, 20.0, 8.0], [14.0, 14.0, 6.0], [10.0, 10.0, 10.0]];
const A3_ITEMS: [(usize, f32, f32); 3] = [(0, 90.0, 128.0), (1, 128.0, 128.0), (2, 166.0, 128.0)];

/// `sx slice <model>` with only `config` for settings (written in `dir`): the G-code.
fn plain_slice(dir: &Path, model: &Path, config: &serde_json::Value, extra: &[&str]) -> String {
    let preset = dir.join(format!("{}.config.json", rand_tag()));
    std::fs::write(&preset, config.to_string()).unwrap();
    let out = sx()
        .arg("slice")
        .arg(model)
        .args(["--no-project-settings", "--config"])
        .arg(&preset)
        .args(["-o", "-"])
        .args(extra)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}: {}",
        model.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn klipper() -> serde_json::Value {
    serde_json::json!({"gcode_flavor": "klipper", "exclude_object": "1", "gcode_label_objects": "1"})
}

fn bambu_a1() -> serde_json::Value {
    serde_json::json!({"printer_model": "Bambu Lab A1", "gcode_flavor": "marlin", "gcode_label_objects": "1"})
}

/// The objects a Klipper file defines, by name.
fn klipper_names(gcode: &str) -> Vec<String> {
    gcode
        .lines()
        .filter_map(|l| l.strip_prefix("EXCLUDE_OBJECT_DEFINE NAME="))
        .map(|l| l.split(' ').next().unwrap_or("").to_owned())
        .collect()
}

/// The label ids of a file for a Bambu Lab printer, from its `; model label id:` line.
fn bambu_ids(gcode: &str) -> Vec<usize> {
    gcode
        .lines()
        .find_map(|l| l.strip_prefix("; model label id: "))
        .map(|ids| ids.split(',').map(|n| n.trim().parse().unwrap()).collect())
        .unwrap_or_default()
}

/// A 3MF gets one object label per build item, from `sx slice <file.3mf>` as from a request: three different objects
/// or one object placed three times give three, a single object one, named `Object_1` when the file names none. The
/// parts, cuts, modifiers and support volumes of an item stay in its label (the Bambu Studio subtypes file is one object
/// of five parts; the `PrusaSlicer` one, five objects).
#[test]
fn a_3mf_gets_a_label_per_build_item() {
    let dir = temp_dir(format!("sx-cli-labels-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let corpus = |name: &str| {
        PathBuf::from(format!(
            "{}/../../geom/tests/corpus/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
    };
    let write = |name: &str, bytes: Vec<u8>| {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    };
    let a3 = write("a3.3mf", boxes_3mf(&A3, &A3_ITEMS));
    let b3 = write(
        "b3.3mf",
        boxes_3mf(
            &A3[..1],
            &[(0, 90.0, 128.0), (0, 128.0, 128.0), (0, 166.0, 128.0)],
        ),
    );
    let c1 = write("c1.3mf", boxes_3mf(&A3[..1], &[(0, 128.0, 128.0)]));
    for (model, n) in [
        (corpus("prusa-subtypes.3mf"), 5),
        (corpus("bambu-subtypes.3mf"), 1),
        (a3.clone(), 3),
        (b3, 3),
        (c1.clone(), 1),
    ] {
        let k = klipper_names(&plain_slice(&dir, &model, &klipper(), &[]));
        assert_eq!(k.len(), n, "{}: {k:?}", model.display());
        // numbered from 0 in build order
        for (i, name) in k.iter().enumerate() {
            assert!(name.ends_with(&format!("_id_{i}_copy_0")), "{name}");
        }
        let b = bambu_ids(&plain_slice(&dir, &model, &bambu_a1(), &[]));
        assert_eq!(b, (1..=n).collect::<Vec<_>>(), "{}", model.display());
    }
    assert_eq!(
        klipper_names(&plain_slice(&dir, &c1, &klipper(), &[])),
        ["Object_1_id_0_copy_0"]
    );
    let gcode = plain_slice(&dir, &c1, &bambu_a1(), &[]);
    assert!(
        gcode.contains("; printing object Object_1 id:1 copy 0"),
        "{}",
        &gcode[..2000.min(gcode.len())]
    );
    // the request path splits the same file the same way
    let req = serde_json::json!({
        "schemaVersion": 1,
        "plate": {"objects": [{"id": "p", "mesh": a3.to_str().unwrap()}]},
        "config": klipper(),
    });
    let path = dir.join("request.json");
    std::fs::write(&path, req.to_string()).unwrap();
    let out = sx()
        .args(["slice", "--request"])
        .arg(&path)
        .arg("--out-dir")
        .arg(&dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let names = klipper_names(&std::fs::read_to_string(dir.join("slice.gcode")).unwrap());
    assert_eq!(
        names,
        [
            "Object_1_id_0_copy_0",
            "Object_2_id_1_copy_0",
            "Object_3_id_2_copy_0"
        ]
    );
}

/// Skipping one build item of a plate skips only its own moves: every extrusion inside an object's
/// `EXCLUDE_OBJECT_START` and `_END` lies on that object, and without one object's blocks nothing is printed on it
/// while the others keep every move.
#[test]
fn skipping_one_item_removes_only_its_moves() {
    let dir = temp_dir(format!("sx-cli-skip-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let a3 = dir.join("a3.3mf");
    std::fs::write(&a3, boxes_3mf(&A3, &A3_ITEMS)).unwrap();
    let gcode = plain_slice(&dir, &a3, &klipper(), &[]);
    // each object's footprint, from its definition
    let mut boxes: Vec<(String, [f64; 4])> = Vec::new();
    for l in gcode.lines() {
        let Some(rest) = l.strip_prefix("EXCLUDE_OBJECT_DEFINE NAME=") else {
            continue;
        };
        let (name, poly) = rest.split_once(' ').unwrap();
        let poly = poly.split_once("POLYGON=").unwrap().1;
        let pts: Vec<[f64; 2]> = serde_json::from_str(poly).unwrap();
        let b = pts.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
            [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]
        });
        boxes.push((name.to_owned(), b));
    }
    assert_eq!(boxes.len(), 3);
    let on = |b: &[f64; 4], x: f64, y: f64| {
        x >= b[0] - 1.0 && x <= b[2] + 1.0 && y >= b[1] - 1.0 && y <= b[3] + 1.0
    };
    // extrusions by the object block they are in (None outside any) and where they end
    let mut moves: Vec<(Option<String>, f64, f64)> = Vec::new();
    let (mut x, mut y, mut current) = (0.0, 0.0, None::<String>);
    for l in gcode.lines() {
        if let Some(n) = l.strip_prefix("EXCLUDE_OBJECT_START NAME=") {
            current = Some(n.trim().to_owned());
            continue;
        }
        if l.starts_with("EXCLUDE_OBJECT_END") {
            current = None;
            continue;
        }
        if !l.starts_with("G1 ") && !l.starts_with("G0 ") {
            continue;
        }
        // a move that extrudes along X or Y (an unretraction in place prints nothing)
        let (mut extrudes, mut moves_xy) = (false, false);
        for w in l.split(';').next().unwrap_or("").split_whitespace().skip(1) {
            let (k, v) = w.split_at(1);
            let v: f64 = v.parse().unwrap_or(0.0);
            match k {
                "X" => (x, moves_xy) = (v, true),
                "Y" => (y, moves_xy) = (v, true),
                "E" => extrudes = v > 0.0,
                _ => {}
            }
        }
        if extrudes && moves_xy {
            moves.push((current.clone(), x, y));
        }
    }
    for (name, b) in &boxes {
        let mine: Vec<_> = moves.iter().filter(|m| m.0.as_deref() == Some(name)).collect();
        assert!(!mine.is_empty(), "{name} prints nothing");
        assert!(
            mine.iter().all(|m| on(b, m.1, m.2)),
            "{name} prints off its object"
        );
        // no other object prints on it
        let kept: Vec<_> = moves.iter().filter(|m| m.0.as_deref() != Some(name)).collect();
        assert!(
            !kept.iter().any(|m| on(b, m.1, m.2) && m.0.is_some()),
            "{name}: another object prints on it"
        );
        // and nothing on it prints outside its own blocks, so skipping it leaves none of it
        assert!(
            moves
                .iter()
                .filter(|m| on(b, m.1, m.2))
                .all(|m| m.0.as_deref() == Some(name)),
            "{name} has moves outside its blocks"
        );
    }
}

/// `sx slice <file.3mf>` refuses a plate the collision check refuses, as `sx slice --request` does with the same file,
/// in the same words; `--allow-collisions` slices it anyway.
#[test]
fn a_3mf_slice_takes_the_requests_collision_check() {
    let dir = temp_dir(format!("sx-cli-3mf-collide-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let model = dir.join("two-boxes.3mf");
    std::fs::copy(fixture("two-boxes.3mf"), &model).unwrap();
    // a gantry 3 mm over the nozzle passes through the 10 mm box while the 4 mm one prints
    let config = serde_json::json!({
        "print_sequence": "by object", "layer_height": 0.2, "initial_layer_print_height": 0.2,
        "brim_width": 0, "skirt_loops": 0, "extruder_clearance_radius": 40, "extruder_clearance_height_to_rod": 3
    });
    let preset = dir.join("by-object.json");
    std::fs::write(&preset, config.to_string()).unwrap();
    let run = |extra: &[&str]| {
        sx().arg("slice")
            .arg(&model)
            .args(["--no-project-settings", "--config"])
            .arg(&preset)
            .args(["-o", "-"])
            .args(extra)
            .output()
            .unwrap()
    };
    let out = run(&[]);
    assert_eq!(out.status.code(), Some(3));
    assert!(out.stdout.is_empty());
    let err = String::from_utf8_lossy(&out.stderr);
    let req = serde_json::json!({
        "schemaVersion": 1,
        "plate": {"objects": [{"id": "p", "mesh": model.to_str().unwrap()}]},
        "config": config,
    });
    let path = dir.join("request.json");
    std::fs::write(&path, req.to_string()).unwrap();
    let by_request = sx().args(["slice", "--request"]).arg(&path).output().unwrap();
    assert_eq!(by_request.status.code(), Some(3));
    let words = |e: &str| {
        e.lines()
            .find(|l| l.starts_with("sx slice: "))
            .unwrap_or("")
            .to_owned()
    };
    assert_eq!(words(&err), words(&String::from_utf8_lossy(&by_request.stderr)));
    assert!(err.contains("The gantry hits tall."), "{err}");
    assert!(
        err.contains("To slice it anyway, add --allow-collisions."),
        "{err}"
    );
    let out = run(&["--allow-collisions"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!out.stdout.is_empty());
}

/// Smart layer heights a request turns on are planned once for the plate, so a layer height a project's object sets for
/// itself is not used: the result says which, as for an app or client that slices it.
#[test]
fn smart_layers_name_the_object_layer_heights_they_replace() {
    let dir = temp_dir(format!("sx-cli-smart-own-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("own.3mf");
    std::fs::write(
        &path,
        bambu_cube_3mf(&serde_json::json!({}), 1, &[("layer_height", "0.3")]),
    )
    .unwrap();
    let warnings = |config: serde_json::Value| {
        let req = serde_json::json!({
            "schemaVersion": 1,
            "meshes": {"p": path},
            "plate": {"objects": [{"id": "p", "mesh": "p"}]},
            "config": config,
        });
        let request = dir.join("request.json");
        std::fs::write(&request, req.to_string()).unwrap();
        let out = sx().args(["slice", "--request"]).arg(&request).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        v["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|w| w["message"].as_str())
            .filter(|m| m.starts_with("Smart layer heights"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        warnings(serde_json::json!({"layer_height": 0.2, "smart_layer": "quality"})),
        ["Smart layer heights replace the layer heights objects set for themselves (cube 0.3 mm)."]
    );
    assert!(warnings(serde_json::json!({"layer_height": 0.2})).is_empty());
}

/// A Snapmaker J1 request as `SlicerX` ships the printer (packages/profiles/machine.json and its start G-code), one
/// 10 mm cube with its left edge at `x`, on a plate named `plate`. The J1's start G-code picks the dual-head mode from
/// the plate's name: `IDEXDupl` prints a copy 162 mm to the right (`M605 S2 X162`), `IDEXMirr` a mirrored one.
fn j1_cube(x: f64, plate: Option<&str>) -> (std::process::Output, TempDir) {
    let profiles: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../profiles/machine.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let mut config = profiles["models"]["snapmaker-j1"]["machine"].clone();
    config["machine_start_gcode"] = serde_json::Value::String(shipped_start("snapmaker-j1"));
    config["printer_model"] = serde_json::json!("Snapmaker J1");
    config["layer_height"] = serde_json::json!(0.2);
    if let Some(p) = plate {
        config["plate_name"] = serde_json::json!(p);
    }
    cube_with(
        x,
        &format!("idex-{}-{x}-{}", std::process::id(), plate.unwrap_or("normal")),
        &config,
    )
}

/// A person's own Klipper printer preset for a dual-carriage machine, 300 x 300 mm, whose start G-code `start` sets
/// the carriages' mode, with one 10 mm cube with its left edge at `x`.
fn klipper_idex_cube(x: f64, start: &str) -> (std::process::Output, TempDir) {
    let config = serde_json::json!({
        "printer_model": "My dual carriage",
        "gcode_flavor": "klipper",
        "printable_area": ["0x0", "300x0", "300x300", "0x300"],
        "printable_height": 300,
        "nozzle_diameter": [0.4],
        "layer_height": 0.2,
        "skirt_loops": 0,
        "brim_type": "no_brim",
        "machine_start_gcode": start,
    });
    let tag = start
        .bytes()
        .fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    cube_with(x, &format!("klipper-{}-{x}-{tag}", std::process::id()), &config)
}

/// Slices one 10 mm cube with its left edge at `x` (y 95) with `config`, in a temp dir named after `tag`.
fn cube_with(x: f64, tag: &str, config: &serde_json::Value) -> (std::process::Output, TempDir) {
    let dir = temp_dir(format!("sx-cli-{tag}"));
    std::fs::create_dir_all(&*dir).unwrap();
    // a closed 10 mm cube, binary STL
    let v = [
        [0.0f32, 0.0, 0.0],
        [10.0, 0.0, 0.0],
        [10.0, 10.0, 0.0],
        [0.0, 10.0, 0.0],
        [0.0, 0.0, 10.0],
        [10.0, 0.0, 10.0],
        [10.0, 10.0, 10.0],
        [0.0, 10.0, 10.0],
    ];
    let t = [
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
    let mut stl = vec![0u8; 80];
    stl.extend_from_slice(&12u32.to_le_bytes());
    for tri in t {
        stl.extend_from_slice(&[0u8; 12]);
        for i in tri {
            for c in v[i] {
                stl.extend_from_slice(&c.to_le_bytes());
            }
        }
        stl.extend_from_slice(&[0u8; 2]);
    }
    let mesh = dir.join("cube10.stl");
    std::fs::write(&mesh, stl).unwrap();
    let req = serde_json::json!({
        "schemaVersion": 1,
        "meshes": { "cube": mesh.to_string_lossy() },
        "plate": { "objects": [{ "id": "o1", "name": "Cube", "mesh": "cube", "transform": [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, x, 95, 0, 1] }] },
        "config": config,
        "options": { "shards": 2 }
    });
    let mut child = sx()
        .args(["slice", "--request", "-", "--out-dir"])
        .arg(&*dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(req.to_string().as_bytes())
        .unwrap();
    (child.wait_with_output().unwrap(), dir)
}

#[test]
fn a_dual_head_copy_that_would_print_past_the_bed_is_refused() {
    // Duplication: the copy prints 162 mm to the right, so a cube at x 200..210 has its copy at 362..372, past the
    // J1's 324 mm of travel.
    let (out, _dir) = j1_cube(200.0, Some("IDEXDupl"));
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(
        err.contains("blocked by the safety preflight") && err.contains("M605 S2"),
        "{err}"
    );
    // Mirror: the copy mirrors about the middle of the travel, x 162.
    let (out, _dir) = j1_cube(200.0, Some("IDEXMirr"));
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("M605 S3"), "{err}");
}

#[test]
fn a_klipper_dual_carriage_copy_or_mirror_that_would_print_past_the_bed_is_refused() {
    // Copy: the command gives no distance, so the copy is taken half the 300 mm travel to the right; a cube at
    // x 200..210 has its copy at 350..360.
    let (out, _dir) = klipper_idex_cube(
        200.0,
        "G28\nSET_DUAL_CARRIAGE CARRIAGE=1\nSET_DUAL_CARRIAGE MODE=COPY",
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(
        err.contains("blocked by the safety preflight")
            && err.contains("SET_DUAL_CARRIAGE MODE=COPY")
            && err.contains("half the X travel is assumed"),
        "{err}"
    );
    // Mirror about x 150: the cube right of the middle is where the two heads would cross.
    let (out, _dir) = klipper_idex_cube(200.0, "G28\nSET_DUAL_CARRIAGE MODE=MIRROR");
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(
        err.contains("SET_DUAL_CARRIAGE MODE=MIRROR") && err.contains("where the two heads would cross"),
        "{err}"
    );
}

#[test]
fn a_klipper_dual_carriage_copy_on_the_left_half_and_one_head_still_slice() {
    // The copy of a cube at x 60..70 prints at 210..220 and the mirror at 230..240, on the bed.
    for mode in ["MODE=COPY", "MODE=MIRROR"] {
        let (out, dir) = klipper_idex_cube(60.0, &format!("G28\nSET_DUAL_CARRIAGE {mode}"));
        assert!(
            out.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let gcode = std::fs::read_to_string(dir.join("slice.gcode")).unwrap();
        assert!(
            gcode.contains(&format!("SET_DUAL_CARRIAGE {mode}")),
            "the start sets the mode"
        );
    }
    // Back to the primary carriage, or a macro the slice cannot see into: one head, anywhere on the bed.
    for start in [
        "SET_DUAL_CARRIAGE MODE=COPY\nSET_DUAL_CARRIAGE MODE=PRIMARY",
        "PRINT_START MODE=COPY",
    ] {
        let (out, _dir) = klipper_idex_cube(200.0, start);
        assert!(
            out.status.success(),
            "{start}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn a_dual_head_copy_on_the_left_half_and_a_normal_plate_still_slice() {
    // The same duplication with the cube at x 100..110: the copy, skirt and all, stays left of the strip at 312.
    let (out, dir) = j1_cube(100.0, Some("IDEXDupl"));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let gcode = std::fs::read_to_string(dir.join("slice.gcode")).unwrap();
    assert!(
        gcode.lines().any(|l| l.trim_start().starts_with("M605 S2 X162")),
        "the start sets duplication mode"
    );
    // Without a mode in the plate's name the J1 prints one part with either head, anywhere on the bed.
    let (out, dir) = j1_cube(200.0, None);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let gcode = std::fs::read_to_string(dir.join("slice.gcode")).unwrap();
    assert!(!gcode.contains("M605"));
}

/// A Bambu Studio style project of 20 x 20 x 8 mm boxes, one object per build item, centered on each item's `(x, y)`:
/// `plates` are the items of each plate, as the file writes them (a later plate's to the side of the first, where the
/// project lays it out). `settings` is its `Metadata/project_settings.config`; without it the file is no slicer's
/// project.
fn project_boxes_3mf(settings: Option<&str>, plates: &[&[(f32, f32)]]) -> Vec<u8> {
    use std::fmt::Write as _;
    let (mut res, mut build, mut config) = (String::new(), String::new(), String::new());
    let mut id = 0;
    let mut plate_xml = String::new();
    for (p, items) in plates.iter().enumerate() {
        let _ = write!(
            plate_xml,
            r#"<plate><metadata key="plater_id" value="{}"/>"#,
            p + 1
        );
        for (x, y) in *items {
            id += 1;
            let _ = write!(res, r#"<object id="{id}" type="model"><mesh><vertices>"#);
            for z in [0, 8] {
                for (a, b) in [(-10, -10), (10, -10), (-10, 10), (10, 10)] {
                    let _ = write!(res, r#"<vertex x="{a}" y="{b}" z="{z}"/>"#);
                }
            }
            res.push_str("</vertices><triangles>");
            for [a, b, c] in [
                [0, 2, 1],
                [1, 2, 3],
                [4, 5, 6],
                [5, 7, 6],
                [0, 1, 4],
                [1, 5, 4],
                [2, 6, 3],
                [3, 6, 7],
                [0, 4, 2],
                [2, 4, 6],
                [1, 3, 5],
                [3, 7, 5],
            ] {
                let _ = write!(res, r#"<triangle v1="{a}" v2="{b}" v3="{c}"/>"#);
            }
            res.push_str("</triangles></mesh></object>");
            let _ = write!(
                build,
                r#"<item objectid="{id}" transform="1 0 0 0 1 0 0 0 1 {x} {y} 0"/>"#
            );
            let _ = write!(
                config,
                r#"<object id="{id}"><metadata key="name" value="box{id}"/><metadata key="extruder" value="1"/></object>"#
            );
            let _ = write!(
                plate_xml,
                r#"<model_instance><metadata key="object_id" value="{id}"/></model_instance>"#
            );
        }
        plate_xml.push_str("</plate>");
    }
    let model = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><metadata name="Application">BambuStudio-02.08.02.61</metadata><resources>{res}</resources><build>{build}</build></model>"#
    );
    let objects = format!(r#"<?xml version="1.0" encoding="UTF-8"?><config>{config}{plate_xml}</config>"#);
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("3D/3dmodel.model", model.as_bytes()),
        ("Metadata/model_settings.config", objects.as_bytes()),
    ];
    if let Some(s) = settings {
        entries.push(("Metadata/project_settings.config", s.as_bytes()));
    }
    zip(&entries)
}

/// The `CENTER=` of each object a Klipper file defines, in order.
fn klipper_centers(gcode: &str) -> Vec<[f64; 2]> {
    gcode
        .lines()
        .filter(|l| l.starts_with("EXCLUDE_OBJECT_DEFINE "))
        .filter_map(|l| l.split(' ').find_map(|w| w.strip_prefix("CENTER=")))
        .map(|c| {
            let (x, y) = c.split_once(',').unwrap();
            [x.parse().unwrap(), y.parse().unwrap()]
        })
        .collect()
}

/// A slicer project's build items stay where the file puts them, within 0.01 mm, from `sx slice <file.3mf>` and from a
/// request alike: on its first plate, on a later plate (which the project lays out to the side of the first), and on a
/// machine whose printable area starts away from 0, 0. A 3MF that is no slicer's project is still centered on the bed
/// as one group.
#[test]
#[allow(clippy::too_many_lines, reason = "a table of cases")]
fn a_project_3mf_keeps_its_positions() {
    let dir = temp_dir(format!("sx-cli-keep-positions-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let settings = r#"{"printable_area":["0x0","256x0","256x256","0x256"]}"#;
    // plate 1: two boxes at the front left; plate 2: one at the back right, written a bed and a fifth to the right
    let plates: [&[(f32, f32)]; 2] = [&[(40.0, 50.0), (80.0, 50.0)], &[(507.2, 190.0)]];
    let write = |name: &str, bytes: Vec<u8>| {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    };
    let project = write("project.3mf", project_boxes_3mf(Some(settings), &plates));
    let plain = write("plain.3mf", project_boxes_3mf(None, &plates));
    // Two boxes 40 mm apart, a hair left of the middle: centering them as one group moves them `shift` mm to the
    // right. The shifts are the two measured on real plates, 0.4166 mm and 0.090 mm.
    let off = |shift: f32| {
        let x = 108.0 - shift;
        let items: [&[(f32, f32)]; 1] = [&[(x, 128.0), (x + 40.0, 128.0)]];
        (
            write(
                &format!("off-{shift}.3mf"),
                project_boxes_3mf(Some(settings), &items),
            ),
            write(&format!("off-plain-{shift}.3mf"), project_boxes_3mf(None, &items)),
        )
    };
    let (off_base, off_base_plain) = off(0.4166);
    let (off_fine, off_fine_plain) = off(0.090);
    let request = |model: &Path, plate: u32, config: &serde_json::Value| {
        let req = serde_json::json!({
            "schemaVersion": 1,
            "meshes": {"p": format!("{}#{plate}", model.display())},
            "plate": {"objects": [{"id": "p", "mesh": "p"}]},
            "config": config,
        });
        let out_dir = dir.join(format!("out-{}", rand_tag()));
        let path = dir.join(format!("{}.request.json", rand_tag()));
        std::fs::write(&path, req.to_string()).unwrap();
        let out = sx()
            .args(["slice", "--request"])
            .arg(&path)
            .arg("--out-dir")
            .arg(&out_dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        klipper_centers(&std::fs::read_to_string(out_dir.join("slice.gcode")).unwrap())
    };
    let near = |got: &[[f64; 2]], want: &[[f64; 2]], what: &str| {
        assert_eq!(got.len(), want.len(), "{what}: {got:?}");
        for (g, w) in got.iter().zip(want) {
            assert!(
                (g[0] - w[0]).abs() < 0.01 && (g[1] - w[1]).abs() < 0.01,
                "{what}: {got:?}, want {want:?}"
            );
        }
    };
    let mut shifted = klipper();
    shifted["printable_area"] = serde_json::json!(["10x5", "266x5", "266x261", "10x261"]);
    let cases = [
        (
            &off_base,
            1,
            &klipper(),
            vec![[107.5834, 128.0], [147.5834, 128.0]],
            "project 0.4166 mm off the middle",
        ),
        (
            &off_fine,
            1,
            &klipper(),
            vec![[107.91, 128.0], [147.91, 128.0]],
            "project 0.090 mm off the middle",
        ),
        (
            &off_base_plain,
            1,
            &klipper(),
            vec![[108.0, 128.0], [148.0, 128.0]],
            "plain file 0.4166 mm off the middle",
        ),
        (
            &off_fine_plain,
            1,
            &klipper(),
            vec![[108.0, 128.0], [148.0, 128.0]],
            "plain file 0.090 mm off the middle",
        ),
        (
            &project,
            1,
            &klipper(),
            vec![[40.0, 50.0], [80.0, 50.0]],
            "project plate 1",
        ),
        (&project, 2, &klipper(), vec![[200.0, 190.0]], "project plate 2"),
        (
            &project,
            1,
            &shifted,
            vec![[50.0, 55.0], [90.0, 55.0]],
            "project on a shifted area",
        ),
        // no project settings: the plate's items as one group in the middle of the 256 mm bed
        (
            &plain,
            1,
            &klipper(),
            vec![[108.0, 128.0], [148.0, 128.0]],
            "plain plate 1",
        ),
        (&plain, 2, &klipper(), vec![[128.0, 128.0]], "plain plate 2"),
        // and in the middle of the shifted area, 138, 133: a request's bed starts where the area does
        (
            &plain,
            1,
            &shifted,
            vec![[118.0, 133.0], [158.0, 133.0]],
            "plain plate 1 on a shifted area",
        ),
        (
            &plain,
            2,
            &shifted,
            vec![[138.0, 133.0]],
            "plain plate 2 on a shifted area",
        ),
    ];
    for (model, plate, config, want, what) in cases {
        let cli = klipper_centers(&plain_slice(
            &dir,
            model,
            config,
            &["--plate", &plate.to_string()],
        ));
        near(&cli, &want, &format!("sx slice, {what}"));
        near(&request(model, plate, config), &want, &format!("request, {what}"));
    }
}

/// The Snapmaker U1's printable area runs from 0.5, 1 to 270.5, 271, so its middle is 135.5, 136. A request with the
/// U1's 270 mm bed, as the app and MCP clients send it, places a plate the way `sx slice <file>` does: a 3MF that is
/// no slicer's project and a mesh without a transform go to that middle, and a project's build item keeps the file's
/// 135.5, 135.5.
#[test]
fn a_u1_plate_is_centered_on_its_printable_area() {
    let dir = temp_dir(format!("sx-cli-u1-middle-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let area = r#"["0.5x1","270.5x1","270.5x271","0.5x271"]"#;
    let mut config = klipper();
    config["printable_area"] = serde_json::from_str(area).unwrap();
    let write = |name: &str, bytes: Vec<u8>| {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    };
    let settings = format!(r#"{{"printable_area":{area}}}"#);
    let one: [&[(f32, f32)]; 1] = [&[(135.5, 135.5)]];
    let two: [&[(f32, f32)]; 1] = [&[(115.5, 135.5), (155.5, 135.5)]];
    let project = write("u1-project.3mf", project_boxes_3mf(Some(&settings), &one));
    let plain = write("u1-plain.3mf", project_boxes_3mf(None, &one));
    let plain_two = write("u1-plain-two.3mf", project_boxes_3mf(None, &two));
    let stl = std::path::PathBuf::from(fixture("cube.stl"));
    let request = |model: &Path| {
        let req = serde_json::json!({
            "schemaVersion": 1,
            "meshes": {"p": model.display().to_string()},
            "plate": {"bed": {"widthMm": 270, "depthMm": 270, "heightMm": 270}, "objects": [{"id": "p", "mesh": "p"}]},
            "config": config,
        });
        let out_dir = dir.join(format!("out-{}", rand_tag()));
        let path = dir.join(format!("{}.request.json", rand_tag()));
        std::fs::write(&path, req.to_string()).unwrap();
        let out = sx()
            .args(["slice", "--request"])
            .arg(&path)
            .arg("--out-dir")
            .arg(&out_dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        klipper_centers(&std::fs::read_to_string(out_dir.join("slice.gcode")).unwrap())
    };
    let cases: [(&Path, Vec<[f64; 2]>, &str); 4] = [
        (&project, vec![[135.5, 135.5]], "project"),
        (&plain, vec![[135.5, 136.0]], "plain file"),
        (
            &plain_two,
            vec![[115.5, 136.0], [155.5, 136.0]],
            "plain file of two items",
        ),
        (&stl, vec![[135.5, 136.0]], "mesh"),
    ];
    for (model, want, what) in cases {
        for (how, got) in [
            (
                "sx slice",
                klipper_centers(&plain_slice(&dir, model, &config, &[])),
            ),
            ("request", request(model)),
        ] {
            assert_eq!(got.len(), want.len(), "{how}, {what}: {got:?}");
            for (g, w) in got.iter().zip(&want) {
                assert!(
                    (g[0] - w[0]).abs() < 0.01 && (g[1] - w[1]).abs() < 0.01,
                    "{how}, {what}: {got:?}, want {want:?}"
                );
            }
        }
    }
}

/// The settings of a bare Bambu Studio project of two boxes on two filaments (so it has a prime tower), with none of
/// the keys its app reads differently when they are missing.
fn bare_bambu_settings() -> serde_json::Value {
    serde_json::json!({
        "printer_model": "Bambu Lab P1S", "enable_prime_tower": "1",
        "filament_colour": ["#ff0000", "#00ff00"], "nozzle_temperature": ["220", "225"],
        "layer_height": "0.2", "initial_layer_print_height": "0.2", "brim_width": "0", "skirt_loops": "0"
    })
}

/// A config block line of a G-code file: `; key = value`.
fn header_value<'a>(gcode: &'a str, key: &str) -> Option<&'a str> {
    let prefix = format!("; {key} = ");
    gcode.lines().find_map(|l| l.strip_prefix(prefix.as_str()))
}

/// The G-code of `request`, written as a file in `dir` so its mesh paths are relative to the project there.
fn request_gcode(dir: &Path, name: &str, request: &serde_json::Value) -> String {
    let path = dir.join(format!("{name}.json"));
    std::fs::write(&path, request.to_string()).unwrap();
    let out_dir = dir.join(name);
    let out = sx()
        .args(["slice", "--request"])
        .arg(&path)
        .arg("--out-dir")
        .arg(&out_dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::read_to_string(out_dir.join("slice.gcode")).unwrap()
}

/// `sx project-settings <project.3mf>` prints the settings `sx slice <project.3mf>` takes from the project: its own,
/// with our engine choices and its app's reading of the keys it lacks (a bare Bambu Studio project gets the rib tower,
/// 500 mm/s2 first layer travel and 100 percent internal bridges). A request that passes them as `config` prints the
/// same config block as `sx slice` does.
#[test]
fn sx_project_settings_prints_the_settings_sx_slice_takes() {
    let dir = temp_dir(format!("sx-cli-project-settings-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let project = dir.join("bare.3mf");
    std::fs::write(&project, bambu_two_boxes_3mf(&bare_bambu_settings())).unwrap();
    let out = sx().arg("project-settings").arg(&project).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let config: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(config["wipe_tower_wall_type"], "rib");
    assert_eq!(
        config["initial_layer_travel_acceleration"],
        serde_json::json!(["500"])
    );
    assert_eq!(config["internal_bridge_speed"], serde_json::json!(["100%"]));
    assert_eq!(config["precise_outer_wall"], true);
    assert_eq!(config["layer_height"], "0.2");

    let cli = sx()
        .arg("slice")
        .arg(&project)
        .args(["--plate", "1", "-o", "-"])
        .output()
        .unwrap();
    assert!(cli.status.success(), "{}", String::from_utf8_lossy(&cli.stderr));
    let cli = String::from_utf8_lossy(&cli.stdout).into_owned();
    let request = serde_json::json!({
        "schemaVersion": 1, "meshes": {"m": "bare.3mf#1"}, "plate": {"objects": [{"id": "m", "mesh": "m"}]},
        "config": config, "options": {"emitGcode": true}
    });
    let req = request_gcode(&dir, "from-settings", &request);
    let block = |g: &str| {
        g.lines()
            .skip_while(|l| !l.starts_with("; CONFIG_BLOCK_START"))
            .take_while(|l| !l.starts_with("; CONFIG_BLOCK_END"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert!(!block(&cli).is_empty());
    assert_eq!(block(&req), block(&cli));

    // A plain 3MF has no settings: an empty object. A missing path is a usage error.
    let plain = dir.join("plain.3mf");
    std::fs::write(&plain, box_3mf_by(None, None, &[])).unwrap();
    let out = sx().arg("project-settings").arg(&plain).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "{}");
    assert_eq!(
        sx().arg("project-settings").output().unwrap().status.code(),
        Some(2)
    );
}

/// With `options.projectDefaults`, a request that names a project file gets that project's app's reading of the keys
/// the request's config lacks, as `sx slice <project.3mf>` does; without it the config is taken as given. A project
/// another app wrote gets nothing, and a key the config sets stays.
#[test]
fn project_defaults_option_reads_the_named_projects_app() {
    let dir = temp_dir(format!("sx-cli-project-defaults-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("bare.3mf"), bambu_two_boxes_3mf(&bare_bambu_settings())).unwrap();
    let request = |options: serde_json::Value, config: serde_json::Value| {
        let mut o = serde_json::json!({"emitGcode": true});
        o.as_object_mut()
            .unwrap()
            .extend(options.as_object().unwrap().clone());
        serde_json::json!({
            "schemaVersion": 1, "meshes": {"m": "bare.3mf#1"}, "plate": {"objects": [{"id": "m", "mesh": "m"}]},
            "config": config, "options": o
        })
    };
    let given = bare_bambu_settings();
    let on = request_gcode(
        &dir,
        "on",
        &request(serde_json::json!({"projectDefaults": true}), given.clone()),
    );
    assert_eq!(header_value(&on, "wipe_tower_wall_type"), Some("rib"));
    assert_eq!(
        header_value(&on, "initial_layer_travel_acceleration"),
        Some("500")
    );
    assert_eq!(header_value(&on, "internal_bridge_speed"), Some("100%"));
    for (name, options) in [
        ("off", serde_json::json!({})),
        ("false", serde_json::json!({"projectDefaults": false})),
    ] {
        let g = request_gcode(&dir, name, &request(options, given.clone()));
        assert_eq!(
            header_value(&g, "wipe_tower_wall_type"),
            Some("rectangle"),
            "{name}"
        );
        assert_ne!(
            header_value(&g, "initial_layer_travel_acceleration"),
            Some("500"),
            "{name}"
        );
    }
    let mut own = given.clone();
    own["wipe_tower_wall_type"] = serde_json::json!("rectangle");
    let kept = request_gcode(
        &dir,
        "own",
        &request(serde_json::json!({"projectDefaults": true}), own),
    );
    assert_eq!(header_value(&kept, "wipe_tower_wall_type"), Some("rectangle"));
    assert_eq!(header_value(&kept, "internal_bridge_speed"), Some("100%"));

    std::fs::write(
        dir.join("orca.3mf"),
        box_3mf_by(Some("OrcaSlicer-2.3.0"), Some(given.to_string().as_bytes()), &[]),
    )
    .unwrap();
    let mut orca = request(serde_json::json!({"projectDefaults": true}), given);
    orca["meshes"]["m"] = serde_json::json!("orca.3mf");
    let g = request_gcode(&dir, "orca", &orca);
    assert_ne!(header_value(&g, "initial_layer_travel_acceleration"), Some("500"));
    assert_ne!(header_value(&g, "internal_bridge_speed"), Some("100%"));
}

#[test]
fn the_request_schema_has_project_defaults() {
    let out = sx().args(["schema", "request"]).output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        v["properties"]["options"]["properties"]["projectDefaults"]["type"],
        "boolean"
    );
}

/// The six per-object speeds a Bambu Studio project for a two-extruder printer writes for an object on the first
/// extruder: that extruder's value, then `nil` for the second, which the object leaves to the profile.
const PER_EXTRUDER: [&str; 6] = [
    "inner_wall_speed",
    "top_surface_speed",
    "sparse_infill_speed",
    "internal_solid_infill_speed",
    "gap_infill_speed",
    "support_speed",
];

/// The feed rates (mm/min) of the inner wall extrusions above the first layer.
fn inner_wall_feeds(gcode: &str) -> Vec<f64> {
    let (mut here, mut layer, mut feed, mut out) = (false, 0, 0.0, Vec::new());
    for l in gcode.lines() {
        if l.starts_with(";LAYER_CHANGE") || l.starts_with("; CHANGE_LAYER") {
            layer += 1;
        } else if let Some(f) = l.strip_prefix("; FEATURE: ").or_else(|| l.strip_prefix(";TYPE:")) {
            here = f.trim() == "Inner wall";
        } else if l.starts_with("G1 ") || l.starts_with("G2 ") || l.starts_with("G3 ") {
            if let Some(f) = l.split_whitespace().find_map(|w| w.strip_prefix('F')) {
                feed = f.parse().unwrap_or(feed);
            }
            if here && layer > 1 && l.contains(" E") && (l.contains(" X") || l.contains(" Y")) {
                out.push(feed);
            }
        }
    }
    out
}

/// A Bambu Studio project of two plates: a 20 mm cube with no settings of its own on plate 1, and one on plate 2 whose
/// object settings carry [`PER_EXTRUDER`] as "50,nil", as a project for a two-extruder printer does.
fn per_extruder_3mf() -> Vec<u8> {
    use std::fmt::Write as _;
    let cube = |id: u32| {
        format!(
            r#"<object id="{id}" type="model"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="20" y="0" z="0"/><vertex x="20" y="20" z="0"/><vertex x="0" y="20" z="0"/><vertex x="0" y="0" z="20"/><vertex x="20" y="0" z="20"/><vertex x="20" y="20" z="20"/><vertex x="0" y="20" z="20"/></vertices><triangles><triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="3" v3="2"/><triangle v1="4" v2="5" v3="6"/><triangle v1="4" v2="6" v3="7"/><triangle v1="0" v2="1" v3="5"/><triangle v1="0" v2="5" v3="4"/><triangle v1="1" v2="2" v3="6"/><triangle v1="1" v2="6" v3="5"/><triangle v1="2" v2="3" v3="7"/><triangle v1="2" v2="7" v3="6"/><triangle v1="3" v2="0" v3="4"/><triangle v1="3" v2="4" v3="7"/></triangles></mesh></object>"#
        )
    };
    let model = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><metadata name="Application">BambuStudio-02.08.02.61</metadata><resources>{}{}</resources><build><item objectid="1" transform="1 0 0 0 1 0 0 0 1 100 100 0"/><item objectid="2" transform="1 0 0 0 1 0 0 0 1 400 100 0"/></build></model>"#,
        cube(1),
        cube(2)
    );
    let own = PER_EXTRUDER.iter().fold(String::new(), |mut acc, k| {
        let _ = write!(acc, r#"<metadata key="{k}" value="50,nil"/>"#);
        acc
    });
    let plate = |n: u32| {
        format!(
            r#"<plate><metadata key="plater_id" value="{n}"/><model_instance><metadata key="object_id" value="{n}"/></model_instance></plate>"#
        )
    };
    let objects = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><config><object id="1"><metadata key="name" value="plain"/><metadata key="extruder" value="1"/></object><object id="2"><metadata key="name" value="slow"/><metadata key="extruder" value="1"/>{own}</object>{}{}</config>"#,
        plate(1),
        plate(2)
    );
    // The project's own speeds, per extruder, and no cooling slowdown so the G-code feeds are the settings'.
    let settings = serde_json::json!({
        "printer_model": "Bambu Lab P1S", "brim_width": "0", "brim_type": "no_brim",
        "inner_wall_speed": ["300", "300"], "sparse_infill_speed": ["270", "270"],
        "internal_solid_infill_speed": ["250", "250"], "top_surface_speed": ["200", "200"],
        "gap_infill_speed": ["250", "250"], "support_speed": ["150", "150"],
        "slow_down_for_layer_cooling": ["0"]
    })
    .to_string();
    zip(&[
        ("3D/3dmodel.model", model.as_bytes()),
        ("Metadata/project_settings.config", settings.as_bytes()),
        ("Metadata/model_settings.config", objects.as_bytes()),
    ])
}

/// `sx slice project.3mf --plate 2` on a plate whose object carries per-extruder values ("50,nil") prints them at the
/// first extruder's 50 mm/s. It used to warn that the values kept the default and then stop with exit code 1
/// (`config key inner_wall_speed: unexpected value`).
#[test]
fn a_project_plates_per_extruder_object_values_slice() {
    let dir = temp_dir(format!("sx-cli-per-extruder-plate-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("project.3mf");
    std::fs::write(&path, per_extruder_3mf()).unwrap();
    let out = sx()
        .arg("slice")
        .arg(&path)
        .args(["--plate", "2", "-o", "-"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(!stderr.contains("cannot use"), "{stderr}");
    let feeds = inner_wall_feeds(&String::from_utf8_lossy(&out.stdout));
    assert!(!feeds.is_empty(), "inner walls above the first layer");
    assert!(
        feeds.iter().all(|f| (f - 3000.0).abs() < 1e-6),
        "50 mm/s inner walls: {feeds:?}"
    );
    // Plate 1's cube keeps the project's 300 mm/s.
    let out = sx()
        .arg("slice")
        .arg(&path)
        .args(["--plate", "1", "-o", "-"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let feeds = inner_wall_feeds(&String::from_utf8_lossy(&out.stdout));
    assert!(
        !feeds.is_empty() && feeds.iter().all(|f| (f - 18000.0).abs() < 1e-6),
        "{feeds:?}"
    );
    // A request naming the plate reads the same.
    let req = serde_json::json!({
        "schemaVersion": 1,
        "meshes": { "p": "project.3mf#2" },
        "plate": { "objects": [{ "id": "o1", "mesh": "p" }] },
        "config": { "brim_width": 0, "slow_down_for_layer_cooling": false, "inner_wall_speed": 300 },
        "options": {}
    });
    let request = dir.join("request.json");
    std::fs::write(&request, req.to_string()).unwrap();
    let out_dir = dir.join("out");
    let out = sx()
        .args(["slice", "--request"])
        .arg(&request)
        .arg("--out-dir")
        .arg(&out_dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let gcode = std::fs::read_to_string(out_dir.join("slice.gcode")).unwrap();
    let feeds = inner_wall_feeds(&gcode);
    assert!(
        !feeds.is_empty() && feeds.iter().all(|f| (f - 3000.0).abs() < 1e-6),
        "{feeds:?}"
    );
}

/// A request whose object carries per-extruder values ("50,nil") in `objects[].settings` slices with the first
/// extruder's value; it used to stop with exit code 3 (`config key inner_wall_speed: unexpected value`).
#[test]
fn a_requests_per_extruder_object_values_slice() {
    let dir = temp_dir(format!("sx-cli-per-extruder-request-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let own: serde_json::Map<String, serde_json::Value> = PER_EXTRUDER
        .iter()
        .map(|k| ((*k).to_owned(), serde_json::json!("50,nil")))
        .collect();
    let req = serde_json::json!({
        "schemaVersion": 1,
        "meshes": { "cube": fixture("cube.stl") },
        "plate": { "objects": [{ "id": "o1", "mesh": "cube", "settings": own }] },
        "config": { "brim_width": 0, "slow_down_for_layer_cooling": false, "inner_wall_speed": 300 },
        "options": {}
    });
    let request = dir.join("request.json");
    std::fs::write(&request, req.to_string()).unwrap();
    let out_dir = dir.join("out");
    let out = sx()
        .args(["slice", "--request"])
        .arg(&request)
        .arg("--out-dir")
        .arg(&out_dir)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(!stderr.contains("cannot use"), "{stderr}");
    let gcode = std::fs::read_to_string(out_dir.join("slice.gcode")).unwrap();
    let feeds = inner_wall_feeds(&gcode);
    assert!(!feeds.is_empty(), "inner walls above the first layer");
    assert!(
        feeds.iter().all(|f| (f - 3000.0).abs() < 1e-6),
        "50 mm/s inner walls: {feeds:?}"
    );
}

/// A request without any printer settings (no `printable_area` or `bed_shape`, no `machine_max_` or `machine_min_`
/// keys) still slices, exit 0, but says so: a `no_machine_profile` warning in `warnings` and in `configReport`, and a
/// line on stderr, so a time on engine defaults is not read as one for the printer. A plate `bed` alone is not printer
/// settings. One printer key, or a whole printer's config, leaves the warning out.
#[test]
fn a_request_without_printer_settings_warns_no_machine_profile() {
    let slice = |req: &serde_json::Value| {
        let mut child = sx()
            .args(["slice", "--request", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(req.to_string().as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        (v, String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let codes = |v: &serde_json::Value, at: &str| -> Vec<String> {
        v.pointer(at)
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|w| w["code"].as_str())
            .filter(|c| *c == "no_machine_profile")
            .map(str::to_owned)
            .collect()
    };
    let request = |config: serde_json::Value| {
        serde_json::json!({
            "schemaVersion": 1,
            "meshes": { "cube": fixture("cube.stl") },
            "plate": { "bed": { "widthMm": 270, "depthMm": 270, "heightMm": 270 }, "objects": [{ "mesh": "cube" }] },
            "config": config,
            "options": { "emitPreview": false }
        })
    };
    let text = "No printer settings given; times and motion use engine defaults. Send the printer's printable_area and machine_max_ keys in config (slicerx_get_profile with a machine: profile, or sx project-settings for a project).";
    for config in [
        serde_json::json!({}),
        serde_json::json!({"layer_height": 0.2, "printer_model": "Snapmaker U1"}),
    ] {
        let (v, err) = slice(&request(config.clone()));
        let warning = v["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["code"] == "no_machine_profile")
            .unwrap_or_else(|| panic!("{config}: {}", v["warnings"]));
        assert_eq!(warning["message"], text);
        assert_eq!(
            codes(&v, "/configReport/warnings"),
            ["no_machine_profile"],
            "{config}"
        );
        assert_eq!(v["configReport"]["warnings"][0]["message"], text);
        assert!(err.contains(&format!("warning: {text}")), "{err}");
        assert!(!text.contains(['\u{2013}', '\u{2014}']));
    }
    // Any printer key, or a printer's whole config, is printer settings.
    for config in [
        serde_json::json!({"printable_area": ["0x0", "270x0", "270x270", "0x270"]}),
        serde_json::json!({"bed_shape": "0x0,270x0,270x270,0x270"}),
        serde_json::json!({"machine_max_acceleration_x": [20000]}),
        serde_json::json!({"machine_min_travel_rate": [0]}),
    ] {
        let (v, err) = slice(&request(config.clone()));
        assert!(codes(&v, "/warnings").is_empty(), "{config}: {}", v["warnings"]);
        assert!(codes(&v, "/configReport/warnings").is_empty(), "{config}");
        assert!(!err.contains("No printer settings given"), "{err}");
    }
    let p1s: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(fixture("xmark-p1s-request.json")).unwrap()).unwrap();
    let (v, _) = slice(&request(p1s["config"].clone()));
    assert!(codes(&v, "/warnings").is_empty(), "{}", v["warnings"]);
    // The result schema lists the code.
    let out = sx().args(["schema", "result"]).output().unwrap();
    let schema: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let listed = schema["properties"]["warnings"]["items"]["properties"]["code"]["enum"].to_string();
    assert!(listed.contains("\"no_machine_profile\""), "{listed}");
    assert!(
        schema["properties"]["configReport"]["properties"]["warnings"].is_object(),
        "{}",
        schema["properties"]["configReport"]
    );
}

/// `placement`: `"center"` (the default) centers a 3MF plate on the bed as a whole; `"keep"` slices its build items where
/// the file puts them, from the front left corner of the printable area, and refuses (exit 3) a plate that lands
/// partly off that area, naming each part and how far it hangs over. A mesh file has no placement of its own, so an
/// STL is centered under either.
#[test]
fn placement_keep_slices_a_3mf_where_the_file_puts_it() {
    let dir = temp_dir(format!("sx-cli-placement-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let write = |name: &str, bytes: &[u8]| {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p.display().to_string()
    };
    let cube = [[20.0, 20.0, 10.0]];
    let one = write("at-80-100.3mf", &boxes_3mf(&cube, &[(0, 80.0, 100.0)]));
    let two = write(
        "two.3mf",
        &boxes_3mf(&cube, &[(0, 80.0, 100.0), (0, 150.0, 60.0)]),
    );
    let off = write("off.3mf", &boxes_3mf(&cube, &[(0, 265.0, 100.0)]));
    let corner = write(
        "corner.3mf",
        &boxes_3mf(&cube, &[(0, 80.0, 100.0), (0, 2.0, 268.5)]),
    );
    let stl = write("cube.stl", box_stl([0.0; 3], [20.0, 20.0, 10.0]).as_bytes());
    let u1 = serde_json::json!(["0.5x1", "270.5x1", "270.5x271", "0.5x271"]);
    let body = |mesh: &str, placement: Option<&str>, area: Option<&serde_json::Value>| {
        let mut config = klipper();
        if let Some(a) = area {
            config["printable_area"] = a.clone();
        }
        let mut plate = serde_json::json!({
            "bed": {"widthMm": 270, "depthMm": 270, "heightMm": 270},
            "objects": [{"mesh": mesh}],
        });
        if let Some(p) = placement {
            plate["placement"] = serde_json::json!(p);
        }
        serde_json::json!({"schemaVersion": 1, "plate": plate, "config": config})
    };
    let run = |mesh: &str, placement: Option<&str>, area: Option<&serde_json::Value>| {
        let (status, _, err) = slice_body(&body(mesh, placement, area));
        (status, err)
    };
    let centers_of = |request: &serde_json::Value| {
        let d = temp_dir(format!("sx-cli-placement-{}-{}", std::process::id(), rand_tag()));
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("request.json");
        std::fs::write(&path, request.to_string()).unwrap();
        let out = sx()
            .args(["slice", "--request"])
            .arg(&path)
            .arg("--out-dir")
            .arg(d.join("out"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{request}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        klipper_centers(&std::fs::read_to_string(d.join("out/slice.gcode")).unwrap())
    };
    let centers = |mesh: &str, placement: Option<&str>, area: Option<&serde_json::Value>| {
        centers_of(&body(mesh, placement, area))
    };
    // Today's behavior is the default: the plate centered on the bed.
    assert_eq!(centers(&one, None, None), [[135.0, 135.0]]);
    assert_eq!(centers(&one, Some("center"), None), [[135.0, 135.0]]);
    // keep: where the file puts the cube, plus the corner of the printable area (0.5, 1 on the Snapmaker U1).
    assert_eq!(centers(&one, Some("keep"), None), [[80.0, 100.0]]);
    assert_eq!(centers(&one, Some("keep"), Some(&u1)), [[80.5, 101.0]]);
    assert_eq!(centers(&two, Some("keep"), None), [[80.0, 100.0], [150.0, 60.0]]);
    // A 3MF the request keeps as one object (here for its brim ears) moves the same way.
    let mut whole = body(&one, Some("keep"), Some(&u1));
    whole["plate"]["objects"][0]["brimPoints"] = serde_json::json!([[0, -10, 0, 3]]);
    assert_eq!(centers_of(&whole), [[80.5, 101.0]]);
    // An STL has no placement: centered under keep too.
    assert_eq!(centers(&stl, Some("keep"), None), [[135.0, 135.0]]);
    assert_eq!(centers(&stl, Some("keep"), Some(&u1)), [[135.5, 136.0]]);
    // Off the bed: refused as invalid input, naming the part and the overhang. Centered, the same file slices.
    let (status, err) = run(&off, Some("keep"), None);
    assert_eq!(status.code(), Some(3), "{err}");
    let text = "Object_1 is 5 mm past the right edge of the printable area (X 0 to 270, Y 0 to 270 mm) where the file places it; move it in the file or slice with placement \"center\"";
    assert!(err.contains(text), "{err}");
    assert!(!err.contains(['\u{2013}', '\u{2014}']), "{err}");
    assert_eq!(centers(&off, Some("center"), None), [[135.0, 135.0]]);
    // Each part off the area is named, with every edge it crosses.
    let (status, err) = run(&corner, Some("keep"), None);
    assert_eq!(status.code(), Some(3), "{err}");
    assert!(
        err.contains(
            "Object_2 is 8 mm past the left edge and 8.5 mm past the back edge of the printable area"
        ),
        "{err}"
    );
    assert!(!err.contains("Object_1 is"), "{err}");
    // An unknown placement is invalid input, and the schema lists the three.
    let (status, err) = run(&one, Some("left"), None);
    assert_eq!(status.code(), Some(3), "{err}");
    let out = sx().args(["schema", "request"]).output().unwrap();
    let schema: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        schema["properties"]["plate"]["properties"]["placement"]["enum"],
        serde_json::json!(["center", "keep", "arrange"])
    );
}

/// A project plate sliced as a client sends it, with smart layers on: a 2 mm box with a setting of its own beside a
/// 1.05 mm block, each made of two halves on filaments 1 and 2 (tests/fixtures/smart-tops/two-color-short.3mf). The
/// block is sliced on the plate's layer tops in a session of its own, and its top falls in the lower half of a plate
/// layer.
#[test]
fn smart_layers_slice_a_shorter_two_color_object() {
    let dir = temp_dir(format!("sx-cli-smart-tops-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let req = serde_json::json!({
        "schemaVersion": 1,
        "meshes": {"m0": format!("{}#1", fixture("smart-tops/two-color-short.3mf"))},
        "plate": {"objects": [{"id": "o0", "mesh": "m0"}]},
        "config": {
            "layer_height": 0.2,
            "initial_layer_print_height": 0.2,
            "smart_layer": "quality",
            "smart_layer_min_height": 0.15,
            "smart_layer_max_height": 0.2,
        },
        "options": {"emitGcode": true},
    });
    let request = dir.join("request.json");
    std::fs::write(&request, req.to_string()).unwrap();
    let out = sx()
        .args(["slice", "--request"])
        .arg(&request)
        .arg("--out-dir")
        .arg(&dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let z = v["layerZ"].as_array().unwrap();
    assert!((z.last().unwrap().as_f64().unwrap() - 2.0).abs() < 1e-3, "{z:?}");
}
