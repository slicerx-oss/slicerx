// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! The Bambu Lab P3C's start, end, layer change, filament change, pause and time lapse G-code as `SlicerX` ships it
//! (the `maker_bambu_p3c` family of packages/profiles/gcode-written.json): the stock text of the maker's 02.09.02.62
//! presets, byte for byte as the stock script table records it.

use serde_json::Value;
use sha2::{Digest, Sha256};
mod common;

fn root() -> String {
    format!("{}/../..", env!("CARGO_MANIFEST_DIR"))
}

fn read(path: &str) -> Value {
    serde_json::from_slice(&std::fs::read(format!("{}/{path}", root())).unwrap()).unwrap()
}

/// The shipped P3C family.
fn family() -> Value {
    let doc = common::shipped_gcode::doc();
    let name = doc["models"]["bambu-p3c"]
        .as_str()
        .expect("the P3C has a G-code family")
        .to_owned();
    doc["families"][name].clone()
}

#[test]
fn the_shipped_p3c_family_is_the_makers_stock_text() {
    // Each script byte for byte as the maker's 02.09.02.62 presets give it: the exact fingerprints the stock script
    // table records for the P3C.
    let f = family();
    let table = read("packages/core/data/canonical-stock.json");
    for (part, key) in [
        ("start", "machine_start_gcode"),
        ("end", "machine_end_gcode"),
        ("layerChange", "layer_change_gcode"),
        ("changeFilament", "change_filament_gcode"),
        ("pause", "machine_pause_gcode"),
        ("timeLapse", "time_lapse_gcode"),
    ] {
        let text = f[part].as_str().unwrap();
        let hash = Sha256::digest(text.as_bytes())
            .iter()
            .fold(String::new(), |mut h, b| {
                use std::fmt::Write as _;
                let _ = write!(h, "{b:02x}");
                h
            });
        let stock = table["scripts"].as_array().unwrap().iter().any(|s| {
            s["identity"]["model"] == "bambu-p3c"
                && s["key"] == key
                && s["version"] == "2.9.2"
                && s["exactFingerprint"] == hash.as_str()
        });
        assert!(stock, "{part} is not the maker's stock {key}");
    }
    for part in [
        "beforeLayerChange",
        "templateCustom",
        "wrappingDetection",
        "fileStart",
    ] {
        assert_eq!(f[part], "", "{part}: the maker's presets leave it empty");
    }
}
