// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The flush-rim rule's and the loft-end guards' switches and counts are for tests only: they build only with the
// routine-probe feature, which no release build turns on, and the WebAssembly module never has them. The rule and the
// guards are in every build.
use std::path::Path;

const NAMES: [&str; 8] = [
    "sx_brep_flush_rule",
    "sx_brep_flush_refusals",
    "flush_rule",
    "flush_refusals",
    "sx_brep_loft_guards",
    "sx_brep_guard_refusals",
    "loft_guards",
    "guard_refusals",
];

fn read(path: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(path)).expect(path)
}

#[test]
fn the_webassembly_module_has_no_flush_probe() {
    let wasm =
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("lib/sx_brep.wasm")).expect("the module");
    for name in NAMES {
        assert!(
            !wasm.windows(name.len()).any(|w| w == name.as_bytes()),
            "lib/sx_brep.wasm has {name}"
        );
    }
    assert!(
        !read("scripts/build-wasm.sh").contains("SX_BREP_FLUSH_PROBE"),
        "the module build turns the probe on"
    );
}

#[test]
fn the_flush_probe_builds_only_with_the_routine_probe_feature() {
    // every line of the wrapper that names the switch or the count is inside its #ifdef
    let cpp = read("cpp/sx_brep.cpp");
    let mut inside = false;
    for (i, line) in cpp.lines().enumerate() {
        let t = line.trim();
        if t == "#ifdef SX_BREP_FLUSH_PROBE" {
            assert!(!inside, "line {}: nested", i + 1);
            inside = true;
        } else if inside && (t.starts_with("#endif") || t.starts_with("#else")) {
            inside = false;
        } else if NAMES.iter().any(|n| line.contains(n)) {
            assert!(inside, "line {} is built without the probe: {line}", i + 1);
        }
    }
    assert!(!inside, "an #ifdef SX_BREP_FLUSH_PROBE is never closed");
    // and build.rs defines it only in the routine-probe branch
    let build = read("build.rs");
    assert_eq!(
        build.matches("SX_BREP_FLUSH_PROBE").count(),
        1,
        "build.rs defines the probe once"
    );
    let branch = build
        .split("if std::env::var_os(\"CARGO_FEATURE_ROUTINE_PROBE\").is_some() {")
        .nth(1)
        .and_then(|rest| rest.split("\n    }").next())
        .expect("build.rs has the routine-probe branch");
    assert!(
        branch.contains("SX_BREP_FLUSH_PROBE"),
        "the probe is defined outside the routine-probe branch"
    );
}
