// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! Driver contract suite against the protocol fakes in `@slicerx/mock-printers`.
#![allow(clippy::unwrap_used, clippy::expect_used)]
mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Case, Mocks, config, expect_code, job_file, paced_printer, run_contract, secrets, wait_state};
use sx_connect::drivers::{
    AnycubicConnector, BambuConnector, CrealityConnector, DuetConnector, ElegooConnector, MoonrakerConnector,
    OctoPrintConnector, PrusaLinkConnector, SnapmakerConnector, UltiMakerConnector,
};
use sx_connect::{ErrorCode, JobKind, MemoryGate, PrinterConnector, PrinterState, StartOptions};

fn toolhead_test_hash(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;
    Sha256::digest(data).iter().fold(String::new(), |mut out, byte| {
        write!(&mut out, "{byte:02x}").unwrap();
        out
    })
}

fn toolhead_job_file() -> sx_connect::JobFile {
    let data = b"T0\nG1 X10 E1\n".to_vec();
    sx_connect::JobFile {
        name: "mapped.gcode".into(),
        kind: JobKind::Gcode,
        sha256: toolhead_test_hash(&data),
        data,
    }
}

async fn http_case(
    connector: &dyn PrinterConnector,
    mock: &str,
    plugin: &str,
    camera: bool,
    gcode: bool,
    gate: Arc<MemoryGate>,
) {
    let mocks = Mocks::start(mock, &[]).await;
    let cfg = config("bay-x", plugin, mocks.port(mock));
    let session = connector.connect(&cfg, &secrets(&[])).await.unwrap();
    let case = Case {
        mocks: &mocks,
        mock,
        id: "bay-x",
        file: job_file("cube.gcode", JobKind::Gcode),
        start: StartOptions::default(),
        gate,
        camera,
        gcode,
    };
    run_contract(session.as_ref(), &case).await;
}

#[tokio::test]
async fn u1_toolhead_planning_reads_loaded_filaments_without_printer_actions() {
    use std::collections::BTreeMap;
    use sx_connect::toolhead_map::{ToolheadMatch, ToolheadNeed};
    let mocks = Mocks::start("snapmaker-u1", &[]).await;
    let gate = Arc::new(MemoryGate::new());
    let connectors: Vec<(&str, Box<dyn PrinterConnector>)> = vec![
        ("moonraker", Box::new(MoonrakerConnector::new(gate.clone()))),
        ("snapmaker", Box::new(SnapmakerConnector::new(gate))),
    ];
    for (plugin, connector) in connectors {
        let cfg = config("u1", plugin, mocks.port("snapmaker-u1"));
        let session = connector.connect(&cfg, &secrets(&[])).await.unwrap();
        let before = mocks.state().await;
        let needs = [ToolheadNeed {
            tool: 0,
            material: "PETG".into(),
            color: "#00ff00".into(),
        }];
        let plan = session.plan_toolheads(&needs, &BTreeMap::new()).await.unwrap();
        assert!(plan.ready);
        assert_eq!(plan.assignments[0].physical_tool, Some(1));
        assert_eq!(plan.assignments[0].status, ToolheadMatch::Match);
        assert!(!plan.toolheads[2].loaded);
        let wrong = session
            .plan_toolheads(&needs, &BTreeMap::from([(0, 0)]))
            .await
            .unwrap();
        assert!(wrong.ready);
        assert!(wrong.assignments[0].material_mismatch);
        assert_eq!(wrong.assignments[0].status, ToolheadMatch::Selected);
        let data = b"M104 T0 S230\nT0\nM109 T0 S230\nM116 T0 ; T0 untouched\nSET_PRESSURE_ADVANCE EXTRUDER=extruder0 ADVANCE=0.02\nG1 X10 E1\n".to_vec();
        let source = sx_connect::JobFile {
            name: "mapped.gcode".to_owned(),
            kind: JobKind::Gcode,
            sha256: toolhead_test_hash(&data),
            data,
        };
        let (prepared, read_back) = session
            .prepare_toolheads(source, &needs, &BTreeMap::from([(0, 1)]))
            .await
            .unwrap();
        assert!(read_back.ready);
        assert_eq!(read_back.changed_lines, 5);
        assert!(
            std::str::from_utf8(&prepared.data)
                .unwrap()
                .ends_with("M104 T1 S230\nT1\nM109 T1 S230\nM116 T1 ; T0 untouched\nSET_PRESSURE_ADVANCE EXTRUDER=extruder1 ADVANCE=0.02\nG1 X10 E1\n")
        );
        assert_eq!(prepared.sha256, toolhead_test_hash(&prepared.data));
        assert_eq!(mocks.state().await["log"], before["log"]);
        assert_eq!(
            mocks.state().await["snapmaker-u1"]["log"],
            before["snapmaker-u1"]["log"]
        );
    }
}

#[tokio::test]
async fn u1_color_first_choices_and_missing_spool_data_are_read_only() {
    use std::collections::BTreeMap;
    use sx_connect::toolhead_map::ToolheadNeed;
    let mocks = Mocks::start("snapmaker-u1", &[]).await;
    let connector = SnapmakerConnector::new(Arc::new(MemoryGate::new()));
    let cfg = config("u1", "snapmaker", mocks.port("snapmaker-u1"));
    let session = connector.connect(&cfg, &secrets(&[])).await.unwrap();
    let before = mocks.state().await["snapmaker-u1"]["log"].clone();
    let mut needs = vec![ToolheadNeed {
        tool: 0,
        material: "PLA".into(),
        color: "00ff00".into(),
    }];
    let plan = session.plan_toolheads(&needs, &BTreeMap::new()).await.unwrap();
    assert_eq!(plan.assignments[0].physical_tool, Some(1));
    assert!(plan.assignments[0].material_mismatch);
    assert!(!plan.assignments[0].color_mismatch);
    assert!(plan.requires_confirmation);
    needs[0].color = "fe0000".into();
    let plan = session.plan_toolheads(&needs, &BTreeMap::new()).await.unwrap();
    assert_eq!(plan.assignments[0].physical_tool, Some(0));
    assert!(!plan.requires_confirmation);
    needs.push(ToolheadNeed {
        tool: 1,
        ..needs[0].clone()
    });
    let plan = session.plan_toolheads(&needs, &BTreeMap::new()).await.unwrap();
    assert_ne!(
        plan.assignments[0].physical_tool,
        plan.assignments[1].physical_tool
    );
    assert!(plan.requires_confirmation);
    let empty = session
        .plan_toolheads(&needs, &BTreeMap::from([(0, 2), (1, 0)]))
        .await
        .unwrap();
    assert!(empty.ready);
    assert!(empty.assignments[0].empty);
    assert!(empty.requires_confirmation);
    assert_u1_color_preferences(session.as_ref(), &mocks).await;
    assert_u1_global_color_choices(session.as_ref(), &mocks).await;
    mocks
        .control("/u1", serde_json::json!({"omitSpoolData":true}))
        .await;
    let unknown = session.plan_toolheads(&needs, &BTreeMap::new()).await.unwrap();
    assert!(!unknown.head_data_available);
    assert!(!unknown.ready);
    assert!(
        unknown
            .assignments
            .iter()
            .all(|a| a.alternatives == vec![0, 1, 2, 3])
    );
    let manual = session
        .plan_toolheads(&needs, &BTreeMap::from([(0, 3), (1, 1)]))
        .await
        .unwrap();
    assert!(manual.ready);
    let mut source = toolhead_job_file();
    source.data.extend_from_slice(b"T1\nG1 X20 E2\n");
    source.sha256 = toolhead_test_hash(&source.data);
    let (file, read_back) = session
        .prepare_toolheads(source, &needs, &BTreeMap::from([(0, 3), (1, 1)]))
        .await
        .unwrap();
    assert_eq!(read_back.changed_lines, 1);
    assert!(
        std::str::from_utf8(&file.data)
            .unwrap()
            .ends_with("T3\nG1 X10 E1\nT1\nG1 X20 E2\n")
    );
    assert_eq!(mocks.state().await["snapmaker-u1"]["log"], before);
}

async fn assert_u1_global_color_choices(session: &dyn sx_connect::PrinterSession, mocks: &Mocks) {
    use std::collections::BTreeMap;
    use sx_connect::toolhead_map::ToolheadNeed;
    mocks
        .control(
            "/u1",
            serde_json::json!({"filamentColors":["00FF00FF","FF0000FF","","FF0000FF"]}),
        )
        .await;
    let needs = ["00fa00", "00ff00"].map(|color| ToolheadNeed {
        tool: u8::from(color == "00ff00"),
        material: "PLA".into(),
        color: color.into(),
    });
    let plan = session.plan_toolheads(&needs, &BTreeMap::new()).await.unwrap();
    assert_eq!(plan.assignments[1].physical_tool, Some(0));
    assert_ne!(plan.assignments[0].physical_tool, Some(0));
}

async fn assert_u1_color_preferences(session: &dyn sx_connect::PrinterSession, mocks: &Mocks) {
    use std::collections::BTreeMap;
    use sx_connect::toolhead_map::ToolheadNeed;
    let nearest = session
        .plan_toolheads(
            &[ToolheadNeed {
                tool: 0,
                material: "PETG".into(),
                color: "ff3300".into(),
            }],
            &BTreeMap::new(),
        )
        .await
        .unwrap();
    assert_eq!(nearest.assignments[0].physical_tool, Some(0));
    assert!(nearest.assignments[0].color_mismatch);
    assert!(nearest.assignments[0].material_mismatch);
    mocks
        .control(
            "/u1",
            serde_json::json!({"filamentColors":["FF0000FF","FF0000FF","","FF0000FF"]}),
        )
        .await;
    let tied = session
        .plan_toolheads(
            &[ToolheadNeed {
                tool: 0,
                material: "PETG".into(),
                color: "ff0000".into(),
            }],
            &BTreeMap::new(),
        )
        .await
        .unwrap();
    assert_eq!(tied.assignments[0].physical_tool, Some(1));
    let repeated = (0..5)
        .map(|tool| ToolheadNeed {
            tool,
            material: "PLA".into(),
            color: "ff0000".into(),
        })
        .collect::<Vec<_>>();
    let spare = session.plan_toolheads(&repeated, &BTreeMap::new()).await.unwrap();
    assert_eq!(
        spare.assignments[..3]
            .iter()
            .filter_map(|a| a.physical_tool)
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        3
    );
    assert!(spare.assignments[3..].iter().all(|a| a.physical_tool == Some(0)));
    mocks
        .control(
            "/u1",
            serde_json::json!({"filamentColors":["00FA00FF","FF0000FF","","FF0000FF"]}),
        )
        .await;
    let near_green = session
        .plan_toolheads(
            &[ToolheadNeed {
                tool: 0,
                material: "PLA".into(),
                color: "00ff00".into(),
            }],
            &BTreeMap::new(),
        )
        .await
        .unwrap();
    assert_eq!(near_green.assignments[0].physical_tool, Some(0));
    assert!(near_green.assignments[0].color_mismatch);
    assert!(near_green.requires_confirmation);
}

#[tokio::test]
async fn u1_prepared_start_checks_bytes_and_loaded_filament_before_setting_the_map() {
    use std::collections::BTreeMap;
    use sx_connect::{Action, params, toolhead_map::ToolheadNeed};
    let mocks = Mocks::start("snapmaker-u1", &[]).await;
    let gate = Arc::new(MemoryGate::new());
    let connector = MoonrakerConnector::new(gate.clone());
    let cfg = config("u1", "moonraker", mocks.port("snapmaker-u1"));
    let session = connector.connect(&cfg, &secrets(&[])).await.unwrap();
    let source = toolhead_job_file();
    let needs = [ToolheadNeed {
        tool: 0,
        material: "PLA".into(),
        color: "ff0000".into(),
    }];
    let (file, _) = session
        .prepare_toolheads(source, &needs, &BTreeMap::from([(0, 0)]))
        .await
        .unwrap();
    let before = mocks.state().await["snapmaker-u1"]["log"].clone();
    let mut corrupt = file.clone();
    corrupt.data.extend_from_slice(b"G1 X20\n");
    let token = gate.mint(
        Action::Upload,
        "u1",
        &params::upload("u1", &corrupt.name, &corrupt.sha256),
    );
    assert!(session.upload(corrupt, &token).await.is_err());
    assert_eq!(mocks.state().await["snapmaker-u1"]["log"], before);
    let token = gate.mint(
        Action::Upload,
        "u1",
        &params::upload("u1", &file.name, &file.sha256),
    );
    let remote = session.upload(file, &token).await.unwrap();
    assert_eq!(mocks.state().await["snapmaker-u1"]["state"], "idle");
    let mut changed = remote.clone();
    changed.sha256 = Some("0".repeat(64));
    let opts = StartOptions::default();
    let token = gate.mint(Action::Start, "u1", &params::start("u1", &changed, &opts));
    assert!(session.start(&changed, opts, &token).await.is_err());
    mocks
        .control(
            "/fault",
            serde_json::json!({"mock":"snapmaker-u1", "kind":"runout"}),
        )
        .await;
    let before = mocks.state().await["snapmaker-u1"]["log"].clone();
    let opts = StartOptions::default();
    let token = gate.mint(Action::Start, "u1", &params::start("u1", &remote, &opts));
    assert!(session.start(&remote, opts, &token).await.is_err());
    assert_eq!(mocks.state().await["snapmaker-u1"]["log"], before);
    mocks
        .control(
            "/fault",
            serde_json::json!({"mock":"snapmaker-u1", "kind":"clear"}),
        )
        .await;
    // a new session recovers the mapping from the remote file rather than a local cache.
    let session = connector.connect(&cfg, &secrets(&[])).await.unwrap();
    mocks
        .control(
            "/u1",
            serde_json::json!({"filamentColors":["0000FFFF","00FF00FF","","000000FF"]}),
        )
        .await;
    let before = mocks.state().await["snapmaker-u1"]["log"].clone();
    let opts = StartOptions::default();
    let token = gate.mint(Action::Start, "u1", &params::start("u1", &remote, &opts));
    assert!(
        session
            .start(&remote, opts, &token)
            .await
            .unwrap_err()
            .to_string()
            .contains("color changed")
    );
    assert_eq!(mocks.state().await["snapmaker-u1"]["log"], before);
    mocks
        .control(
            "/u1",
            serde_json::json!({"filamentColors":["FF0000FF","00FF00FF","","000000FF"]}),
        )
        .await;
    mocks
        .control("/u1", serde_json::json!({"ignoreToolheadUpdates":true}))
        .await;
    let opts = StartOptions::default();
    let token = gate.mint(Action::Start, "u1", &params::start("u1", &remote, &opts));
    let error = session.start(&remote, opts, &token).await.unwrap_err();
    assert!(error.to_string().contains("did not confirm"));
    assert_eq!(mocks.state().await["snapmaker-u1"]["state"], "idle");
    mocks
        .control("/u1", serde_json::json!({"ignoreToolheadUpdates":false}))
        .await;
    let opts = StartOptions::default();
    let token = gate.mint(Action::Start, "u1", &params::start("u1", &remote, &opts));
    session.start(&remote, opts, &token).await.unwrap();
    let state = mocks.state().await;
    assert_u1_mapping_precedes_start(&state);
}

fn assert_u1_mapping_precedes_start(state: &serde_json::Value) {
    assert_eq!(state["snapmaker-u1"]["state"], "printing");
    let log = state["snapmaker-u1"]["log"].as_array().unwrap();
    let mapping = log
        .iter()
        .position(|line| {
            line.as_str()
                .is_some_and(|s| s.contains("SET_PRINT_EXTRUDER_MAP"))
        })
        .unwrap();
    let start = log
        .iter()
        .position(|line| line.as_str().is_some_and(|s| s.starts_with("start ")))
        .unwrap();
    assert!(mapping < start);
}

#[tokio::test]
async fn moonraker_contract() {
    let gate = Arc::new(MemoryGate::new());
    http_case(
        &MoonrakerConnector::new(gate.clone()),
        "moonraker",
        "moonraker",
        true,
        true,
        gate,
    )
    .await;
}

#[tokio::test]
async fn creality_contract_over_moonraker() {
    let gate = Arc::new(MemoryGate::new());
    http_case(
        &CrealityConnector::new(gate.clone()),
        "moonraker",
        "creality",
        true,
        true,
        gate,
    )
    .await;
}

#[tokio::test]
async fn snapmaker_contract_over_moonraker() {
    let gate = Arc::new(MemoryGate::new());
    http_case(
        &SnapmakerConnector::new(gate.clone()),
        "moonraker",
        "snapmaker",
        true,
        true,
        gate,
    )
    .await;
}

#[tokio::test]
async fn prusalink_contract() {
    let gate = Arc::new(MemoryGate::new());
    // The MK4S fixture has no camera and PrusaLink has no G-code console.
    http_case(
        &PrusaLinkConnector::new(gate.clone()),
        "prusalink",
        "prusalink",
        false,
        false,
        gate,
    )
    .await;
}

#[tokio::test]
async fn octoprint_contract() {
    let gate = Arc::new(MemoryGate::new());
    http_case(
        &OctoPrintConnector::new(gate.clone()),
        "octoprint",
        "octoprint",
        true,
        true,
        gate,
    )
    .await;
}

#[tokio::test]
async fn duet_contract() {
    let gate = Arc::new(MemoryGate::new());
    http_case(
        &DuetConnector::new(gate.clone()),
        "duet",
        "duet",
        false,
        true,
        gate,
    )
    .await;
}

// An apostrophe in a file name is doubled in the start command, as RepRapFirmware's quoted strings want
// it; alone, it lowercases the next letter and the board looks for another file.
#[tokio::test]
async fn duet_starts_a_file_with_an_apostrophe_in_its_name() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("duet", &[]).await;
    let cfg = config("bay-x", "duet", mocks.port("duet"));
    let s = DuetConnector::new(gate.clone())
        .connect(&cfg, &secrets(&[]))
        .await
        .unwrap();
    let f = job_file("Maker's cube.gcode", JobKind::Gcode);
    let t = gate.mint(
        sx_connect::Action::Upload,
        "bay-x",
        &sx_connect::params::upload("bay-x", &f.name, &f.sha256),
    );
    let rf = s.upload(f, &t).await.unwrap();
    let opts = StartOptions::default();
    let t = gate.mint(
        sx_connect::Action::Start,
        "bay-x",
        &sx_connect::params::start("bay-x", &rf, &opts),
    );
    s.start(&rf, opts, &t).await.unwrap();
    let st = s.status().await.unwrap();
    assert_eq!(st.state, PrinterState::Printing);
    assert_eq!(st.job_name.as_deref(), Some("0:/gcodes/Maker's cube.gcode"));
}

// A board writes a large file to its storage slowly, so an upload may take longer than the 10 seconds
// every other request gets.
#[tokio::test]
async fn an_upload_may_take_longer_than_other_requests() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("duet,octoprint,prusalink,snapmaker-luban", &[]).await;
    let mut luban = config("p", "snapmaker", mocks.port("snapmaker-luban"));
    luban.credential_ref = Some("k".to_owned());
    let snapmaker = SnapmakerConnector::new(gate.clone());
    let token = snapmaker
        .authorize(&luban, Duration::from_secs(20))
        .await
        .unwrap()
        .expect("a token");
    let cases: Vec<(Box<dyn PrinterConnector>, &str, sx_connect::PrinterConfig)> = vec![
        (
            Box::new(DuetConnector::new(gate.clone())),
            "duet",
            config("p", "duet", mocks.port("duet")),
        ),
        (
            Box::new(OctoPrintConnector::new(gate.clone())),
            "octoprint",
            config("p", "octoprint", mocks.port("octoprint")),
        ),
        (
            Box::new(PrusaLinkConnector::new(gate.clone())),
            "prusalink",
            config("p", "prusalink", mocks.port("prusalink")),
        ),
        (Box::new(snapmaker), "snapmaker-luban", luban),
    ];
    let sec = secrets(&[("k", token)]);
    let sent = futures::future::join_all(cases.iter().map(|(conn, mock, cfg)| {
        let (gate, mocks, sec) = (&gate, &mocks, &sec);
        async move {
            let s = conn.connect(cfg, sec).await.unwrap();
            mocks.set_upload_delay(mock, 11_000).await;
            let f = job_file("big.gcode", JobKind::Gcode);
            let t = gate.mint(
                sx_connect::Action::Upload,
                "p",
                &sx_connect::params::upload("p", &f.name, &f.sha256),
            );
            (*mock, s.upload(f, &t).await.err().map(|e| e.to_string()))
        }
    }))
    .await;
    assert!(sent.iter().all(|(_, e)| e.is_none()), "{sent:?}");
}

#[tokio::test]
async fn elegoo_sdcp_contract() {
    let gate = Arc::new(MemoryGate::new());
    // Upload goes over the printer's HTTP port, the same port as the WebSocket.
    http_case(
        &ElegooConnector::new(gate.clone()),
        "elegoo",
        "elegoo",
        true,
        false,
        gate,
    )
    .await;
}

// Two sessions to one printer opened in the same second, the way the bridge's watcher and the app's
// first status call can race. With one MQTT client id the broker closed whichever connected first,
// both reconnected two seconds later, and the printer flashed between offline and online. The H2D
// also sends only what changed between full reports, and the camera must stay on through those.
#[tokio::test]
async fn two_bambu_sessions_stay_online_through_h2d_partial_reports() {
    let mocks = Mocks::start("bambu", &[]).await;
    mocks
        .control("/bambu", serde_json::json!({ "model": "O1D" }))
        .await;
    let mut cfg = config("bay-1", "bambu-lan", mocks.port("bambu"));
    cfg.serial = Some(mocks.str("serial"));
    cfg.credential_ref = Some("bambu-code".to_owned());
    let sec = secrets(&[("bambu-code", mocks.str("accessCode"))]);
    let c = BambuConnector::new(Arc::new(MemoryGate::new()));
    let (a, b) = tokio::join!(c.connect(&cfg, &sec), c.connect(&cfg, &sec));
    let (a, b) = (a.unwrap(), b.unwrap());
    let end = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < end {
        for s in [&a, &b] {
            let st = s.status().await.unwrap();
            assert_ne!(
                st.state,
                sx_connect::PrinterState::Offline,
                "a session went offline"
            );
            assert!(st.camera_available, "a partial report turned the camera off");
            assert_eq!(st.nozzles.len(), 2);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let state = mocks.state().await;
    let log: Vec<&str> = state["log"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    assert_eq!(log.iter().filter(|l| **l == "mqtt connect").count(), 2, "{log:?}");
    assert!(!log.iter().any(|l| l.starts_with("mqtt takeover")), "{log:?}");
}

// An Elegoo printer's own task history: finished tasks newest first, with a stopped print on top.
#[tokio::test]
async fn elegoo_history_reads_the_printers_task_list() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("elegoo", &[]).await;
    let cfg = config("bay-6", "elegoo", mocks.port("elegoo"));
    let s = ElegooConnector::new(gate.clone())
        .connect(&cfg, &secrets(&[]))
        .await
        .unwrap();
    let h = s.history().await.unwrap();
    assert_eq!(h.len(), 1, "{h:?}");
    assert_eq!(
        (h[0].name.as_str(), h[0].outcome.as_str(), h[0].duration_s),
        ("earlier.gcode", "completed", Some(5400.0))
    );
    let f = job_file("cube.gcode", JobKind::Gcode);
    let t = gate.mint(
        sx_connect::Action::Upload,
        "bay-6",
        &sx_connect::params::upload("bay-6", &f.name, &f.sha256),
    );
    let rf = s.upload(f, &t).await.unwrap();
    let opts = StartOptions::default();
    let t = gate.mint(
        sx_connect::Action::Start,
        "bay-6",
        &sx_connect::params::start("bay-6", &rf, &opts),
    );
    s.start(&rf, opts, &t).await.unwrap();
    common::wait_state(s.as_ref(), sx_connect::PrinterState::Printing).await;
    let t = gate.mint(
        sx_connect::Action::Cancel,
        "bay-6",
        &sx_connect::params::printer("bay-6"),
    );
    s.cancel(&t).await.unwrap();
    let h = s.history().await.unwrap();
    assert_eq!(
        h.iter()
            .map(|r| (r.name.as_str(), r.outcome.as_str()))
            .collect::<Vec<_>>(),
        [("cube.gcode", "canceled"), ("earlier.gcode", "completed")]
    );
}

// The printer keeps the error number of a file it turned down while it stands idle, and the next file
// starts all the same. A paused print with an error number is still a print, so nothing starts over it.
#[tokio::test]
async fn elegoo_starts_the_next_file_after_a_failed_one() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("elegoo", &[]).await;
    let cfg = config("bay-6", "elegoo", mocks.port("elegoo"));
    let s = ElegooConnector::new(gate.clone())
        .connect(&cfg, &secrets(&[]))
        .await
        .unwrap();
    let f = job_file("cube.gcode", JobKind::Gcode);
    let t = gate.mint(
        sx_connect::Action::Upload,
        "bay-6",
        &sx_connect::params::upload("bay-6", &f.name, &f.sha256),
    );
    let rf = s.upload(f, &t).await.unwrap();
    let start = || async {
        let opts = StartOptions::default();
        let t = gate.mint(
            sx_connect::Action::Start,
            "bay-6",
            &sx_connect::params::start("bay-6", &rf, &opts),
        );
        s.start(&rf, opts, &t).await
    };

    mocks.set_state("elegoo", "paused").await;
    mocks
        .control("/elegoo", serde_json::json!({ "errorNumber": 1 }))
        .await;
    wait_state(s.as_ref(), PrinterState::Error).await;
    expect_code(start().await, ErrorCode::BadState);

    mocks.set_state("elegoo", "idle").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.status().await.unwrap().state, PrinterState::Error);
    start().await.unwrap();
    wait_state(s.as_ref(), PrinterState::Printing).await;
}

// A caller that gives up while the session is opening (the bridge's watcher times out after 10
// seconds) leaves no connection behind to sign in and reconnect on its own.
#[tokio::test]
async fn a_canceled_bambu_connect_leaves_no_connection() {
    let mocks = Mocks::start("bambu", &[]).await;
    let mut cfg = config("bay-1", "bambu-lan", mocks.port("bambu"));
    cfg.serial = Some(mocks.str("serial"));
    cfg.credential_ref = Some("bambu-code".to_owned());
    let sec = secrets(&[("bambu-code", mocks.str("accessCode"))]);
    let c = BambuConnector::new(Arc::new(MemoryGate::new()));
    let gave_up = tokio::time::timeout(Duration::ZERO, c.connect(&cfg, &sec)).await;
    assert!(gave_up.is_err());
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let state = mocks.state().await;
    assert!(
        !state["log"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l == "mqtt connect"),
        "{state}"
    );
}

#[tokio::test]
async fn bambu_contract() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("bambu", &[]).await;
    // The first AMS slot reports exact grams, as newer firmware does.
    mocks
        .control("/bambu", serde_json::json!({ "grams": { "0": 312 } }))
        .await;
    let mut cfg = config("bay-1", "bambu-lan", mocks.port("bambu"));
    cfg.serial = Some(mocks.str("serial"));
    cfg.credential_ref = Some("bambu-code".to_owned());
    cfg.ftp_port = Some(mocks.port("bambu-ftp"));
    cfg.camera_port = Some(mocks.port("bambu-camera"));
    let sec = secrets(&[("bambu-code", mocks.str("accessCode"))]);
    let session = BambuConnector::new(gate.clone())
        .connect(&cfg, &sec)
        .await
        .unwrap();

    let start = StartOptions {
        slot_map: Some([(0, "A1".to_owned()), (2, "A3".to_owned())].into_iter().collect()),
        flow_calibration: Some(true),
        vibration_compensation: Some(true),
        timelapse: Some(true),
        first_layer_inspection: Some(false),
        ..StartOptions::default()
    };
    let case = Case {
        mocks: &mocks,
        mock: "bambu",
        id: "bay-1",
        file: job_file("cube.gcode.3mf", JobKind::Gcode3mf),
        start,
        gate,
        camera: true,
        gcode: true,
    };
    run_contract(session.as_ref(), &case).await;

    // AMS slot map reached the printer as global tray ids.
    let state = mocks.state().await;
    let log = state["bambu"]["log"].as_array().unwrap();
    assert!(
        log.iter()
            .any(|l| l.as_str().is_some_and(|l| l.starts_with("start")))
    );
    let all = state["log"].as_array().unwrap();
    assert!(
        all.iter().any(|l| l
            .as_str()
            .is_some_and(|l| l.contains("\"ams_mapping\":[0,-1,2]")
                && l.contains("\"ams_mapping2\":[{\"ams_id\":0,\"slot_id\":0},{\"ams_id\":255,\"slot_id\":255},{\"ams_id\":0,\"slot_id\":2}]")
                && l.contains("\"use_ams\":true"))),
        "{all:?}"
    );

    // The print options reached the printer as the protocol's own keys.
    assert!(
        all.iter().any(
            |l| l.as_str().is_some_and(|l| l.contains("\"bed_levelling\":true")
                && l.contains("\"flow_cali\":true")
                && l.contains("\"vibration_cali\":true")
                && l.contains("\"layer_inspect\":false")
                && l.contains("\"timelapse\":true"))
        ),
        "{all:?}"
    );

    // AMS state comes through normalized.
    let st = session.status().await.unwrap();
    assert_eq!(st.slots.len(), 4);
    assert_eq!(st.slots[0].id, "A1");
    assert_eq!(st.slots[0].material.as_deref(), Some("PLA"));
    assert_eq!(st.slots[3].material.as_deref(), Some("TPU"));
    assert_eq!(st.slots[3].color.as_deref(), Some("#f97316"));
    assert_eq!(st.slots[0].remaining_g, Some(312.0));
    assert_eq!(st.slots[1].remaining_g, None);
}

// `gcode_file` carries no mapping, so the printer would feed each filament from the slot its
// G-code names. A plain G-code start with a slot map is refused before anything is sent and
// without spending the token; the same start without a map goes through.
#[tokio::test]
async fn bambu_refuses_a_slot_map_on_plain_gcode() {
    use sx_connect::{Action, params};
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("bambu", &[]).await;
    let mut cfg = config("bay-1", "bambu-lan", mocks.port("bambu"));
    cfg.serial = Some(mocks.str("serial"));
    cfg.credential_ref = Some("bambu-code".to_owned());
    cfg.ftp_port = Some(mocks.port("bambu-ftp"));
    let sec = secrets(&[("bambu-code", mocks.str("accessCode"))]);
    let session = BambuConnector::new(gate.clone())
        .connect(&cfg, &sec)
        .await
        .unwrap();
    let file = job_file("cube.gcode", JobKind::Gcode);
    let t = gate.mint(
        Action::Upload,
        "bay-1",
        &params::upload("bay-1", &file.name, &file.sha256),
    );
    let rf = session.upload(file, &t).await.unwrap();

    let mapped = StartOptions {
        slot_map: Some([(0, "A3".to_owned())].into_iter().collect()),
        ..StartOptions::default()
    };
    let t = gate.mint(Action::Start, "bay-1", &params::start("bay-1", &rf, &mapped));
    let before = mocks.state().await;
    match session.start(&rf, mapped, &t).await {
        Err(e) => {
            assert_eq!(e.code(), ErrorCode::NotSupported);
            assert!(e.to_string().contains(".gcode.3mf"), "{e}");
        }
        Ok(()) => panic!("a slot map on plain G-code must be refused"),
    }
    assert_eq!(mocks.state().await["bambu"], before["bambu"]);

    let plain = StartOptions::default();
    let t = gate.mint(Action::Start, "bay-1", &params::start("bay-1", &rf, &plain));
    session.start(&rf, plain, &t).await.unwrap();
    for _ in 0..100 {
        let state = mocks.state().await;
        if state["bambu"]["log"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l.as_str().is_some_and(|l| l.starts_with("start")))
        {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the plain G-code start never reached the printer");
}

// A printer that refuses a project start answers `result: fail` with its reason. The start
// fails with `refused` and the reason, the printer does not start, and nothing else is sent.
#[tokio::test]
async fn bambu_refused_project_start_says_why() {
    use serde_json::json;
    use sx_connect::{Action, params};
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("bambu", &[]).await;
    let mut cfg = config("bay-1", "bambu-lan", mocks.port("bambu"));
    cfg.serial = Some(mocks.str("serial"));
    cfg.credential_ref = Some("bambu-code".to_owned());
    cfg.ftp_port = Some(mocks.port("bambu-ftp"));
    let sec = secrets(&[("bambu-code", mocks.str("accessCode"))]);
    mocks.set_state("bambu", "idle").await;
    let session = BambuConnector::new(gate.clone())
        .connect(&cfg, &sec)
        .await
        .unwrap();
    let file = job_file("cube.gcode.3mf", JobKind::Gcode3mf);
    let t = gate.mint(
        Action::Upload,
        "bay-1",
        &params::upload("bay-1", &file.name, &file.sha256),
    );
    let rf = session.upload(file, &t).await.unwrap();
    mocks
        .control("/bambu", json!({ "refuse": "MD5 verify failed" }))
        .await;
    let opts = StartOptions::default();
    let t = gate.mint(Action::Start, "bay-1", &params::start("bay-1", &rf, &opts));
    match session.start(&rf, opts.clone(), &t).await {
        Err(e) => {
            assert_eq!(e.code(), ErrorCode::Refused);
            assert!(e.to_string().contains("MD5 verify failed"), "{e}");
        }
        Ok(()) => panic!("a refused project start must fail"),
    }
    assert_eq!(mocks.state().await["bambu"]["state"], "idle");

    // Accepted again: the same kind of start goes through once the printer answers success.
    mocks.control("/bambu", json!({ "refuse": null })).await;
    let t = gate.mint(Action::Start, "bay-1", &params::start("bay-1", &rf, &opts));
    session.start(&rf, opts, &t).await.unwrap();
}

// Every client of a printer reads every command answer on its one report topic. A second session
// on the same printer (another hub, or the printer added twice) starts a project and the printer
// answers success; then the printer turns this session's start away as unsigned. The start fails
// with needs_developer_mode: the other session's answer is never read as this one's, whatever
// sequence ids the two sessions use.
#[tokio::test]
async fn bambu_start_never_takes_another_sessions_answer() {
    use serde_json::json;
    use sx_connect::{Action, params};
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("bambu", &[]).await;
    let mut cfg = config("bay-1", "bambu-lan", mocks.port("bambu"));
    cfg.serial = Some(mocks.str("serial"));
    cfg.credential_ref = Some("bambu-code".to_owned());
    cfg.ftp_port = Some(mocks.port("bambu-ftp"));
    let sec = secrets(&[("bambu-code", mocks.str("accessCode"))]);
    mocks.set_state("bambu", "idle").await;
    let c = BambuConnector::new(gate.clone());
    let mine = c.connect(&cfg, &sec).await.unwrap();
    let other = c.connect(&cfg, &sec).await.unwrap();
    let file = job_file("cube.gcode.3mf", JobKind::Gcode3mf);
    let up = || {
        gate.mint(
            Action::Upload,
            "bay-1",
            &params::upload("bay-1", &file.name, &file.sha256),
        )
    };
    let opts = StartOptions::default();

    let rf = other.upload(file.clone(), &up()).await.unwrap();
    let t = gate.mint(Action::Start, "bay-1", &params::start("bay-1", &rf, &opts));
    other.start(&rf, opts.clone(), &t).await.unwrap();
    mocks.set_state("bambu", "idle").await;
    wait_state(mine.as_ref(), PrinterState::Idle).await;

    mocks
        .control("/bambu", json!({ "authorizationControl": "verify" }))
        .await;
    let rf = mine.upload(file.clone(), &up()).await.unwrap();
    let t = gate.mint(Action::Start, "bay-1", &params::start("bay-1", &rf, &opts));
    match mine.start(&rf, opts, &t).await {
        Err(e) => assert_eq!(e.code(), ErrorCode::NeedsDeveloperMode, "{e}"),
        Ok(()) => panic!("a start the printer turned away read as started"),
    }
    assert_eq!(mocks.state().await["bambu"]["state"], "idle");
}

// A printer that refuses pause, resume or stop answers `result: fail` with its reason, as it does
// a project start. The command fails with `refused` and the reason instead of reading as done, and
// the printer keeps printing; once it accepts again, the pause goes through.
#[tokio::test]
async fn bambu_refused_pause_says_why() {
    use serde_json::json;
    use sx_connect::{Action, params};
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("bambu", &[]).await;
    let mut cfg = config("bay-1", "bambu-lan", mocks.port("bambu"));
    cfg.serial = Some(mocks.str("serial"));
    cfg.credential_ref = Some("bambu-code".to_owned());
    let sec = secrets(&[("bambu-code", mocks.str("accessCode"))]);
    mocks.set_state("bambu", "printing").await;
    let session = BambuConnector::new(gate.clone())
        .connect(&cfg, &sec)
        .await
        .unwrap();
    mocks
        .control("/bambu", json!({ "refuseControl": "the printer is busy" }))
        .await;
    let t = gate.mint(Action::Pause, "bay-1", &params::printer("bay-1"));
    match session.pause(&t).await {
        Err(e) => {
            assert_eq!(e.code(), ErrorCode::Refused);
            assert!(e.to_string().contains("the printer is busy"), "{e}");
        }
        Ok(()) => panic!("a refused pause must fail"),
    }
    assert_eq!(mocks.state().await["bambu"]["state"], "printing");

    mocks.control("/bambu", json!({ "refuseControl": null })).await;
    let t = gate.mint(Action::Pause, "bay-1", &params::printer("bay-1"));
    session.pause(&t).await.unwrap();
    assert_eq!(mocks.state().await["bambu"]["state"], "paused");
}

// Speed, light and a G-code line read the printer's answer too: refused, each fails with `refused` and the printer's
// reason and changes nothing; accepted, it goes through.
#[tokio::test]
async fn bambu_refused_speed_light_and_gcode_say_why() {
    use serde_json::json;
    use sx_connect::{Action, Adjustment, params};
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("bambu", &[]).await;
    let mut cfg = config("bay-1", "bambu-lan", mocks.port("bambu"));
    cfg.serial = Some(mocks.str("serial"));
    cfg.credential_ref = Some("bambu-code".to_owned());
    let sec = secrets(&[("bambu-code", mocks.str("accessCode"))]);
    mocks.set_state("bambu", "printing").await;
    let session = BambuConnector::new(gate.clone())
        .connect(&cfg, &sec)
        .await
        .unwrap();
    let fast = Adjustment::Speed { percent: 124 };
    let refused = |r: Result<(), sx_connect::Error>, what: &str| match r {
        Err(e) => {
            assert_eq!(e.code(), ErrorCode::Refused, "{what}: {e}");
            assert!(e.to_string().contains("the printer is busy"), "{what}: {e}");
        }
        Ok(()) => panic!("a refused {what} must fail"),
    };
    mocks
        .control("/bambu", json!({ "refuseControl": "the printer is busy" }))
        .await;
    let t = gate.mint(Action::Adjust, "bay-1", &params::adjust("bay-1", &fast));
    refused(session.adjust(&fast, &t).await, "speed");
    let t = gate.mint(Action::Adjust, "bay-1", &params::light("bay-1", false));
    refused(session.set_light(false, &t).await, "light");
    let t = gate.mint(Action::Gcode, "bay-1", &params::gcode("bay-1", "M105"));
    refused(session.send_gcode("M105", &t).await, "G-code line");
    let log = mocks.state().await["log"].to_string();
    assert!(!log.contains("print_speed 3"), "{log}");
    assert!(!log.contains("ledctrl chamber_light off"), "{log}");

    mocks.control("/bambu", json!({ "refuseControl": null })).await;
    let t = gate.mint(Action::Adjust, "bay-1", &params::adjust("bay-1", &fast));
    session.adjust(&fast, &t).await.unwrap();
    let t = gate.mint(Action::Adjust, "bay-1", &params::light("bay-1", false));
    session.set_light(false, &t).await.unwrap();
    let log = mocks.state().await["log"].to_string();
    assert!(log.contains("print_speed 3"), "{log}");
    assert!(log.contains("ledctrl chamber_light off"), "{log}");
}

// A link that drops right after connecting reconnects without asking for a full report (`pushall`) again before the
// session's limit is up, keeps the state it has, and asks once the limit has passed.
#[tokio::test]
async fn bambu_reconnects_ask_for_a_full_report_at_most_once_per_limit() {
    use serde_json::{Value, json};
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("bambu", &[]).await;
    let mut cfg = config("bay-1", "bambu-lan", mocks.port("bambu"));
    cfg.serial = Some(mocks.str("serial"));
    cfg.credential_ref = Some("bambu-code".to_owned());
    let sec = secrets(&[("bambu-code", mocks.str("accessCode"))]);
    mocks.set_state("bambu", "printing").await;
    let limit = Duration::from_secs(8);
    let session = BambuConnector::new(gate)
        .with_pushall_every(limit)
        .connect(&cfg, &sec)
        .await
        .unwrap();
    let started = std::time::Instant::now();
    let count = |log: &Value, what: &str| {
        log.as_array()
            .map_or(0, |l| l.iter().filter(|x| x.as_str() == Some(what)).count())
    };
    // The fake's shared log (`mqtt connect`, `pushall`, `mqtt dropped`).
    let log = || async { mocks.state().await["log"].clone() };
    assert_eq!(count(&log().await, "pushall"), 1);
    // Two drops in a row, each followed by a reconnect.
    for n in 2..=3 {
        mocks.control("/bambu", json!({ "dropMqtt": true })).await;
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while count(&log().await, "mqtt connect") < n {
            assert!(std::time::Instant::now() < until, "no reconnect: {}", log().await);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    if started.elapsed() < limit {
        assert_eq!(count(&log().await, "pushall"), 1, "{}", log().await);
    }
    assert_eq!(
        session.status().await.unwrap().state,
        sx_connect::PrinterState::Printing
    );
    // Once the limit is up, the reconnect's full report is asked for.
    let until = started + limit + Duration::from_secs(10);
    while count(&log().await, "pushall") < 2 {
        assert!(
            std::time::Instant::now() < until,
            "no owed pushall: {}",
            log().await
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

// A plain G-code start (`gcode_file`) reads the printer's answer as a project start does: a
// refusal fails with `refused` and the reason and the printer stays idle; accepted, it prints.
#[tokio::test]
async fn bambu_refused_gcode_start_says_why() {
    use serde_json::json;
    use sx_connect::{Action, params};
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("bambu", &[]).await;
    let mut cfg = config("bay-1", "bambu-lan", mocks.port("bambu"));
    cfg.serial = Some(mocks.str("serial"));
    cfg.credential_ref = Some("bambu-code".to_owned());
    cfg.ftp_port = Some(mocks.port("bambu-ftp"));
    let sec = secrets(&[("bambu-code", mocks.str("accessCode"))]);
    mocks.set_state("bambu", "idle").await;
    let session = BambuConnector::new(gate.clone())
        .connect(&cfg, &sec)
        .await
        .unwrap();
    let file = job_file("cube.gcode", JobKind::Gcode);
    let t = gate.mint(
        Action::Upload,
        "bay-1",
        &params::upload("bay-1", &file.name, &file.sha256),
    );
    let rf = session.upload(file, &t).await.unwrap();
    mocks
        .control("/bambu", json!({ "refuse": "file not found" }))
        .await;
    let opts = StartOptions::default();
    let t = gate.mint(Action::Start, "bay-1", &params::start("bay-1", &rf, &opts));
    match session.start(&rf, opts.clone(), &t).await {
        Err(e) => {
            assert_eq!(e.code(), ErrorCode::Refused);
            assert!(e.to_string().contains("file not found"), "{e}");
        }
        Ok(()) => panic!("a refused G-code start must fail"),
    }
    assert_eq!(mocks.state().await["bambu"]["state"], "idle");

    mocks.control("/bambu", json!({ "refuse": null })).await;
    let t = gate.mint(Action::Start, "bay-1", &params::start("bay-1", &rf, &opts));
    session.start(&rf, opts, &t).await.unwrap();
    assert_ne!(mocks.state().await["bambu"]["state"], "idle");
}

/// Connects to the Bambu fake after making it another printer through `/bambu`, uploads a
/// .gcode.3mf and starts it with `slot_map`, and returns the session and the project start line.
async fn bambu_as(
    printer: serde_json::Value,
    slot_map: &[(u32, &str)],
) -> (Mocks, Box<dyn sx_connect::PrinterSession>, String) {
    use sx_connect::{Action, params};
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("bambu", &[]).await;
    mocks.control("/bambu", printer).await;
    mocks.set_state("bambu", "idle").await;
    let mut cfg = config("a1", "bambu-lan", mocks.port("bambu"));
    cfg.serial = Some(mocks.str("serial"));
    cfg.credential_ref = Some("bambu-code".to_owned());
    cfg.ftp_port = Some(mocks.port("bambu-ftp"));
    cfg.camera_port = Some(mocks.port("bambu-camera"));
    let sec = secrets(&[("bambu-code", mocks.str("accessCode"))]);
    let session = BambuConnector::new(gate.clone())
        .connect(&cfg, &sec)
        .await
        .unwrap();
    let file = job_file("cube.gcode.3mf", JobKind::Gcode3mf);
    let t = gate.mint(
        Action::Upload,
        "a1",
        &params::upload("a1", &file.name, &file.sha256),
    );
    let rf = session.upload(file, &t).await.unwrap();
    let opts = StartOptions {
        slot_map: Some(slot_map.iter().map(|(k, v)| (*k, (*v).to_owned())).collect()),
        ..StartOptions::default()
    };
    let t = gate.mint(Action::Start, "a1", &params::start("a1", &rf, &opts));
    session.start(&rf, opts, &t).await.unwrap();
    let line = mocks
        .wait_log("project_file {")
        .await
        .into_iter()
        .find(|l| l.starts_with("project_file {"))
        .unwrap();
    (mocks, session, line)
}

// An A1 with its AMS lite: the model comes from the printer's own `get_version` answer (N2S), the
// four AMS lite trays and the external spool beside them are all slots, and a filament on the
// external spool goes out as -1 and 254 the way Bambu Studio sends it. The camera is the port 6000
// JPEG stream.
#[tokio::test]
async fn bambu_a1_with_ams_lite_and_external_spool() {
    let spec = serde_json::json!({ "model": "N2S", "ams": "lite", "external": { "type": "PETG", "color": "#202020" } });
    let (_mocks, s, line) = bambu_as(spec, &[(0, "A2"), (1, "1")]).await;
    assert_eq!(s.reported_model().as_deref(), Some("A1"));
    let st = s.status().await.unwrap();
    let ids: Vec<&str> = st.slots.iter().map(|x| x.id.as_str()).collect();
    assert_eq!(ids, ["A1", "A2", "A3", "A4", "1"]);
    assert_eq!(st.slots[4].material.as_deref(), Some("PETG"));
    // The fake reports a `chamber_temper`, but an A1 has no chamber sensor.
    assert_eq!(st.chamber, None);
    assert!(line.contains("\"ams_mapping\":[1,-1]"), "{line}");
    assert!(
        line.contains("\"ams_mapping2\":[{\"ams_id\":0,\"slot_id\":1},{\"ams_id\":254,\"slot_id\":0}]"),
        "{line}"
    );
    assert!(line.contains("\"use_ams\":true"), "{line}");
    let shot = s.snapshot().await.unwrap().expect("a still from port 6000");
    assert_eq!(shot.content_type, "image/jpeg");
    assert!(shot.data.starts_with(&[0xff, 0xd8]));
}

// An A1 mini with no AMS lite attached: only the external spool is a slot, and a print from it
// goes out with `ams_mapping` -1 and `use_ams` false, so the printer does not look for an AMS.
#[tokio::test]
async fn bambu_a1_mini_without_ams_prints_from_the_external_spool() {
    let spec = serde_json::json!({ "model": "N1", "ams": "none", "external": { "type": "PLA", "color": "#ffffff" } });
    let (_mocks, s, line) = bambu_as(spec, &[(0, "1")]).await;
    assert_eq!(s.reported_model().as_deref(), Some("A1 mini"));
    let ids: Vec<String> = s
        .status()
        .await
        .unwrap()
        .slots
        .into_iter()
        .map(|x| x.id)
        .collect();
    assert_eq!(ids, ["1"]);
    assert!(line.contains("\"ams_mapping\":[-1]"), "{line}");
    assert!(
        line.contains("\"ams_mapping2\":[{\"ams_id\":254,\"slot_id\":0}]"),
        "{line}"
    );
    assert!(line.contains("\"use_ams\":false"), "{line}");
}

// The report has a job's start time and no end time. A session that saw the job end knows how long it
// took; one opened later lists the job without a duration, which would otherwise grow with the clock.
#[tokio::test]
async fn bambu_history_gives_no_duration_for_a_job_that_ended_before_the_session() {
    let (mocks, saw_it, _) = bambu_as(serde_json::json!({}), &[(0, "A1")]).await;
    wait_state(saw_it.as_ref(), PrinterState::Printing).await;
    mocks
        .control(
            "/set",
            serde_json::json!({ "mock": "bambu", "state": "finished", "startedAgoS": 36_000 }),
        )
        .await;
    wait_state(saw_it.as_ref(), PrinterState::Finished).await;
    let h = saw_it.history().await.unwrap();
    assert!(h[0].duration_s.is_some_and(|d| d >= 36_000.0), "{h:?}");

    let mut cfg = config("a1", "bambu-lan", mocks.port("bambu"));
    cfg.serial = Some(mocks.str("serial"));
    cfg.credential_ref = Some("bambu-code".to_owned());
    let later = BambuConnector::new(Arc::new(MemoryGate::new()))
        .connect(&cfg, &secrets(&[("bambu-code", mocks.str("accessCode"))]))
        .await
        .unwrap();
    let h = later.history().await.unwrap();
    assert_eq!(h.len(), 1, "{h:?}");
    assert_eq!(h[0].outcome, "completed");
    assert!(h[0].started_at.is_some(), "{h:?}");
    assert_eq!(h[0].duration_s, None, "{h:?}");
}

// An H2D with both external spools loaded: the left (254) is slot 1 and the right (255) slot 2,
// after the AMS and AMS HT slots, and a plate mapped to them goes out with each spool's own id in
// `ams_mapping2` and -1 in `ams_mapping`.
#[tokio::test]
async fn bambu_h2d_prints_from_both_external_spools() {
    let spec = serde_json::json!({ "model": "O1D", "external": { "type": "PETG", "color": "#202020" } });
    let (_mocks, s, line) = bambu_as(spec, &[(0, "2"), (1, "1")]).await;
    let st = s.status().await.unwrap();
    let ids: Vec<(&str, Option<&str>)> = st
        .slots
        .iter()
        .map(|x| (x.id.as_str(), x.material.as_deref()))
        .collect();
    assert_eq!(
        &ids[ids.len() - 2..],
        [("1", Some("TPU for AMS")), ("2", Some("PETG"))]
    );
    assert!(line.contains("\"ams_mapping\":[-1,-1]"), "{line}");
    assert!(
        line.contains("\"ams_mapping2\":[{\"ams_id\":255,\"slot_id\":0},{\"ams_id\":254,\"slot_id\":0}]"),
        "{line}"
    );
    assert!(line.contains("\"use_ams\":false"), "{line}");
}

// An H2D's AMS HT (unit 128) is slot E1: a plate mapped to it and to an AMS tray goes out with the
// AMS HT as 128 in `ams_mapping` and as unit 128, slot 0 in `ams_mapping2`.
#[tokio::test]
async fn bambu_h2d_prints_from_its_ams_ht() {
    let spec = serde_json::json!({ "model": "O1D" });
    let (_mocks, s, line) = bambu_as(spec, &[(0, "A1"), (1, "E1")]).await;
    let st = s.status().await.unwrap();
    let e1 = st.slots.iter().find(|x| x.id == "E1").expect("the AMS HT slot");
    assert_eq!(e1.material.as_deref(), Some("PAHT-CF"));
    assert!(line.contains("\"ams_mapping\":[0,128]"), "{line}");
    assert!(
        line.contains("\"ams_mapping2\":[{\"ams_id\":0,\"slot_id\":0},{\"ams_id\":128,\"slot_id\":0}]"),
        "{line}"
    );
    assert!(line.contains("\"use_ams\":true"), "{line}");
}

// A printer job's step (as the job's stage, not the message) and the chamber target reach the
// status: the X1 Carbon fake while preparing on step 2 (bed heating) with a chamber target in
// `ctt`, then an H2D with its chamber packed in `device.ctc`.
#[tokio::test]
async fn bambu_status_names_the_step_and_the_chamber_target() {
    for (spec, target) in [
        (serde_json::json!({ "stage": 2, "chamberTarget": 45 }), 45.0),
        (
            serde_json::json!({ "model": "O1D", "stage": 2, "chamberTarget": 55 }),
            55.0,
        ),
    ] {
        let gate = Arc::new(MemoryGate::new());
        let mocks = Mocks::start("bambu", &[]).await;
        mocks.control("/bambu", spec).await;
        mocks.set_state("bambu", "preparing").await;
        let mut cfg = config("x1", "bambu-lan", mocks.port("bambu"));
        cfg.serial = Some(mocks.str("serial"));
        cfg.credential_ref = Some("bambu-code".to_owned());
        let sec = secrets(&[("bambu-code", mocks.str("accessCode"))]);
        let session = BambuConnector::new(gate).connect(&cfg, &sec).await.unwrap();
        wait_state(session.as_ref(), PrinterState::Preparing).await;
        let st = session.status().await.unwrap();
        assert_eq!(
            st.live.as_ref().and_then(|l| l.stage.as_deref()),
            Some("Heating the bed")
        );
        assert_eq!(st.message, None, "a routine step is not a problem");
        assert_eq!(st.chamber.map(|c| c.target), Some(target));
    }
}

// A printer with no AMS HT has no slot E1: a plate mapped to it is refused before anything is
// sent, the way slot 2 is on a printer with one external spool.
#[tokio::test]
async fn bambu_refuses_an_ams_ht_slot_the_printer_does_not_report() {
    use sx_connect::{Action, params};
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("bambu", &[]).await;
    mocks
        .control("/bambu", serde_json::json!({ "model": "N2S", "ams": "lite" }))
        .await;
    mocks.set_state("bambu", "idle").await;
    let mut cfg = config("a1", "bambu-lan", mocks.port("bambu"));
    cfg.serial = Some(mocks.str("serial"));
    cfg.credential_ref = Some("bambu-code".to_owned());
    cfg.ftp_port = Some(mocks.port("bambu-ftp"));
    let sec = secrets(&[("bambu-code", mocks.str("accessCode"))]);
    let session = BambuConnector::new(gate.clone())
        .connect(&cfg, &sec)
        .await
        .unwrap();
    let file = job_file("cube.gcode.3mf", JobKind::Gcode3mf);
    let t = gate.mint(
        Action::Upload,
        "a1",
        &params::upload("a1", &file.name, &file.sha256),
    );
    let rf = session.upload(file, &t).await.unwrap();
    let opts = StartOptions {
        slot_map: Some([(0, "A1".to_owned()), (1, "E1".to_owned())].into_iter().collect()),
        ..StartOptions::default()
    };
    let t = gate.mint(Action::Start, "a1", &params::start("a1", &rf, &opts));
    let e = session.start(&rf, opts, &t).await.unwrap_err();
    assert_eq!(e.code(), ErrorCode::NotSupported);
    assert!(
        e.to_string().contains("\"E1\"") && e.to_string().contains("AMS HT"),
        "{e}"
    );
    let log = mocks.state().await["bambu"]["log"].clone();
    assert!(!log.to_string().contains("project_file"), "{log}");
}

// A printer with one external spool has no slot 2: a plate mapped to it is refused before
// anything is sent, never passed on as the right nozzle's spool of an H2.
#[tokio::test]
async fn bambu_refuses_slot_2_on_a_printer_with_one_external_spool() {
    use sx_connect::{Action, params};
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("bambu", &[]).await;
    mocks
        .control("/bambu", serde_json::json!({ "model": "N1", "ams": "none", "external": { "type": "PLA", "color": "#ffffff" } }))
        .await;
    mocks.set_state("bambu", "idle").await;
    let mut cfg = config("a1", "bambu-lan", mocks.port("bambu"));
    cfg.serial = Some(mocks.str("serial"));
    cfg.credential_ref = Some("bambu-code".to_owned());
    cfg.ftp_port = Some(mocks.port("bambu-ftp"));
    let sec = secrets(&[("bambu-code", mocks.str("accessCode"))]);
    let session = BambuConnector::new(gate.clone())
        .connect(&cfg, &sec)
        .await
        .unwrap();
    let file = job_file("cube.gcode.3mf", JobKind::Gcode3mf);
    let t = gate.mint(
        Action::Upload,
        "a1",
        &params::upload("a1", &file.name, &file.sha256),
    );
    let rf = session.upload(file, &t).await.unwrap();
    let opts = StartOptions {
        slot_map: Some([(0, "2".to_owned())].into_iter().collect()),
        ..StartOptions::default()
    };
    let t = gate.mint(Action::Start, "a1", &params::start("a1", &rf, &opts));
    let e = session.start(&rf, opts, &t).await.unwrap_err();
    assert_eq!(e.code(), ErrorCode::NotSupported);
    assert!(e.to_string().contains("second external spool"), "{e}");
    let log = mocks.state().await["bambu"]["log"].clone();
    assert!(!log.to_string().contains("project_file"), "{log}");
}

// An H2D, found by an SSDP search sent to the fake, then connected: its report fills the model,
// firmware, both nozzles (left first) and the AMS units with what they hold, so setup asks for none
// of it. The report is `fixtures/bambu-h2d-pushall.json`.
#[tokio::test]
async fn bambu_h2d_is_found_and_reports_its_hardware() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("bambu", &[]).await;
    mocks
        .control("/bambu", serde_json::json!({ "model": "O1D" }))
        .await;
    let ssdp = std::net::SocketAddr::from(([127, 0, 0, 1], mocks.port("bambu-ssdp")));
    let connector = BambuConnector::new(gate.clone())
        .with_discovery_bind(std::net::Ipv4Addr::LOCALHOST.into())
        .with_ssdp(Vec::new(), vec![ssdp]);
    let found = connector.discover(Duration::from_millis(500)).await;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].model.as_deref(), Some("H2D"));
    assert_eq!(found[0].serial.as_deref(), Some(mocks.str("serial").as_str()));
    assert_eq!(found[0].lan_only, Some(true));
    let probed = connector
        .probe("127.0.0.1", Duration::from_millis(500))
        .await
        .unwrap();
    assert_eq!(probed.serial, found[0].serial);
    // With SSDP silent, a probe reads the serial number from the MQTT port's certificate.
    let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let quiet = BambuConnector::new(gate.clone())
        .with_ssdp(Vec::new(), vec![silent.local_addr().unwrap()])
        .with_mqtt_port(mocks.port("bambu"));
    let by_cert = quiet
        .probe("127.0.0.1", Duration::from_millis(1500))
        .await
        .unwrap();
    assert_eq!(by_cert.serial.as_deref(), Some(mocks.str("serial").as_str()));
    assert_eq!(by_cert.model, None);

    let mut cfg = config("h2d", "bambu-lan", mocks.port("bambu"));
    cfg.serial = found[0].serial.clone();
    cfg.credential_ref = Some("bambu-code".to_owned());
    let sec = secrets(&[("bambu-code", mocks.str("accessCode"))]);
    let session = connector.connect(&cfg, &sec).await.unwrap();
    let hw = session.hardware().await.unwrap().unwrap();
    assert_eq!(hw.model.as_deref(), Some("H2D"));
    assert_eq!(hw.firmware.as_deref(), Some("01.04.00.00"));
    let nozzles: Vec<(Option<&str>, Option<f64>, Option<&str>)> = hw
        .extruders
        .iter()
        .map(|e| {
            (
                e.position.as_deref(),
                e.nozzle_diameter_mm,
                e.nozzle_type.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        nozzles,
        [
            (Some("left"), Some(0.6), Some("hardened-steel")),
            (Some("right"), Some(0.4), Some("hardened-steel")),
        ]
    );
    let kinds: Vec<&str> = hw.filament_units.iter().map(|u| u.kind.as_str()).collect();
    assert_eq!(kinds, ["ams-2-pro", "ams-ht", "external", "external"]);
    assert_eq!(
        hw.filament_units[0].slots[0].material.as_deref(),
        Some("PLA Basic")
    );
    // The status still reads both nozzles' temperatures.
    assert_eq!(session.status().await.unwrap().nozzles.len(), 2);
}

#[tokio::test]
async fn bambu_rejects_wrong_access_code() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("bambu", &[]).await;
    let mut cfg = config("bay-1", "bambu-lan", mocks.port("bambu"));
    cfg.serial = Some(mocks.str("serial"));
    cfg.credential_ref = Some("bambu-code".to_owned());
    let sec = secrets(&[("bambu-code", "00000000".to_owned())]);
    let r = BambuConnector::new(gate).connect(&cfg, &sec).await;
    expect_code(r, ErrorCode::Auth);
}

#[tokio::test]
async fn bambu_wrong_serial_is_a_protocol_error() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("bambu", &[]).await;
    let mut cfg = config("bay-1", "bambu-lan", mocks.port("bambu"));
    cfg.serial = Some("WRONGSERIAL".to_owned());
    cfg.credential_ref = Some("bambu-code".to_owned());
    let sec = secrets(&[("bambu-code", mocks.str("accessCode"))]);
    let r = BambuConnector::new(gate).connect(&cfg, &sec).await;
    expect_code(r, ErrorCode::Protocol);
}

#[tokio::test]
async fn http_drivers_reject_bad_credentials() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("moonraker,prusalink,octoprint,duet", &["--auth"]).await;
    let bad = secrets(&[("k", "wrong".to_owned())]);
    let good_key = secrets(&[("k", mocks.str("apiKey"))]);
    let good_pw = secrets(&[("k", mocks.str("duetPassword"))]);

    let cases: Vec<(Box<dyn PrinterConnector>, &str, &str)> = vec![
        (
            Box::new(MoonrakerConnector::new(gate.clone())),
            "moonraker",
            "moonraker",
        ),
        (
            Box::new(PrusaLinkConnector::new(gate.clone())),
            "prusalink",
            "prusalink",
        ),
        (
            Box::new(OctoPrintConnector::new(gate.clone())),
            "octoprint",
            "octoprint",
        ),
        (Box::new(DuetConnector::new(gate.clone())), "duet", "duet"),
    ];
    for (conn, mock, plugin) in cases {
        let mut cfg = config("bay-x", plugin, mocks.port(mock));
        cfg.credential_ref = Some("k".to_owned());
        expect_code(conn.connect(&cfg, &bad).await, ErrorCode::Auth);
        let good = if mock == "duet" { &good_pw } else { &good_key };
        let s = conn.connect(&cfg, good).await.unwrap();
        assert_eq!(s.status().await.unwrap().state, sx_connect::PrinterState::Idle);
    }
}

// A Duet board with a password forgets a client after a reset or a few quiet seconds and answers 401
// from then on. The session signs in again, for a status, an upload and a command alike.
#[tokio::test]
async fn duet_signs_in_again_when_the_board_forgot_the_session() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("duet", &["--auth"]).await;
    let mut cfg = config("bay-x", "duet", mocks.port("duet"));
    cfg.credential_ref = Some("k".to_owned());
    let s = DuetConnector::new(gate.clone())
        .connect(&cfg, &secrets(&[("k", mocks.str("duetPassword"))]))
        .await
        .unwrap();
    let forget = || mocks.control("/duet", serde_json::json!({ "signedIn": false }));
    forget().await;
    assert_eq!(s.status().await.unwrap().state, PrinterState::Idle);
    forget().await;
    let f = job_file("cube.gcode", JobKind::Gcode);
    let t = gate.mint(
        sx_connect::Action::Upload,
        "bay-x",
        &sx_connect::params::upload("bay-x", &f.name, &f.sha256),
    );
    let rf = s.upload(f, &t).await.unwrap();
    forget().await;
    let opts = StartOptions::default();
    let t = gate.mint(
        sx_connect::Action::Start,
        "bay-x",
        &sx_connect::params::start("bay-x", &rf, &opts),
    );
    s.start(&rf, opts, &t).await.unwrap();
    wait_state(s.as_ref(), PrinterState::Printing).await;
}

#[tokio::test]
async fn an_unreachable_printer_is_reported_not_panicked() {
    let gate = Arc::new(MemoryGate::new());
    let cfg = config("bay-9", "moonraker", 1);
    let r = MoonrakerConnector::new(gate).connect(&cfg, &secrets(&[])).await;
    expect_code(r, ErrorCode::Unreachable);
}

#[tokio::test]
async fn creality_native_contract() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("creality", &[]).await;
    let mut cfg = config("bay-5", "creality", 0);
    cfg.port = None;
    cfg.protocol = Some("native".to_owned());
    cfg.ws_port = Some(mocks.port("creality"));
    cfg.http_port = Some(mocks.port("creality-http"));
    cfg.camera_port = Some(mocks.port("creality-camera"));
    let session = CrealityConnector::new(gate.clone())
        .connect(&cfg, &secrets(&[]))
        .await
        .unwrap();
    let case = Case {
        mocks: &mocks,
        mock: "creality",
        id: "bay-5",
        file: job_file("cube.gcode", JobKind::Gcode),
        start: StartOptions::default(),
        gate,
        camera: true,
        gcode: true,
    };
    run_contract(session.as_ref(), &case).await;

    // The printer got the subprotocol Creality Print uses, answered the heartbeat, and the upload
    // carried the folder field older models expect.
    let state = mocks.state().await;
    let log: Vec<String> = state["log"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|l| l.as_str().map(str::to_owned))
        .collect();
    assert!(
        log.iter().any(|l| l == "creality subprotocol wsslicer"),
        "{log:?}"
    );
    assert!(log.iter().any(|l| l == "creality heartbeat answered"), "{log:?}");
    assert!(
        log.iter()
            .any(|l| l == "creality upload path=\"\" name=cube.gcode"),
        "{log:?}"
    );
}

#[tokio::test]
async fn creality_probe_picks_the_native_interface_when_moonraker_is_absent() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("creality", &[]).await;
    let mut cfg = config("bay-5", "creality", 0);
    // Nothing listens on a Moonraker port; only the native interface answers.
    cfg.port = Some(1);
    cfg.ws_port = Some(mocks.port("creality"));
    cfg.http_port = Some(mocks.port("creality-http"));
    let session = CrealityConnector::new(gate)
        .connect(&cfg, &secrets(&[]))
        .await
        .unwrap();
    assert_eq!(
        session.status().await.unwrap().state,
        sx_connect::PrinterState::Idle
    );
    assert!(
        session
            .capabilities()
            .contains(&sx_connect::Capability::GcodeConsole)
    );
}

#[tokio::test]
async fn creality_probe_picks_moonraker_when_it_answers() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("moonraker,creality", &[]).await;
    let mut cfg = config("bay-5", "creality", mocks.port("moonraker"));
    cfg.ws_port = Some(mocks.port("creality"));
    let session = CrealityConnector::new(gate)
        .connect(&cfg, &secrets(&[]))
        .await
        .unwrap();
    // Moonraker's mock reports the finished Voron job; the native mock would report idle.
    let st = session.status().await.unwrap();
    assert_eq!(st.state, sx_connect::PrinterState::Idle);
    assert!(!session.capabilities().is_empty());
    let state = mocks.state().await;
    assert!(
        state["log"]
            .as_array()
            .unwrap()
            .iter()
            .all(|l| l != "creality heartbeat answered"),
        "the native socket must not have been opened"
    );
}

#[tokio::test]
async fn snapmaker_luban_pairs_and_passes_the_contract() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("snapmaker-luban", &[]).await;
    let mut cfg = config("bay-2", "snapmaker", mocks.port("snapmaker-luban"));
    cfg.credential_ref = Some("snapmaker-token".to_owned());
    let connector = SnapmakerConnector::new(gate.clone());

    // Without a stored token the printer counts as unpaired.
    expect_code(connector.connect(&cfg, &secrets(&[])).await, ErrorCode::Auth);
    // A made-up token is refused by the printer.
    expect_code(
        connector
            .connect(&cfg, &secrets(&[("snapmaker-token", "0".repeat(32))]))
            .await,
        ErrorCode::Auth,
    );
    // Pairing waits for the tap (the mock confirms after two status polls) and returns the token.
    let token = connector
        .authorize(&cfg, std::time::Duration::from_secs(20))
        .await
        .unwrap()
        .expect("a token");
    assert_eq!(token.len(), 32);
    // A pairing that is never confirmed times out as an auth error.
    let quiet = Mocks::start("snapmaker-luban", &[]).await;
    let mut cfg2 = config("bay-2", "snapmaker", quiet.port("snapmaker-luban"));
    cfg2.credential_ref = Some("snapmaker-token".to_owned());
    expect_code(
        connector.authorize(&cfg2, std::time::Duration::ZERO).await,
        ErrorCode::Auth,
    );

    let session = connector
        .connect(&cfg, &secrets(&[("snapmaker-token", token)]))
        .await
        .unwrap();
    let case = Case {
        mocks: &mocks,
        mock: "snapmaker-luban",
        id: "bay-2",
        file: job_file("cube.gcode", JobKind::Gcode),
        start: StartOptions::default(),
        gate,
        camera: false,
        gcode: true,
    };
    run_contract(session.as_ref(), &case).await;
}

// A dropped session (401) is reconnected with the stored token. A printer that forgot the token
// (powered off) has its new prompt cleared and says to pair again; a refusal on the screen stops the
// pairing at once. The connect reply's series names the machine.
#[tokio::test]
async fn snapmaker_luban_recovers_a_dropped_session_and_says_when_to_pair_again() {
    use sx_connect::LoginNeed;
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("snapmaker-luban", &[]).await;
    let mut cfg = config("bay-2", "snapmaker", mocks.port("snapmaker-luban"));
    cfg.credential_ref = Some("t".to_owned());
    let connector = SnapmakerConnector::new(gate.clone());
    let token = connector
        .authorize(&cfg, Duration::from_secs(20))
        .await
        .unwrap()
        .unwrap();
    let s = connector
        .connect(&cfg, &secrets(&[("t", token.clone())]))
        .await
        .unwrap();
    assert_eq!(
        s.hardware().await.unwrap().unwrap().model.as_deref(),
        Some("A350")
    );
    // The query form and the body form are both refused once, then the reconnect gets in.
    mocks
        .control("/snapmaker", serde_json::json!({ "drop": 2 }))
        .await;
    assert_eq!(s.status().await.unwrap().state, sx_connect::PrinterState::Idle);
    assert!(s.motion().await.unwrap().position.is_some());

    // Power cycle: the token is gone.
    mocks
        .control("/snapmaker", serde_json::json!({ "forget": true }))
        .await;
    let e = connector
        .connect(&cfg, &secrets(&[("t", token)]))
        .await
        .err()
        .unwrap();
    assert_eq!(e.login_need(), Some(LoginNeed::PairAgain), "{e}");
    let log = mocks.state().await["snapmaker-luban"]["log"].clone();
    assert!(
        log.as_array().unwrap().iter().any(|l| l == "disconnect"),
        "the prompt is cleared: {log}"
    );

    mocks
        .control("/snapmaker", serde_json::json!({ "decline": true }))
        .await;
    let e = connector
        .authorize(&cfg, Duration::from_secs(20))
        .await
        .err()
        .unwrap();
    assert_eq!(e.login_need(), Some(LoginNeed::Declined), "{e}");
}

// A Snapmaker 2.0 enclosure gives the live view its light and exhaust fan once it is attached and
// answering. A machine whose firmware has no enclosure endpoint (404) is not asked again that session,
// and its status is unaffected.
#[tokio::test]
async fn snapmaker_luban_reads_the_enclosure_light_and_fan() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("snapmaker-luban", &[]).await;
    mocks.set_state("snapmaker-luban", "idle").await;
    let mut cfg = config("bay-2", "snapmaker", mocks.port("snapmaker-luban"));
    cfg.credential_ref = Some("t".to_owned());
    let connector = SnapmakerConnector::new(gate.clone());
    let token = connector
        .authorize(&cfg, Duration::from_secs(20))
        .await
        .unwrap()
        .unwrap();
    let s = connector.connect(&cfg, &secrets(&[("t", token)])).await.unwrap();
    assert!(
        s.status().await.unwrap().live.is_none(),
        "no enclosure attached, nothing printing"
    );
    mocks
        .control(
            "/snapmaker",
            serde_json::json!({ "enclosure": { "ready": true, "led": 100, "fan": 100 } }),
        )
        .await;
    let live = s.status().await.unwrap().live.expect("the enclosure's part");
    assert_eq!(live.light, Some(true));
    assert_eq!(live.fans.and_then(|f| f.chamber), Some(100));
    mocks
        .control("/snapmaker", serde_json::json!({ "enclosure": { "led": 0 } }))
        .await;
    let live = s.status().await.unwrap().live.unwrap();
    assert_eq!(live.light, Some(false));

    // Firmware without the endpoint: the status still reads, and the session stops asking.
    mocks
        .control("/snapmaker", serde_json::json!({ "enclosure": null }))
        .await;
    let st = s.status().await.unwrap();
    assert_eq!(st.state, PrinterState::Idle);
    assert!(st.live.is_none());
    mocks
        .control(
            "/snapmaker",
            serde_json::json!({ "enclosure": { "ready": true, "led": 100 } }),
        )
        .await;
    assert!(s.status().await.unwrap().live.is_none(), "not asked again");
}

// The Snapmaker 2.0 enclosure light switches as Luban switches it, and the next status reads it back.
// With no enclosure attached, or firmware without the endpoint, the switch says so and sends nothing.
#[tokio::test]
async fn snapmaker_luban_switches_the_enclosure_light() {
    use sx_connect::{Action, params};
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("snapmaker-luban", &[]).await;
    mocks.set_state("snapmaker-luban", "idle").await;
    let mut cfg = config("bay-2", "snapmaker", mocks.port("snapmaker-luban"));
    cfg.credential_ref = Some("t".to_owned());
    let connector = SnapmakerConnector::new(gate.clone());
    let token = connector
        .authorize(&cfg, Duration::from_secs(20))
        .await
        .unwrap()
        .unwrap();
    let s = connector.connect(&cfg, &secrets(&[("t", token)])).await.unwrap();
    let light = |on: bool| gate.mint(Action::Adjust, "bay-2", &params::light("bay-2", on));
    let log = || async { mocks.state().await["snapmaker-luban"]["log"].to_string() };

    // No enclosure attached yet.
    let e = s.set_light(true, &light(true)).await.err().unwrap();
    assert_eq!(e.code(), ErrorCode::NotSupported, "{e}");
    assert!(!log().await.contains("enclosure led"), "nothing sent");

    mocks
        .control(
            "/snapmaker",
            serde_json::json!({ "enclosure": { "ready": true, "led": 0, "fan": 0 } }),
        )
        .await;
    s.set_light(true, &light(true)).await.unwrap();
    assert!(log().await.contains("enclosure led 100"));
    let live = s.status().await.unwrap().live.expect("the enclosure's part");
    assert_eq!(live.light, Some(true));
    assert_eq!(
        live.fans.and_then(|f| f.chamber),
        Some(0),
        "the fan is left alone"
    );
    s.set_light(false, &light(false)).await.unwrap();
    assert_eq!(s.status().await.unwrap().live.unwrap().light, Some(false));

    // A token approved for one state does not switch to the other.
    assert!(s.set_light(true, &light(false)).await.is_err());
    assert_eq!(s.status().await.unwrap().live.unwrap().light, Some(false));

    // Firmware without the endpoint.
    mocks
        .control("/snapmaker", serde_json::json!({ "enclosure": null }))
        .await;
    let e = s.set_light(true, &light(true)).await.err().unwrap();
    assert_eq!(e.code(), ErrorCode::NotSupported, "{e}");
}

// A J1 or Artisan found by a scan (port 8888) says SACP is not supported yet instead of failing as
// an unreachable 2.0 machine.
#[tokio::test]
async fn snapmaker_sacp_machines_say_they_are_not_supported_yet() {
    let connector = SnapmakerConnector::new(Arc::new(MemoryGate::new()));
    let mut cfg = config("j1", "snapmaker", 8888);
    cfg.host = "192.0.2.1".to_owned();
    let e = connector.connect(&cfg, &secrets(&[])).await.err().unwrap();
    assert_eq!(e.code(), ErrorCode::NotSupported);
    assert!(e.to_string().contains("SACP"), "{e}");
    cfg.port = Some(8080);
    cfg.protocol = Some("sacp".to_owned());
    expect_code(
        connector.authorize(&cfg, Duration::from_secs(1)).await,
        ErrorCode::NotSupported,
    );
}

#[tokio::test]
async fn snapmaker_starts_only_the_file_sent_last() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("snapmaker-luban", &[]).await;
    let mut cfg = config("bay-2", "snapmaker", mocks.port("snapmaker-luban"));
    cfg.credential_ref = Some("t".to_owned());
    let connector = SnapmakerConnector::new(gate.clone());
    let token = connector
        .authorize(&cfg, std::time::Duration::from_secs(20))
        .await
        .unwrap()
        .unwrap();
    let s = connector.connect(&cfg, &secrets(&[("t", token)])).await.unwrap();
    let a = job_file("a.gcode", JobKind::Gcode);
    let b = job_file("b.gcode", JobKind::Gcode);
    let ra = s
        .upload(
            a.clone(),
            &gate.mint(
                sx_connect::Action::Upload,
                "bay-2",
                &sx_connect::params::upload("bay-2", &a.name, &a.sha256),
            ),
        )
        .await
        .unwrap();
    let _rb = s
        .upload(
            b.clone(),
            &gate.mint(
                sx_connect::Action::Upload,
                "bay-2",
                &sx_connect::params::upload("bay-2", &b.name, &b.sha256),
            ),
        )
        .await
        .unwrap();
    let opts = StartOptions::default();
    let t = gate.mint(
        sx_connect::Action::Start,
        "bay-2",
        &sx_connect::params::start("bay-2", &ra, &opts),
    );
    expect_code(s.start(&ra, opts, &t).await, ErrorCode::NotFound);
}

#[tokio::test]
async fn prusalink_digest_login_passes_the_contract() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("prusalink", &["--digest"]).await;
    let mut cfg = config("bay-3", "prusalink", mocks.port("prusalink"));
    cfg.credential_ref = Some("prusa-pass".to_owned());
    cfg.username = Some(mocks.str("digestUser"));
    let connector = PrusaLinkConnector::new(gate.clone());

    // A missing password and a wrong one fail as auth errors.
    expect_code(connector.connect(&cfg, &secrets(&[])).await, ErrorCode::Auth);
    expect_code(
        connector
            .connect(&cfg, &secrets(&[("prusa-pass", "wrong".to_owned())]))
            .await,
        ErrorCode::Auth,
    );
    // Without a user name the login is `maker`, as on every Buddy printer.
    let mut no_user = cfg.clone();
    no_user.username = None;
    let s = connector
        .connect(&no_user, &secrets(&[("prusa-pass", mocks.str("digestPassword"))]))
        .await
        .unwrap();
    let hw = s.hardware().await.unwrap().unwrap();
    assert_eq!(hw.firmware.as_deref(), Some("6.2.4+mock"));
    assert_eq!(hw.serial.as_deref(), Some("CZPXMOCK0001"));
    assert_eq!(hw.hostname.as_deref(), Some("prusa-mock"));

    let session = connector
        .connect(&cfg, &secrets(&[("prusa-pass", mocks.str("digestPassword"))]))
        .await
        .unwrap();
    let case = Case {
        mocks: &mocks,
        mock: "prusalink",
        id: "bay-3",
        file: job_file("cube.gcode", JobKind::Gcode),
        start: StartOptions::default(),
        gate,
        camera: false,
        gcode: false,
    };
    run_contract(session.as_ref(), &case).await;
}

// The attributes (Cmd 1) name the model, firmware and mainboard id, the file list (Cmd 258) reads
// back what was sent, and an upload larger than the free storage is refused before it starts.
#[tokio::test]
async fn elegoo_reads_attributes_files_and_free_storage() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("elegoo", &[]).await;
    let cfg = config("bay-6", "elegoo", mocks.port("elegoo"));
    let s = ElegooConnector::new(gate.clone())
        .connect(&cfg, &secrets(&[]))
        .await
        .unwrap();
    let hw = s.hardware().await.unwrap().unwrap();
    assert_eq!(hw.model.as_deref(), Some("Centauri Carbon"));
    assert_eq!(hw.firmware.as_deref(), Some("V1.1.29"));
    assert_eq!(hw.serial.as_deref(), Some("000000000001d354"));
    assert_eq!(hw.build_volume_mm, Some([256.0, 256.0, 256.0]));
    let f = job_file("cube.gcode", JobKind::Gcode);
    let t = gate.mint(
        sx_connect::Action::Upload,
        "bay-6",
        &sx_connect::params::upload("bay-6", &f.name, &f.sha256),
    );
    s.upload(f, &t).await.unwrap();
    let files = s.list_files().await.unwrap();
    assert!(files.iter().any(|f| f.name == "cube.gcode"), "{files:?}");

    mocks
        .control("/elegoo", serde_json::json!({ "remainingMemory": 100 }))
        .await;
    // A new session reads the lowered free storage.
    let s = ElegooConnector::new(gate.clone())
        .connect(&cfg, &secrets(&[]))
        .await
        .unwrap();
    let f = job_file("big.gcode", JobKind::Gcode);
    let t = gate.mint(
        sx_connect::Action::Upload,
        "bay-6",
        &sx_connect::params::upload("bay-6", &f.name, &f.sha256),
    );
    let e = s.upload(f, &t).await.err().unwrap();
    assert_eq!(e.code(), ErrorCode::Refused);
    assert!(e.to_string().contains("free"), "{e}");
}

// PrusaLink answers a pause, resume or cancel in the wrong state with 409; each says what was wrong, in words for
// the action, as upload and start do.
#[tokio::test]
async fn prusalink_control_in_the_wrong_state_says_why() {
    use sx_connect::{Action, params};
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("prusalink", &[]).await;
    let cfg = config("bay-3", "prusalink", mocks.port("prusalink"));
    let s = PrusaLinkConnector::new(gate.clone())
        .connect(&cfg, &secrets(&[]))
        .await
        .unwrap();
    let f = job_file("a.gcode", JobKind::Gcode);
    let t = gate.mint(
        Action::Upload,
        "bay-3",
        &params::upload("bay-3", &f.name, &f.sha256),
    );
    let r = s.upload(f, &t).await.unwrap();
    let opts = StartOptions::default();
    let t = gate.mint(Action::Start, "bay-3", &params::start("bay-3", &r, &opts));
    s.start(&r, opts, &t).await.unwrap();
    let pause = || gate.mint(Action::Pause, "bay-3", &params::printer("bay-3"));
    let resume = || gate.mint(Action::Resume, "bay-3", &params::printer("bay-3"));
    s.pause(&pause()).await.unwrap();
    let again = s.pause(&pause()).await.unwrap_err();
    assert_eq!(again.code(), ErrorCode::BadState);
    assert!(again.to_string().contains("already paused"), "{again}");
    s.resume(&resume()).await.unwrap();
    let again = s.resume(&resume()).await.unwrap_err();
    assert_eq!(again.code(), ErrorCode::BadState);
    assert!(again.to_string().contains("not paused"), "{again}");
}

// The live view of an Elegoo printer: the print speed and the light always, and the height printing
// now while a job runs.
#[tokio::test]
async fn elegoo_live_view_reads_speed_light_and_height() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("elegoo", &[]).await;
    let cfg = config("bay-6", "elegoo", mocks.port("elegoo"));
    let s = ElegooConnector::new(gate.clone())
        .connect(&cfg, &secrets(&[]))
        .await
        .unwrap();
    let live = s.status().await.unwrap().live.unwrap();
    assert_eq!(live.speed_percent, Some(100));
    assert_eq!(live.light, Some(true));
    assert_eq!(live.layer_z_mm, None, "nothing prints yet");
    let f = job_file("cube.gcode", JobKind::Gcode);
    let t = gate.mint(
        sx_connect::Action::Upload,
        "bay-6",
        &sx_connect::params::upload("bay-6", &f.name, &f.sha256),
    );
    let rf = s.upload(f, &t).await.unwrap();
    let opts = StartOptions::default();
    let t = gate.mint(
        sx_connect::Action::Start,
        "bay-6",
        &sx_connect::params::start("bay-6", &rf, &opts),
    );
    s.start(&rf, opts, &t).await.unwrap();
    common::wait_state(s.as_ref(), sx_connect::PrinterState::Printing).await;
    let live = s.status().await.unwrap().live.unwrap();
    assert!(live.layer_z_mm.is_some(), "{live:?}");
    assert_eq!(live.speed_percent, Some(100));
}

// One secret field: a printer that answers 401 with no Digest challenge takes it as an API key.
// Uploads go to the storage the printer lists as writable, a printer without one says a USB drive
// is needed, and a 409 says the printer is busy.
#[tokio::test]
async fn prusalink_key_fallback_storage_and_busy() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("prusalink", &["--auth"]).await;
    let mut cfg = config("bay-3", "prusalink", mocks.port("prusalink"));
    cfg.credential_ref = Some("k".to_owned());
    let connector = PrusaLinkConnector::new(gate.clone());
    let s = connector
        .connect(&cfg, &secrets(&[("k", mocks.str("apiKey"))]))
        .await
        .unwrap();
    let up = |name: &str| {
        let f = job_file(name, JobKind::Gcode);
        let t = gate.mint(
            sx_connect::Action::Upload,
            "bay-3",
            &sx_connect::params::upload("bay-3", &f.name, &f.sha256),
        );
        (f, t)
    };
    mocks
        .control("/prusalink", serde_json::json!({ "storage": "local" }))
        .await;
    let (f, t) = up("a.gcode");
    let r = s.upload(f, &t).await.unwrap();
    assert_eq!(r.path, "local/a.gcode");
    let opts = StartOptions::default();
    let st = gate.mint(
        sx_connect::Action::Start,
        "bay-3",
        &sx_connect::params::start("bay-3", &r, &opts),
    );
    s.start(&r, opts, &st).await.unwrap();
    // Replacing the file that is printing draws a 409.
    let (f, t) = up("a.gcode");
    let busy = s.upload(f, &t).await.err().unwrap();
    assert_eq!(busy.code(), ErrorCode::BadState);
    assert!(busy.to_string().contains("printing"), "{busy}");
    mocks
        .control("/prusalink", serde_json::json!({ "storage": "none" }))
        .await;
    let (f, t) = up("b.gcode");
    let none = s.upload(f, &t).await.err().unwrap();
    assert_eq!(none.code(), ErrorCode::NotFound);
    assert!(none.to_string().contains("USB drive"), "{none}");
}

// A running PrusaLink job reports its speed and the height printing now, and a runout's own words reach the status
// (the fake's `status_printer`), not the general "needs attention".
#[tokio::test]
async fn prusalink_status_carries_speed_height_and_the_printers_reason() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("prusalink", &[]).await;
    let cfg = config("bay-3", "prusalink", mocks.port("prusalink"));
    let s = PrusaLinkConnector::new(gate.clone())
        .connect(&cfg, &secrets(&[]))
        .await
        .unwrap();
    let f = job_file("a.gcode", JobKind::Gcode);
    let t = gate.mint(
        sx_connect::Action::Upload,
        "bay-3",
        &sx_connect::params::upload("bay-3", &f.name, &f.sha256),
    );
    let r = s.upload(f, &t).await.unwrap();
    let opts = StartOptions::default();
    let t = gate.mint(
        sx_connect::Action::Start,
        "bay-3",
        &sx_connect::params::start("bay-3", &r, &opts),
    );
    s.start(&r, opts, &t).await.unwrap();
    let st = s.status().await.unwrap();
    assert_eq!(st.state, PrinterState::Printing);
    let live = st.live.expect("a live part while printing");
    assert_eq!(live.speed_percent, Some(100));
    assert!(live.layer_z_mm.is_some(), "{live:?}");
    mocks
        .control(
            "/fault",
            serde_json::json!({ "mock": "prusalink", "kind": "runout" }),
        )
        .await;
    let st = s.status().await.unwrap();
    assert_eq!(st.state, PrinterState::Paused);
    assert_eq!(st.message.as_deref(), Some("Filament runout"));
}

// A typed address is confirmed with `GET /api/version`, open or behind a Digest login. An open
// printer also gives its own name and serial from `/api/v1/info`. OctoPrint answers the same path and
// is not taken for PrusaLink.
#[tokio::test]
async fn prusalink_probe_confirms_a_typed_address() {
    let gate = Arc::new(MemoryGate::new());
    let at = |port| PrusaLinkConnector::new(gate.clone()).with_probe_port(port);
    let wait = Duration::from_secs(2);
    let mocks = Mocks::start("prusalink,octoprint", &[]).await;
    let p = at(mocks.port("prusalink"))
        .probe("127.0.0.1", wait)
        .await
        .unwrap();
    assert_eq!(
        (p.plugin.as_str(), p.name.as_deref(), p.serial.as_deref()),
        ("prusalink", Some("Bay 3"), Some("CZPXMOCK0001"))
    );
    assert!(
        at(mocks.port("octoprint"))
            .probe("127.0.0.1", wait)
            .await
            .is_none()
    );
    let locked = Mocks::start("prusalink", &["--digest"]).await;
    let p = at(locked.port("prusalink"))
        .probe("127.0.0.1", wait)
        .await
        .unwrap();
    assert_eq!((p.plugin.as_str(), p.name), ("prusalink", None));
}

// While a file lands on an idle PrusaLink printer, its status says so (the spec's `transfer`), with the
// share received; once the file is in, the printer reads as plain idle again.
#[tokio::test]
async fn prusalink_status_says_a_file_is_arriving() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("prusalink", &[]).await;
    mocks.set_state("prusalink", "idle").await;
    let cfg = config("bay-3", "prusalink", mocks.port("prusalink"));
    let s = PrusaLinkConnector::new(gate.clone())
        .connect(&cfg, &secrets(&[]))
        .await
        .unwrap();
    assert_eq!(s.status().await.unwrap().message, None);
    mocks.set_upload_delay("prusalink", 1500).await;
    let f = job_file("a.gcode", JobKind::Gcode);
    let t = gate.mint(
        sx_connect::Action::Upload,
        "bay-3",
        &sx_connect::params::upload("bay-3", &f.name, &f.sha256),
    );
    let watch = async {
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let st = s.status().await.unwrap();
            if let Some(m) = st.message.filter(|m| m.starts_with("Receiving a file (")) {
                return Some((st.state, m));
            }
        }
        None
    };
    let (up, seen) = tokio::join!(s.upload(f, &t), watch);
    up.unwrap();
    let (state, message) = seen.expect("the transfer shows while the file lands");
    assert_eq!(state, PrinterState::Idle);
    assert!(message.ends_with("%)"), "{message}");
    assert_eq!(s.status().await.unwrap().message, None);
}

// A scan probes the addresses the neighbour table lists with Prusa's MAC prefix (here handed in) and keeps the ones
// that answer as PrusaLink; with none listed it finds nothing.
#[tokio::test]
async fn prusalink_scan_finds_a_printer_from_the_neighbour_table() {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("prusalink", &[]).await;
    let found = PrusaLinkConnector::new(gate.clone())
        .with_probe_port(mocks.port("prusalink"))
        .with_neighbors(vec![std::net::Ipv4Addr::LOCALHOST])
        .discover(Duration::from_secs(2))
        .await;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        (
            found[0].plugin.as_str(),
            found[0].host.as_str(),
            found[0].name.as_deref()
        ),
        ("prusalink", "127.0.0.1", Some("Bay 3"))
    );
    let none = PrusaLinkConnector::new(gate)
        .with_probe_port(mocks.port("prusalink"))
        .with_neighbors(Vec::new())
        .discover(Duration::from_secs(2))
        .await;
    assert!(none.is_empty());
}

// A refused Moonraker sign-in says why: no key on a server that does not trust this computer, a
// wrong key, or logins forced on the server.
#[tokio::test]
async fn moonraker_says_why_a_sign_in_was_refused() {
    use sx_connect::LoginNeed;
    let conn = MoonrakerConnector::new(Arc::new(MemoryGate::new()));
    let keyed = Mocks::start("moonraker", &["--auth"]).await;
    let mut cfg = config("bay-4", "moonraker", keyed.port("moonraker"));
    let none = conn.connect(&cfg, &secrets(&[])).await.err().unwrap();
    assert_eq!(none.code(), ErrorCode::Auth);
    assert_eq!(none.login_need(), Some(LoginNeed::NotTrusted));
    assert!(none.to_string().contains("trusted_clients"), "{none}");
    cfg.credential_ref = Some("k".to_owned());
    let wrong = conn
        .connect(&cfg, &secrets(&[("k", "wrong".to_owned())]))
        .await
        .err()
        .unwrap();
    assert_eq!(wrong.login_need(), Some(LoginNeed::KeyWrong));
    let forced = Mocks::start("moonraker", &["--force-logins"]).await;
    let cfg = config("bay-4", "moonraker", forced.port("moonraker"));
    let login = conn.connect(&cfg, &secrets(&[])).await.err().unwrap();
    assert_eq!(login.login_need(), Some(LoginNeed::LoginRequired));
}

// An UltiMaker: found by its system reply, paired on its screen, and driven through the cluster API.
// Upload holds the file in SlicerX (the printer prints whatever arrives), so the printer sees nothing
// until the approved start.
#[tokio::test]
async fn ultimaker_holds_the_file_until_start_and_drives_the_job() {
    use sx_connect::{Action, Capability, PrinterState, params};
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("ultimaker", &["--camera"]).await;
    let port = mocks.port("ultimaker");
    let found = UltiMakerConnector::new(gate.clone())
        .with_probe_port(port)
        .probe("127.0.0.1", Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(
        (found.model.as_deref(), found.firmware.as_deref()),
        (Some("S5"), Some("7.4.1"))
    );
    let mut cfg = config("bay-7", "ultimaker", port);
    cfg.camera_port = Some(mocks.port("ultimaker-camera"));
    cfg.poll_ms = Some(100);
    let connector = UltiMakerConnector::new(gate.clone());
    // Pairing waits for Allow on the screen and returns id:key, which then signs in.
    let pair = connector
        .authorize(&cfg, Duration::from_secs(20))
        .await
        .unwrap()
        .unwrap();
    assert!(pair.contains(':'));
    cfg.credential_ref = Some("um".to_owned());
    expect_code(
        connector
            .connect(&cfg, &secrets(&[("um", "id:wrong".to_owned())]))
            .await,
        ErrorCode::Auth,
    );
    let s = connector.connect(&cfg, &secrets(&[("um", pair)])).await.unwrap();
    assert!(s.capabilities().contains(&Capability::FilamentSlots));
    let st = s.status().await.unwrap();
    assert_eq!(st.state, PrinterState::Idle);
    assert_eq!(st.slots[0].material.as_deref(), Some("PLA"));
    let hw = s.hardware().await.unwrap().unwrap();
    assert_eq!(hw.model.as_deref(), Some("S5"));
    assert_eq!(hw.extruders.len(), 2);

    let file = job_file("cube.gcode", JobKind::Gcode);
    let t = gate.mint(
        Action::Upload,
        "bay-7",
        &params::upload("bay-7", &file.name, &file.sha256),
    );
    let rf = s.upload(file.clone(), &t).await.unwrap();
    let files = mocks.state().await["ultimaker"]["files"].clone();
    assert_eq!(
        files.as_array().unwrap().len(),
        0,
        "nothing reaches the printer before the start"
    );
    let opts = StartOptions::default();
    let t = gate.mint(Action::Start, "bay-7", &params::start("bay-7", &rf, &opts));
    s.start(&rf, opts, &t).await.unwrap();
    let state = mocks.state().await;
    assert!(
        state["ultimaker"]["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["sha256"] == file.sha256.as_str())
    );
    assert_eq!(s.status().await.unwrap().state, PrinterState::Printing);
    // The pairing prompt and the job show the app's name: SlicerX here (tests/ultimaker_name.rs has an edition's).
    let log = state["ultimaker"]["log"].to_string();
    assert!(
        log.contains("pair request application=SlicerX user=SlicerX"),
        "{log}"
    );
    assert!(log.contains("job owner=SlicerX"), "{log}");
    s.pause(&gate.mint(Action::Pause, "bay-7", &params::printer("bay-7")))
        .await
        .unwrap();
    assert_eq!(s.status().await.unwrap().state, PrinterState::Paused);
    s.resume(&gate.mint(Action::Resume, "bay-7", &params::printer("bay-7")))
        .await
        .unwrap();
    s.cancel(&gate.mint(Action::Cancel, "bay-7", &params::printer("bay-7")))
        .await
        .unwrap();
    assert_eq!(s.status().await.unwrap().state, PrinterState::Idle);
    let img = s.snapshot().await.unwrap().expect("a frame");
    assert!(img.data.starts_with(&[0xff, 0xd8]));
    expect_code(
        s.send_gcode(
            "M105",
            &gate.mint(Action::Gcode, "bay-7", &params::gcode("bay-7", "M105")),
        )
        .await,
        ErrorCode::NotSupported,
    );
}

// Anycubic LAN Mode: the signed handshake hands out the broker login and a client certificate. The
// fake's broker wants the certificate, so the driver's first try (login alone) is refused and the
// second, with the certificate, gets in. The session then passes the contract: upload over
// gcode_upload, a start from the slicer sender, pause, resume and stop. A restart changes the login,
// and the session shakes hands again by itself. With LAN Mode off, the connection says so.
#[tokio::test]
async fn anycubic_lan_mode_passes_the_contract() {
    use sx_connect::{LoginNeed, PrinterState};
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("anycubic", &[]).await;
    let port = mocks.port("anycubic");
    let connector = AnycubicConnector::new(gate.clone()).with_probe_port(port);
    let found = connector
        .probe("127.0.0.1", Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(
        (found.model.as_deref(), found.lan_only),
        (Some("Kobra 3"), Some(true))
    );
    let cfg = config("bay-8", "anycubic", port);
    let s = connector.connect(&cfg, &secrets(&[])).await.unwrap();
    let hw = s.hardware().await.unwrap().unwrap();
    assert_eq!(
        (hw.model.as_deref(), hw.serial.as_deref()),
        (Some("Kobra 3"), Some("MOCKCN0001"))
    );
    // The ACE answers its getInfo.
    for _ in 0..50 {
        if !s.status().await.unwrap().slots.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        s.status().await.unwrap().slots[0].material.as_deref(),
        Some("PLA")
    );
    let case = Case {
        mocks: &mocks,
        mock: "anycubic",
        id: "bay-8",
        file: job_file("cube.gcode", JobKind::Gcode),
        start: StartOptions::default(),
        gate: gate.clone(),
        camera: false,
        gcode: false,
    };
    run_contract(s.as_ref(), &case).await;
    // The login alone was tried first and refused; the certificate got in.
    mocks.wait_log("anycubic mqtt refused").await;
    mocks.wait_log("anycubic mqtt connect").await;

    // A restart: new login, dropped connection, a new handshake on its own.
    mocks
        .control("/anycubic", serde_json::json!({ "rotate": true }))
        .await;
    let mut back = false;
    for _ in 0..100 {
        let st = mocks.state().await;
        let handshakes = st["log"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|l| *l == "anycubic handshake")
            .count();
        if handshakes >= 2 && s.status().await.unwrap().state != PrinterState::Offline {
            back = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(back, "the session did not come back after the login changed");

    mocks
        .control("/anycubic", serde_json::json!({ "cloud": true }))
        .await;
    let e = connector.connect(&cfg, &secrets(&[])).await.err().unwrap();
    assert_eq!(e.login_need(), Some(LoginNeed::LanModeOff), "{e}");
}

/// The HMS entry Authorization Control firmware raises when it turns a command away.
const VERIFY_HMS: &str = "0500_0500_0001_0007";

/// A session to the Bambu fake as an A1, after `/bambu` made it `printer`.
async fn bambu_a1(
    printer: serde_json::Value,
) -> (Mocks, Arc<MemoryGate>, Box<dyn sx_connect::PrinterSession>) {
    let gate = Arc::new(MemoryGate::new());
    let mocks = Mocks::start("bambu", &[]).await;
    mocks.set_state("bambu", "idle").await;
    let mut body = serde_json::json!({ "model": "N2S" });
    if let (Some(b), Some(p)) = (body.as_object_mut(), printer.as_object()) {
        b.extend(p.clone());
    }
    mocks.control("/bambu", body).await;
    let mut cfg = config("bay-1", "bambu-lan", mocks.port("bambu"));
    cfg.serial = Some(mocks.str("serial"));
    cfg.credential_ref = Some("bambu-code".to_owned());
    cfg.ftp_port = Some(mocks.port("bambu-ftp"));
    let sec = secrets(&[("bambu-code", mocks.str("accessCode"))]);
    let s = BambuConnector::new(gate.clone())
        .connect(&cfg, &sec)
        .await
        .unwrap();
    (mocks, gate, s)
}

/// Uploads `cube.gcode.3mf` and starts it, returning what the start came to.
async fn bambu_upload_and_start(
    s: &dyn sx_connect::PrinterSession,
    gate: &MemoryGate,
) -> Result<(), sx_connect::Error> {
    use sx_connect::{Action, params};
    let file = job_file("cube.gcode.3mf", JobKind::Gcode3mf);
    let t = gate.mint(
        Action::Upload,
        "bay-1",
        &params::upload("bay-1", &file.name, &file.sha256),
    );
    let rf = s.upload(file, &t).await.unwrap();
    let opts = StartOptions::default();
    let t = gate.mint(Action::Start, "bay-1", &params::start("bay-1", &rf, &opts));
    s.start(&rf, opts, &t).await
}

/// Waits until the printer lists the HMS entry `code` (stale or not), or, with `listed` false, no
/// longer lists it.
async fn wait_issue(s: &dyn sx_connect::PrinterSession, code: &str, listed: bool) {
    for _ in 0..100 {
        if s.issues().await.unwrap().iter().any(|i| i.code == code) == listed {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{code} listed should be {listed}: {:?}", s.issues().await);
}

// A print command turned away by Authorization Control puts the verification HMS entry in the
// report, whether the printer answered with the unsigned-command refusal (`verify`) or said nothing
// (`silent`), and the printer keeps it until it is cleared on its screen. On an idle printer the
// entry is history, not a problem now.
#[tokio::test]
async fn bambu_turned_away_commands_raise_the_verification_hms() {
    use sx_connect::{Action, params};
    let (mocks, gate, s) = bambu_a1(serde_json::json!({ "authorizationControl": "verify" })).await;
    assert!(s.issues().await.unwrap().is_empty());
    expect_code(
        bambu_upload_and_start(s.as_ref(), &gate).await,
        ErrorCode::NeedsDeveloperMode,
    );
    wait_issue(s.as_ref(), VERIFY_HMS, true).await;
    let issues = s.issues().await.unwrap();
    assert!(issues.iter().all(|i| i.stale), "{issues:?}");
    mocks.control("/bambu", serde_json::json!({ "hms": null })).await;
    wait_issue(s.as_ref(), VERIFY_HMS, false).await;

    // `silent`: a pause goes unanswered, stands as sent, and raises the entry all the same.
    let (mocks, gate, s) = bambu_a1(serde_json::json!({ "authorizationControl": "silent" })).await;
    mocks.set_state("bambu", "printing").await;
    wait_state(s.as_ref(), PrinterState::Printing).await;
    let t = gate.mint(Action::Pause, "bay-1", &params::printer("bay-1"));
    s.pause(&t).await.unwrap();
    mocks.wait_log("ignored pause").await;
    wait_issue(s.as_ref(), VERIFY_HMS, true).await;
}

// The case an A1 was reported in: the report says Developer Mode is on, and the printer still
// answers a start with the unsigned-command refusal and raises the verification HMS entry. Pinned as
// the driver reads it today: the session is not monitor-only and offers starts, the start fails as
// `needs_developer_mode` with the printer's reason, and the status does not say Developer Mode is
// needed, since the report says it is on.
#[tokio::test]
async fn bambu_refused_with_developer_mode_on_reads_as_today() {
    let (mocks, gate, s) =
        bambu_a1(serde_json::json!({ "authorizationControl": "despiteDeveloperMode" })).await;
    let st = s.status().await.unwrap();
    assert_eq!(st.live.as_ref().and_then(|l| l.monitor_only), None);
    assert_eq!(s.hardware().await.unwrap().unwrap().developer_mode, Some(true));
    assert!(s.capabilities().contains(&sx_connect::Capability::Start));
    let r = bambu_upload_and_start(s.as_ref(), &gate).await;
    let words = format!("{:?}", r.as_ref().err());
    assert!(words.contains("mqtt message verify failed"), "{words}");
    assert!(words.contains("sure: true"), "{words}");
    expect_code(r, ErrorCode::NeedsDeveloperMode);
    mocks.wait_log("unsigned project_file").await;
    wait_issue(s.as_ref(), VERIFY_HMS, true).await;
    let st = s.status().await.unwrap();
    assert_eq!(st.state, PrinterState::Idle);
    assert_eq!(st.live.as_ref().and_then(|l| l.needs_developer_mode), None);
    assert_eq!(st.live.as_ref().and_then(|l| l.monitor_only), None);
}

/// The fake's access code and serial (`MOCK_ACCESS_CODE` and `MOCK_SERIAL` in the fake's
/// bambu.ts), which the connection log must never hold.
const BAMBU_MOCK_SECRETS: [&str; 2] = ["12345678", "01S00C000000000"];

// Run by `bambu_connection_log_writes_replies_hms_and_fun` in a process of its own, with
// `SX_CONNECT_LOG` set before anything writes to the log; without it, it does nothing. A start is
// refused with Developer Mode on (raising the HMS entry), then the entry is cleared and Developer
// Mode goes off.
#[tokio::test]
async fn bambu_connection_log_session() {
    if std::env::var_os("SX_CONNECT_LOG").is_none() {
        return;
    }
    let (mocks, gate, s) =
        bambu_a1(serde_json::json!({ "authorizationControl": "despiteDeveloperMode" })).await;
    expect_code(
        bambu_upload_and_start(s.as_ref(), &gate).await,
        ErrorCode::NeedsDeveloperMode,
    );
    wait_issue(s.as_ref(), VERIFY_HMS, true).await;
    mocks
        .control(
            "/bambu",
            serde_json::json!({ "hms": null, "authorizationControl": null, "developerMode": false }),
        )
        .await;
    wait_issue(s.as_ref(), VERIFY_HMS, false).await;
    for _ in 0..100 {
        if s.status().await.unwrap().live.and_then(|l| l.monitor_only) == Some(true) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the report never said Developer Mode is off");
}

// The connection log (`SX_CONNECT_LOG`) writes each command sent (name and sequence id, the file
// name for a start, and the `fun` flags it went out under), each reply with its result, reason and
// err_code and whether this session sent it, the `fun` flags at sign-in and when they change, and
// each `hms` entry added or removed. It never holds the access code or the serial.
#[tokio::test]
async fn bambu_connection_log_writes_replies_hms_and_fun() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("sx-connect-log-{}-{nanos}.log", std::process::id()));
    let run = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "bambu_connection_log_session",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("SX_CONNECT_LOG", &path)
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(Duration::from_secs(120), run)
        .await
        .unwrap()
        .unwrap();
    let log = std::fs::read_to_string(&path).unwrap_or_default();
    let _ = std::fs::remove_file(&path);
    assert!(
        out.status.success(),
        "{}\n{}\n{log}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    // Each line is `<ms> <printer id> <text>`.
    let lines: Vec<&str> = log
        .lines()
        .filter_map(|l| {
            let mut parts = l.splitn(3, ' ');
            let _ms = parts.next();
            (parts.next() == Some("bay-1")).then(|| parts.next()).flatten()
        })
        .collect();
    let all = lines.join("\n");
    let position = |want: &str| lines.iter().position(|l| l.contains(want));
    for want in [
        "mqtt signed in",
        "send get_version seq 0",
        "reply get_version seq 0 result none reason none err_code none ours yes",
        "fun 3EC18FFF9CFF (developer mode on)",
        "hms listed none",
        "print_error 0000_0000",
        " file cube.gcode.3mf, fun 3EC18FFF9CFF (developer mode on)",
        "result failed reason \"mqtt message verify failed\" err_code 84033543 (0x05024007) ours yes",
        "hms added 0500_0500_0001_0007",
        "hms removed 0500_0500_0001_0007",
        "fun 3EC1AFFF9CFF (developer mode off)",
    ] {
        assert!(position(want).is_some(), "no line has {want:?}:\n{all}");
    }
    let send = lines
        .iter()
        .find(|l| l.starts_with("send project_file seq "))
        .unwrap();
    let seq = send
        .trim_start_matches("send project_file seq ")
        .split(' ')
        .next()
        .unwrap();
    assert!(
        position(&format!("reply project_file seq {seq} result failed")).is_some(),
        "{all}"
    );
    assert!(
        position("send project_file") < position("reply project_file"),
        "{all}"
    );
    assert!(position("reply project_file") < position("hms added"), "{all}");
    for secret in BAMBU_MOCK_SECRETS {
        assert!(!all.contains(secret), "{secret} in the log:\n{all}");
    }
}

// A file that takes longer than the ten seconds an ordinary request gets still arrives.
#[tokio::test]
async fn an_upload_may_take_longer_than_an_ordinary_request() {
    let gate = Arc::new(MemoryGate::new());
    let connectors: Vec<(&str, Box<dyn PrinterConnector>)> = vec![
        ("prusalink", Box::new(PrusaLinkConnector::new(gate.clone()))),
        ("octoprint", Box::new(OctoPrintConnector::new(gate.clone()))),
        ("snapmaker", Box::new(SnapmakerConnector::new(gate.clone()))),
        ("duet", Box::new(DuetConnector::new(gate.clone()))),
    ];
    let runs = connectors.into_iter().map(|(plugin, connector)| {
        let gate = gate.clone();
        async move {
            let (port, _) = paced_printer(|line| {
                let upload = line.starts_with("PUT ")
                    || ["POST /api/files/local", "prepare_print", "rr_upload"]
                        .iter()
                        .any(|p| line.contains(p));
                let wait = Duration::from_secs(if upload { 12 } else { 0 });
                let body = if line.contains("/api/v1/connect") {
                    r#"{"token":"paired","readonly":false,"series":"A350","headType":1}"#
                } else {
                    r#"{"err":0,"status":"IDLE"}"#
                };
                vec![(wait, body.to_owned())]
            })
            .await;
            let mut cfg = config("bay-x", plugin, port);
            cfg.credential_ref = (plugin == "snapmaker").then(|| "token".to_owned());
            let session = connector
                .connect(&cfg, &secrets(&[("token", "paired".to_owned())]))
                .await
                .unwrap();
            let file = job_file("cube.gcode", JobKind::Gcode);
            let token = gate.mint(
                sx_connect::Action::Upload,
                "bay-x",
                &sx_connect::params::upload("bay-x", &file.name, &file.sha256),
            );
            (plugin, session.upload(file, &token).await.map(|f| f.name))
        }
    });
    let failed: Vec<_> = futures::future::join_all(runs)
        .await
        .into_iter()
        .filter(|(_, sent)| sent.is_err())
        .collect();
    assert!(failed.is_empty(), "{failed:?}");
}

// The U1's file is read back before a start; a large one takes longer than the ten seconds an ordinary
// request gets, and the print still starts.
#[tokio::test]
async fn a_u1_start_reads_a_large_file_back_however_long_it_takes() {
    let pieces = ["G28\n", "G1 X10 E1\n", "G1 X20 E1\n"];
    let slow = pieces.map(|p| (Duration::from_secs(4), p.to_owned())).to_vec();
    let (port, seen) = paced_printer(move |line| {
        let body = if line.contains("/server/files/gcodes/") {
            return slow.clone();
        } else if line.contains("/printer/objects/list") {
            r#"{"result":{"objects":["print_task_config","extruder"]}}"#
        } else {
            r#"{"result":{}}"#
        };
        vec![(Duration::ZERO, body.to_owned())]
    })
    .await;
    let gate = Arc::new(MemoryGate::new());
    let session = MoonrakerConnector::new(gate.clone())
        .connect(&config("u1", "moonraker", port), &secrets(&[]))
        .await
        .unwrap();
    let file = sx_connect::RemoteFile {
        printer_id: "u1".into(),
        path: "large.gcode".into(),
        name: "large.gcode".into(),
        sha256: Some(toolhead_test_hash(pieces.concat().as_bytes())),
    };
    let opts = StartOptions::default();
    let token = gate.mint(
        sx_connect::Action::Start,
        "u1",
        &sx_connect::params::start("u1", &file, &opts),
    );
    session.start(&file, opts, &token).await.unwrap();
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("POST /printer/print/start"))
    );
}

// A server that stores a file under another name (OctoPrint can replace spaces) is asked to start the
// name it stored.
#[tokio::test]
async fn octoprint_starts_the_name_the_server_stored() {
    let (port, seen) = paced_printer(|line| {
        let body = if line == "POST /api/files/local" {
            r#"{"done":true,"files":{"local":{"name":"Plate_1.gcode","path":"Plate_1.gcode","origin":"local"}}}"#
        } else {
            "{}"
        };
        vec![(Duration::ZERO, body.to_owned())]
    })
    .await;
    let gate = Arc::new(MemoryGate::new());
    let session = OctoPrintConnector::new(gate.clone())
        .connect(&config("bay-2", "octoprint", port), &secrets(&[]))
        .await
        .unwrap();
    let file = job_file("Plate 1.gcode", JobKind::Gcode);
    let token = gate.mint(
        sx_connect::Action::Upload,
        "bay-2",
        &sx_connect::params::upload("bay-2", &file.name, &file.sha256),
    );
    let stored = session.upload(file, &token).await.unwrap();
    assert_eq!(stored.name, "Plate 1.gcode");
    let opts = StartOptions::default();
    let token = gate.mint(
        sx_connect::Action::Start,
        "bay-2",
        &sx_connect::params::start("bay-2", &stored, &opts),
    );
    session.start(&stored, opts, &token).await.unwrap();
    assert_eq!(
        seen.lock().unwrap().last().map(String::as_str),
        Some("POST /api/files/local/Plate_1.gcode")
    );
}
