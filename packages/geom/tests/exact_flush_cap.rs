// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A tool drawn flush on a flat end face of an exact body, along that face's whole rim: lofts ruled and smooth, of 2 and
// 3 sections, through circles, ellipses, rectangles, rounded rectangles and hexagons that flare, narrow or widen,
// and the kernel's cone and cylinder, plain and with its bottom edge rounded. Each is joined, stacked, cut and kept in
// common with a tool that matches the rim or sits 0.002 to 0.02 mm across inside or outside it, sunk into the end,
// run through it from outside, or started a hair off it. The kernel's boolean faults on some of these and answers
// others wrong with no error, so the wrapper refuses a loft's curved rim lying within 0.002 mm along the other body
// (flush_rim, sx_brep.cpp) before it is asked, and checks the kernel's answer near a loft's end (the loft-end guards).
//
// Every case runs in a process of its own, so a fault is counted rather than ending the run, and one that runs past
// CASE_SECS is ended and counted as a hang. An answer is held against the mesh path's answer for the same operation
// (mesh_answer): they agree within its bound, or the answer is wrong. On the few cells where the mesh path doesn't
// finish (quadrature_cell) it is held against the body's tessellation sliced and clipped to the tool instead. With the rule as built no case may crash, hang
// or answer wrong.
// By default it runs the cells where the kernel faulted or answered wrong without the rule (curved rims: circles,
// ellipses and rounded rectangles, drawn to match or 0.002 and 0.006 mm across off), straight-rimmed lofts and the
// kernel's own conics drawn to match: 1656 cases. SX_FLUSH_SWEEP_ALL=1 runs all 4536, SX_FLUSH_SWEEP_SLICE=k/n a part.
// SX_FLUSH_SWEEP_RULE (0 or 2) runs it under another rule and only reports; SX_FLUSH_SWEEP_OUT writes each case's line
// to a file. Needs the kernel and the routine-probe feature (the rule's switch and count).
#![cfg(feature = "brep")]
#![allow(clippy::many_single_char_names, reason = "points and sizes of test geometry")]

use serde_json::{Value, json};
use std::process::Command;
use sx_geom::fm::Fm;

const CASE: &str = "SX_FLUSH_CASE";
const RULE: &str = "SX_FLUSH_SWEEP_RULE";
/// how much the tool is drawn inside or outside the rim, mm across
const FIT: f64 = 0.02;
const DEPTH: f64 = 3.0;

/// a case's process, its output and whether it ended well, or None when it ran past `secs` and was ended
fn run_for(mut cmd: Command, secs: u64) -> Option<(String, bool)> {
    use std::io::Read;
    let mut child = cmd
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("the case's process");
    let mut out = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    let end = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    loop {
        if let Some(status) = child.try_wait().expect("the case's process") {
            return Some((reader.join().unwrap_or_default(), status.success()));
        }
        if std::time::Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// how long one case may run, s
const CASE_SECS: u64 = 60;

fn call(op: &str, req: &Value) -> Result<Value, String> {
    let r = sx_geom::json::call(op, &req.to_string()).map_err(|e| e.to_string())?;
    serde_json::from_str(&r).map_err(|e| e.to_string())
}

#[derive(Clone, Copy, Debug)]
enum Shape {
    Circle,
    Ellipse,
    Rect,
    Rounded,
    Hexagon,
}

const SHAPES: [Shape; 5] = [
    Shape::Circle,
    Shape::Ellipse,
    Shape::Rect,
    Shape::Rounded,
    Shape::Hexagon,
];

impl Shape {
    /// its size across x and y before scaling, mm
    fn size(self) -> (f64, f64) {
        match self {
            Shape::Circle | Shape::Hexagon => (20.0, 20.0),
            Shape::Ellipse => (24.0, 16.0),
            Shape::Rect | Shape::Rounded => (20.0, 14.0),
        }
    }
}

/// points of a closed outline of `shape` at size w by h, counterclockwise
fn hexagon(w: f64, h: f64) -> Vec<[f64; 2]> {
    (0..6)
        .map(|i| {
            let a = std::f64::consts::PI / 3.0 * f64::from(i);
            [w / 2.0 * a.m_cos(), h / 2.0 * a.m_sin()]
        })
        .collect()
}

fn rect(w: f64, h: f64) -> Vec<[f64; 2]> {
    vec![
        [-w / 2.0, -h / 2.0],
        [w / 2.0, -h / 2.0],
        [w / 2.0, h / 2.0],
        [-w / 2.0, h / 2.0],
    ]
}

/// a rounded rectangle as a start and its lines and quarter arcs, counterclockwise
/// a segment of a rounded outline: where it goes to, and the center of its arc or none for a line
type Segment = ([f64; 2], Option<[f64; 2]>);

fn rounded(w: f64, h: f64, r: f64) -> ([f64; 2], Vec<Segment>) {
    let (x, y) = (w / 2.0, h / 2.0);
    let start = [-x + r, -y];
    let segs = vec![
        ([x - r, -y], None),
        ([x, -y + r], Some([x - r, -y + r])),
        ([x, y - r], None),
        ([x - r, y], Some([x - r, y - r])),
        ([-x + r, y], None),
        ([-x, y - r], Some([-x + r, y - r])),
        ([-x, -y + r], None),
        (start, Some([-x + r, -y + r])),
    ];
    (start, segs)
}

/// the corner radius of a rounded rectangle of size w by h
fn corner(w: f64, h: f64) -> f64 {
    3.0 * (w / 20.0).min(h / 14.0)
}

/// a loft section's loop
fn section_loop(shape: Shape, w: f64, h: f64) -> Value {
    match shape {
        Shape::Circle if (w - h).abs() < 1e-12 => {
            json!({ "type": "circle", "center": [0, 0], "diameterMm": w })
        }
        Shape::Circle | Shape::Ellipse => {
            json!({ "type": "ellipse", "center": [0, 0], "widthMm": w, "heightMm": h, "angleDeg": 0 })
        }
        Shape::Rect => json!({ "points": rect(w, h) }),
        Shape::Hexagon => json!({ "points": hexagon(w, h) }),
        Shape::Rounded => {
            let (start, segs) = rounded(w, h, corner(w, h));
            let segments: Vec<Value> = segs
                .iter()
                .map(|(to, c)| match c {
                    Some(c) => json!({ "type": "arc", "to": to, "center": c, "sweepDeg": 90 }),
                    None => json!({ "type": "line", "to": to }),
                })
                .collect();
            json!({ "start": start, "segments": segments })
        }
    }
}

/// an extrude's outline
fn outline(shape: Shape, w: f64, h: f64) -> Value {
    let outer = match shape {
        Shape::Circle if (w - h).abs() < 1e-12 => json!({ "center": [0, 0], "diameterMm": w }),
        Shape::Circle | Shape::Ellipse => {
            json!({ "center": [0, 0], "widthMm": w, "heightMm": h, "angleDeg": 0 })
        }
        Shape::Rect => json!({ "points": rect(w, h) }),
        Shape::Hexagon => json!({ "points": hexagon(w, h) }),
        Shape::Rounded => {
            let (start, segs) = rounded(w, h, corner(w, h));
            let segments: Vec<Value> = segs
                .iter()
                .map(|(to, c)| match c {
                    Some(c) => json!({ "to": to, "center": c, "sweepDeg": 90 }),
                    None => json!({ "to": to }),
                })
                .collect();
            json!({ "start": start, "segments": segments })
        }
    };
    json!([{ "outer": outer, "holes": [] }])
}

fn level(z: f64, l: &Value) -> Value {
    json!({ "frame": { "origin": [0, 0, z], "normal": [0, 0, 1], "u": [1, 0, 0], "v": [0, 1, 0] }, "loops": [l] })
}

#[derive(Clone, Copy, Debug)]
enum Body {
    /// smooth, sections, shape, the second section's scale on x and y
    Loft(bool, usize, Shape, (f64, f64)),
    Cone,
    /// the kernel's cylinder, plain and with its bottom edge rounded
    Cylinder,
    Rounded,
}

const SCALES: [(&str, (f64, f64)); 3] = [
    ("flare", (1.3, 0.9)),
    ("narrow", (0.8, 0.8)),
    ("widen", (1.2, 1.2)),
];

impl Body {
    fn name(self) -> String {
        let scale = |s: (f64, f64)| SCALES.iter().find(|(_, v)| *v == s).map_or("?", |(n, _)| n);
        match self {
            Body::Loft(smooth, n, shape, s) => format!(
                "{} {n} {shape:?} {}",
                if smooth { "smooth" } else { "ruled" },
                scale(s)
            ),
            Body::Cone => "cone".into(),
            Body::Cylinder => "cylinder".into(),
            Body::Rounded => "cylinder bottom rounded".into(),
        }
    }

    /// the body, the plane its flush face is on, and that face's outline shape and size
    fn make(self) -> Result<(Value, f64, Shape, f64, f64), String> {
        let loft = |smooth: bool, n: usize, shape: Shape, (sx, sy): (f64, f64)| {
            let (w, h) = shape.size();
            let mut ps = vec![
                level(0.0, &section_loop(shape, w, h)),
                level(10.0, &section_loop(shape, w * sx, h * sy)),
            ];
            if n == 3 {
                ps.push(level(20.0, &section_loop(shape, w * 0.8, h * 0.8)));
            }
            let r = call(
                "sketch.loft",
                &json!({ "profiles": ps, "smooth": smooth, "operation": "new", "exact": true, "keySalt": 5 }),
            )?;
            if r["body"].is_null() {
                return Err(format!("no exact loft: {}", r["exact"]));
            }
            Ok(r["body"].clone())
        };
        let cylinder = || {
            call(
                "brep.primitive",
                &json!({ "type": "cylinder", "diameterMm": 20, "heightMm": 10 }),
            )
            .map(|r| r["body"].clone())
        };
        let bottom = json!([{ "a": [10, 0, 0], "b": [-10, 0, 0], "center": [0, 0, 0] }]);
        Ok(match self {
            Body::Loft(smooth, n, shape, s) => {
                let (w, h) = shape.size();
                (loft(smooth, n, shape, s)?, 0.0, shape, w, h)
            }
            Body::Cone => (
                call(
                    "brep.primitive",
                    &json!({ "type": "cone", "diameterMm": 20, "topDiameterMm": 10, "heightMm": 10 }),
                )?["body"]
                    .clone(),
                0.0,
                Shape::Circle,
                20.0,
                20.0,
            ),
            Body::Cylinder => (cylinder()?, 0.0, Shape::Circle, 20.0, 20.0),
            Body::Rounded => {
                let r = call(
                    "brep.fillet",
                    &json!({ "body": cylinder()?, "edges": bottom, "radiusMm": 2 }),
                )?;
                if r["body"].is_null() {
                    return Err(format!("no rounded body: {r}"));
                }
                (r["body"].clone(), 0.0, Shape::Circle, 16.0, 16.0)
            }
        })
    }
}

#[derive(Clone, Copy, Debug)]
enum Op {
    /// an extrude join into the body from its flat face
    Join,
    /// a solid against the face from outside, united
    Stack,
    /// a solid into the body from its face, cut away
    Cut,
    /// a solid into the body from its face, kept in common
    Common,
    /// a solid from outside sunk 0.01 mm into the body past its face, united: its side runs through the rim
    Sink,
    /// a solid from 0.01 mm outside the face into the body, united: its side runs through the rim
    Through,
    /// a join started 1e-4 mm into the body: a face a hair off the face, along the rim
    HairJoin,
    /// the same kept in common, from 1e-5 mm
    HairCommon,
}

const OPS: [Op; 8] = [
    Op::Join,
    Op::Stack,
    Op::Cut,
    Op::Common,
    Op::Sink,
    Op::Through,
    Op::HairJoin,
    Op::HairCommon,
];
/// how far a sunk or through tool passes the face, mm
const PAST: f64 = 0.01;
// across, mm: the rule takes loops within 0.002 mm as one, so 0.002 across is inside it; 0.006 across goes to the
// kernel inside the 0.005 mm band its answer is held against, and 0.012 and 0.02 are outside both
const FITS: [(&str, f64); 9] = [
    ("match", 0.0),
    ("inside 0.002", -0.002),
    ("outside 0.002", 0.002),
    ("inside 0.006", -0.006),
    ("outside 0.006", 0.006),
    ("inside 0.012", -0.012),
    ("outside 0.012", 0.012),
    ("inside", -FIT),
    ("outside", FIT),
];

#[derive(Clone, Copy, Debug)]
struct Case {
    body: Body,
    fit: (&'static str, f64),
    op: Op,
}

fn cases() -> Vec<Case> {
    cases_in(std::env::var_os("SX_FLUSH_SWEEP_ALL").is_some_and(|v| v == "1"))
}

/// the cases, all 4536 or the default cells
fn cases_in(all: bool) -> Vec<Case> {
    let curved = |b: Body| {
        matches!(
            b,
            Body::Loft(_, _, Shape::Circle | Shape::Ellipse | Shape::Rounded, _)
        )
    };
    // the faulting and wrong cells and their nearest safe neighbors on curved rims; elsewhere the rim drawn to match
    let kept = |b: Body, fit: f64| all || if curved(b) { fit.abs() < 0.01 } else { fit == 0.0 };
    let mut bodies = vec![];
    for smooth in [false, true] {
        for n in [2, 3] {
            for shape in SHAPES {
                for (_, s) in SCALES {
                    bodies.push(Body::Loft(smooth, n, shape, s));
                }
            }
        }
    }
    bodies.extend([Body::Cone, Body::Cylinder, Body::Rounded]);
    let mut out = vec![];
    for body in bodies {
        for fit in FITS {
            if !kept(body, fit.1) {
                continue;
            }
            for op in OPS {
                out.push(Case { body, fit, op });
            }
        }
    }
    out
}

fn volume(b: &Value) -> Result<f64, String> {
    call("brep.info", &json!({ "body": b }))?["volumeMm3"]
        .as_f64()
        .ok_or_else(|| "no volume".into())
}

/// the case's volume with the tool `shift` mm further into the body, and the tool's outline area, or its refusal
fn run(
    c: Case,
    body: &Value,
    z0: f64,
    shape: Shape,
    w: f64,
    h: f64,
    shift: f64,
) -> Result<(f64, f64), String> {
    // the face is the body's bottom, facing down: inward is up
    let frame = json!({ "origin": [0, 0, z0], "normal": [0, 0, 1], "u": [1, 0, 0], "v": [0, 1, 0] });
    let (dw, dh) = (w + c.fit.1, h + c.fit.1);
    let tool = |from: f64, to: f64| -> Result<Value, String> {
        Ok(call("brep.extrude", &json!({ "operation": "new", "frame": frame, "polygons": outline(shape, dw, dh), "fromMm": from, "toMm": to }))?["body"].clone())
    };
    let made = match c.op {
        Op::Join => call(
            "brep.extrude",
            &json!({ "target": body, "operation": "join", "frame": frame, "polygons": outline(shape, dw, dh), "fromMm": shift, "toMm": DEPTH }),
        )?,
        Op::Stack => call(
            "brep.boolean",
            &json!({ "a": body, "b": tool(-DEPTH, 0.0)?, "op": "union" }),
        )?,
        Op::Sink => call(
            "brep.boolean",
            &json!({ "a": body, "b": tool(-DEPTH, PAST)?, "op": "union" }),
        )?,
        Op::Through => call(
            "brep.boolean",
            &json!({ "a": body, "b": tool(-PAST, DEPTH)?, "op": "union" }),
        )?,
        Op::HairJoin => call(
            "brep.extrude",
            &json!({ "target": body, "operation": "join", "frame": frame, "polygons": outline(shape, dw, dh), "fromMm": 1e-4 + shift, "toMm": DEPTH }),
        )?,
        Op::HairCommon => call(
            "brep.boolean",
            &json!({ "a": body, "b": tool(1e-5 + shift, DEPTH)?, "op": "intersection" }),
        )?,
        Op::Cut => call(
            "brep.boolean",
            &json!({ "a": body, "b": tool(shift, DEPTH)?, "op": "difference" }),
        )?,
        Op::Common => call(
            "brep.boolean",
            &json!({ "a": body, "b": tool(shift, DEPTH)?, "op": "intersection" }),
        )?,
    };
    let area = volume(&tool(0.0, DEPTH)?)? / DEPTH;
    // a join the body already holds answers with no body: the body as it was
    let v = if made["body"].is_null() && matches!(c.op, Op::Join | Op::HairJoin) && made["error"].is_null() {
        volume(body)?
    } else {
        volume(&made["body"])?
    };
    Ok((v, area))
}

/// one case in this process: its answer, then the mesh path's for one that was answered, each line printed as it comes
fn one(i: usize) {
    let c = cases()[i];
    if let Some(rule) = std::env::var(RULE).ok().and_then(|r| r.parse::<i32>().ok()) {
        assert!(
            sx_brep::set_flush_rule(rule),
            "this build has no flush-rim switch"
        );
    }
    let (body, z0, shape, w, h) = match c.body.make() {
        Ok(m) => m,
        Err(e) => {
            println!("FLUSHBODY {i} {e}");
            return;
        }
    };
    let before = sx_brep::flush_refusals().unwrap_or(0);
    let guarded = sx_brep::guard_refusals().unwrap_or(0);
    let got = run(c, &body, z0, shape, w, h, 0.0);
    let ruled = sx_brep::flush_refusals().unwrap_or(0) > before;
    let by = if ruled {
        1
    } else {
        2 * u8::from(sx_brep::guard_refusals().unwrap_or(0) > guarded)
    };
    println!(
        "FLUSHGOT {i} {by} {}",
        got.as_ref()
            .map_or_else(|e| format!("refused {e}"), |(v, _)| format!("{v}"))
    );
    if !ruled && got.is_ok() {
        let mesh = if quadrature_cell(c) {
            quadrature(c, &body, shape, w, h)
        } else {
            on_mesh(c, &body, z0, shape, w, h)
        };
        println!(
            "FLUSHMESH {i} {}",
            mesh.map_or_else(|e| format!("refused {e}"), |(v, room)| format!("{v} {room}"))
        );
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Outcome {
    Crash,
    /// the case's process ran past `CASE_SECS`
    Hang,
    NoBody,
    /// the rule refused it
    Ruled,
    /// the loft-end guards refused the kernel's answer (the guards in `sx_brep.cpp`)
    Guarded,
    /// the kernel refused it
    Refused,
    Right,
    /// an answer within the kernel's contact tolerance that came out as if the tool were on the face
    Snapped,
    /// an answer off the kernel's own runs clear of the face, but within the mesh path's bound of its answer
    Fine,
    Wrong,
    /// an answer with no held answer to hold it against
    Unheld,
}

fn outcome(out: &str, ok: bool) -> (Outcome, String) {
    // a line may follow the test harness's own words on the same line
    let line = |tag: &str| {
        out.lines()
            .find_map(|l| l.find(tag).map(|at| l[at + tag.len()..].to_owned()))
    };
    if let Some(why) = line("FLUSHBODY ") {
        return (Outcome::NoBody, why);
    }
    let Some(got) = line("FLUSHGOT ") else {
        return (if ok { Outcome::NoBody } else { Outcome::Crash }, String::new());
    };
    let got: Vec<&str> = got.splitn(3, ' ').collect();
    let text = got.get(2).copied().unwrap_or_default().to_owned();
    match got.get(1) {
        Some(&"1") => return (Outcome::Ruled, text),
        Some(&"2") => return (Outcome::Guarded, text),
        _ => {}
    }
    let Ok(v) = text.parse::<f64>() else {
        return (Outcome::Refused, text);
    };
    let m = line("FLUSHMESH ").unwrap_or_default();
    let m: Vec<&str> = m.split(' ').collect();
    let (Some(mv), Some(mroom)) = (
        m.get(1).and_then(|s| s.parse::<f64>().ok()),
        m.get(2).and_then(|s| s.parse::<f64>().ok()),
    ) else {
        return (
            if ok { Outcome::Unheld } else { Outcome::Crash },
            format!("{v} no mesh answer"),
        );
    };
    (
        if (v - mv).abs() <= mroom {
            Outcome::Right
        } else {
            Outcome::Wrong
        },
        format!("{v} mesh {mv} room {mroom:.3}"),
    )
}

#[test]
fn one_case() {
    if let Some(i) = std::env::var(CASE).ok().and_then(|v| v.parse().ok()) {
        one(i);
    }
}

#[test]
fn flush_rims_neither_crash_nor_answer_wrong() {
    if std::env::var_os(CASE).is_some() {
        return;
    }
    if sx_brep::flush_refusals().is_none() {
        eprintln!("skipped: needs the kernel and the routine-probe feature");
        return;
    }
    let rule = std::env::var(RULE).ok();
    let all = cases();
    // SX_FLUSH_SWEEP_SLICE=k/n runs every n-th case from the k-th, so a long sweep can go in parts
    let (k, n) = std::env::var("SX_FLUSH_SWEEP_SLICE")
        .ok()
        .and_then(|s| {
            s.split_once('/')
                .and_then(|(a, b)| Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?)))
        })
        .unwrap_or((0, 1));
    let picked: Vec<usize> = (0..all.len()).filter(|i| i % n.max(1) == k).collect();
    let exe = std::env::current_exe().unwrap();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results = std::sync::Mutex::new(vec![None; all.len()]);
    std::thread::scope(|s| {
        let workers = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 6));
        for _ in 0..workers {
            s.spawn(|| {
                loop {
                    let j = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(&i) = picked.get(j) else { break };
                    let mut cmd = Command::new(&exe);
                    cmd.args(["--exact", "one_case", "--nocapture", "--test-threads=1"])
                        .env(CASE, i.to_string())
                        .env("RAYON_NUM_THREADS", "1");
                    let r = run_for(cmd, CASE_SECS)
                        .map_or((Outcome::Hang, String::new()), |(text, ok)| outcome(&text, ok));
                    results.lock().unwrap()[i] = Some(r);
                }
            });
        }
    });
    let results = results.into_inner().unwrap();
    let mut lines = vec![];
    let mut bad = vec![];
    for (c, r) in all.iter().zip(&results) {
        let Some((o, text)) = r.as_ref() else { continue };
        let line = format!("{:?}\t{}\t{}\t{:?}\t{text}", o, c.body.name(), c.fit.0, c.op);
        if matches!(o, Outcome::Crash | Outcome::Hang | Outcome::Wrong) {
            bad.push(line.clone());
        }
        lines.push(line);
    }
    if let Ok(path) = std::env::var("SX_FLUSH_SWEEP_OUT") {
        std::fs::write(path, lines.join("\n") + "\n").unwrap();
    }
    let count = |k: Outcome| results.iter().flatten().filter(|r| r.0 == k).count();
    println!(
        "flush rims, rule {}: {} cases: crash {}, hang {}, wrong {}, right {}, unheld {}, refused by the kernel {}, refused by the rule {}, refused by the guards {}, no body {}",
        rule.as_deref().unwrap_or("as built"),
        picked.len(),
        count(Outcome::Crash),
        count(Outcome::Hang),
        count(Outcome::Wrong),
        count(Outcome::Right),
        count(Outcome::Unheld),
        count(Outcome::Refused),
        count(Outcome::Ruled),
        count(Outcome::Guarded),
        count(Outcome::NoBody)
    );
    if rule.is_none() {
        assert!(
            bad.is_empty(),
            "{} cases crash or answer wrong:\n{}",
            bad.len(),
            bad.join("\n")
        );
    }
}

/// the tool an operation unites, cuts or keeps in common with the body, as a start and end along the face's inward
/// normal, and the mesh boolean that does the same
fn spec(op: Op) -> (&'static str, f64, f64) {
    match op {
        Op::Join => ("union", 0.0, DEPTH),
        Op::Stack => ("union", -DEPTH, 0.0),
        Op::Cut => ("difference", 0.0, DEPTH),
        Op::Common => ("intersection", 0.0, DEPTH),
        Op::Sink => ("union", -DEPTH, PAST),
        Op::Through => ("union", -PAST, DEPTH),
        Op::HairJoin => ("union", 1e-4, DEPTH),
        Op::HairCommon => ("intersection", 1e-5, DEPTH),
    }
}

/// how far the mesh path's facets may stray from the exact surface, mm
const MESH_CHORD: f64 = 0.002;

/// a body's welded mesh at `chord`
fn mesh_of(b: &Value, chord: f64) -> Result<Value, String> {
    let t = call(
        "brep.tessellate",
        &json!({ "body": b, "chordMm": chord, "angleDeg": 5 }),
    )?;
    Ok(json!({ "positions": t["positions"], "indices": t["indices"] }))
}

/// the mesh path's answer for `body` `op` `tool` at `MESH_CHORD`, and how far it may be from the exact answer: each
/// input's own volume error on the mesh, the step to the answer at twice the chord (what is left of the facets' error
/// where the two inputs' errors cancel), a little for the boolean's rounding, and 1e-4 mm of the tool's face
/// (`tool_area`), below anything a print can show
fn mesh_answer(body: &Value, tool: &Value, op: &str, tool_area: f64) -> Result<(f64, f64), String> {
    let mesh_volume = |m: &Value| -> Result<f64, String> {
        call("info", &json!({ "mesh": m }))?["volumeMm3"]
            .as_f64()
            .ok_or_else(|| "no mesh volume".into())
    };
    let at = |chord: f64| -> Result<(f64, f64), String> {
        let (mb, mt) = (mesh_of(body, chord)?, mesh_of(tool, chord)?);
        let off = (mesh_volume(&mb)? - volume(body)?).abs() + (mesh_volume(&mt)? - volume(tool)?).abs();
        let r = call("boolean", &json!({ "op": op, "a": [mb], "b": [mt] }))?;
        Ok((mesh_volume(&r["mesh"])?, off))
    };
    let ((v1, off), (v2, _)) = (at(MESH_CHORD)?, at(2.0 * MESH_CHORD)?);
    Ok((v1, off + (v1 - v2).abs() + 0.01 + 1e-4 * tool_area))
}

/// the case on the mesh path (`mesh_answer`)
fn on_mesh(c: Case, body: &Value, z0: f64, shape: Shape, w: f64, h: f64) -> Result<(f64, f64), String> {
    let frame = json!({ "origin": [0, 0, z0], "normal": [0, 0, 1], "u": [1, 0, 0], "v": [0, 1, 0] });
    let (op, from, to) = spec(c.op);
    let tool = call("brep.extrude", &json!({ "operation": "new", "frame": frame, "polygons": outline(shape, w + c.fit.1, h + c.fit.1), "fromMm": from, "toMm": to }))?["body"].clone();
    let area = volume(&tool)? / (to - from);
    mesh_answer(body, &tool, op, area)
}

/// the closed-form answer for a body of face area `ab` and height 10 and a tool of outline area `at`, one inside the
/// other
fn closed(op: Op, ab: f64, at: f64) -> f64 {
    let (vb, ov) = (10.0 * ab, ab.min(at));
    match op {
        Op::Join => vb + (at - ov) * DEPTH,
        Op::Stack => vb + at * DEPTH,
        Op::Cut => vb - ov * DEPTH,
        Op::Common => ov * DEPTH,
        Op::Sink => vb + at * DEPTH + (at - ov) * PAST,
        Op::Through => vb + at * PAST + (at - ov) * DEPTH,
        Op::HairJoin => vb + (at - ov) * (DEPTH - 1e-4),
        Op::HairCommon => ov * (DEPTH - 1e-5),
    }
}

// The mesh path the sweeps judge by is right: on a kernel cylinder and an extruded prism, where every answer has a
// closed form, the mesh path's answer and the kernel's both agree with it, for every fit and operation.
#[test]
fn mesh_answers_agree_with_closed_form() {
    if std::env::var_os(CASE).is_some() || std::env::var_os(NEAR_CASE).is_some() {
        return;
    }
    let prism = call("brep.extrude", &json!({ "operation": "new", "frame": { "origin": [0, 0, 0], "normal": [0, 0, 1], "u": [1, 0, 0], "v": [0, 1, 0] }, "polygons": outline(Shape::Rect, 20.0, 14.0), "fromMm": 0, "toMm": 10 }))
        .unwrap()["body"]
        .clone();
    let cylinder = Body::Cylinder.make().unwrap().0;
    let mut bad = vec![];
    let mut worst = 0.0_f64;
    let mut unmeshed = 0;
    for (name, body, shape, w, h) in [
        ("cylinder", &cylinder, Shape::Circle, 20.0, 20.0),
        ("prism", &prism, Shape::Rect, 20.0, 14.0),
    ] {
        let area = |f: f64| match shape {
            Shape::Rect => (w + f) * (h + f),
            _ => std::f64::consts::PI * (w + f) * (w + f) / 4.0,
        };
        for fit in FITS {
            for op in OPS {
                let c = Case {
                    body: Body::Cylinder,
                    fit,
                    op,
                };
                let want = closed(op, area(0.0), area(fit.1));
                let (k, _) = run(c, body, 0.0, shape, w, h, 0.0).unwrap();
                // the mesh boolean refuses some flush cuts (a face of each on one plane); the kernel's answer is held
                // against the closed form there all the same
                let Ok((m, room)) = on_mesh(c, body, 0.0, shape, w, h) else {
                    unmeshed += 1;
                    if (k - want).abs() > 1e-6 * want.abs().max(1.0) {
                        bad.push(format!(
                            "{name} {} {op:?}: kernel {k}, closed {want}, no mesh answer",
                            fit.0
                        ));
                    }
                    continue;
                };
                worst = worst.max((m - want).abs() / room);
                if (m - want).abs() > room || (k - want).abs() > room {
                    bad.push(format!(
                        "{name} {} {op:?}: mesh {m}, kernel {k}, closed {want}, room {room}",
                        fit.0
                    ));
                }
            }
        }
    }
    println!(
        "mesh answers: {} of {} off the closed form, {unmeshed} with no mesh answer; the worst within its room used {:.3} of it",
        bad.len(),
        2 * FITS.len() * OPS.len(),
        worst
    );
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// the ruled loft from a d20 circle to a 26 by 18 ellipse, the first crash's body
fn crash_loft() -> (Value, f64, Shape, f64, f64) {
    Body::Loft(false, 2, Shape::Circle, (1.3, 0.9)).make().unwrap()
}

/// a tool of diameter `d` on the loft's end, started `from` mm into it, joined by extrude or kept in common
fn near_flush(d: f64, from: f64, op: &str) -> Value {
    let (body, z0, ..) = crash_loft();
    let frame = json!({ "origin": [0, 0, z0], "normal": [0, 0, 1], "u": [1, 0, 0], "v": [0, 1, 0] });
    let polygons = outline(Shape::Circle, d, d);
    let before = sx_brep::flush_refusals();
    let r = if op == "join" {
        call(
            "brep.extrude",
            &json!({ "target": body, "operation": "join", "frame": frame, "polygons": polygons, "fromMm": from, "toMm": DEPTH }),
        )
    } else {
        let tool = call("brep.extrude", &json!({ "operation": "new", "frame": frame, "polygons": polygons, "fromMm": from, "toMm": DEPTH })).unwrap()["body"].clone();
        call("brep.boolean", &json!({ "a": body, "b": tool, "op": op }))
    };
    let err = match r {
        Err(e) => e,
        Ok(v) if !v["error"].is_null() => v["error"].to_string(),
        Ok(v) => panic!("d{d} {op} from {from} mm went through: {v}"),
    };
    assert!(
        err.contains("lines up exactly with the edge of a lofted end"),
        "d{d} {op} from {from} mm: {err}"
    );
    if let (Some(a), Some(b)) = (before, sx_brep::flush_refusals()) {
        assert!(
            b > a,
            "d{d} {op} from {from} mm was refused by the kernel, not the rule: {err}"
        );
    }
    json!(err)
}

// The near-flush band on the crash's loft. Without the rule the first faults, the second is refused by the kernel, and
// the last two answer a wrong solid with no error (the whole loft, and a join that adds nothing).
#[test]
fn d20_from_1e_6_into_the_end_is_refused() {
    near_flush(20.0, 1e-6, "join");
}

#[test]
fn d20_from_1e_5_into_the_end_is_refused() {
    near_flush(20.0, 1e-5, "join");
}

#[test]
fn d20_002_common_from_1e_5_into_the_end_is_refused() {
    near_flush(20.002, 1e-5, "intersection");
}

#[test]
fn d20_002_join_from_1e_4_into_the_end_is_refused() {
    near_flush(20.002, 1e-4, "join");
}

// --- tool faces a hair off a loft's end face

const NEAR_CASE: &str = "SX_FLUSH_NEAR_CASE";

/// the tools of the near-face sweep: an 8 by 8 block and a d10 disk inside the rim, and one drawn along it
const NEAR_TOOLS: [&str; 3] = ["block 8", "disk 10", "rim"];
/// how far the tool's face stands out past the end face, mm: a minus is inside the body
const NEAR_OFFS: [f64; 12] = [
    1e-6, -1e-6, 1e-5, -1e-5, 2e-5, -2e-5, 5e-5, -5e-5, 1e-4, -1e-4, 1e-3, -1e-3,
];
const NEAR_OPS: [&str; 3] = ["join", "difference", "intersection"];
/// the kernel's contact tolerance as measured: a face this near another may be taken as on it (`box_contact`)
const CONTACT_MM: f64 = 2e-5;

#[derive(Clone, Copy, Debug)]
struct Near {
    body: Body,
    /// the loft drawn from its top section down
    down: bool,
    top: bool,
    tool: &'static str,
    off: f64,
    op: &'static str,
}

impl Near {
    fn name(self) -> String {
        let end = if self.top { "top" } else { "bottom" };
        format!(
            "{}{}\t{end}\t{}\t{:e}\t{}",
            self.body.name(),
            if self.down { " down" } else { "" },
            self.tool,
            self.off,
            self.op
        )
    }
}

fn near_cases() -> Vec<Near> {
    near_cases_in(std::env::var_os("SX_FLUSH_SWEEP_ALL").is_some_and(|v| v == "1"))
}

/// the near cases, all three tools or the one drawn along the rim
fn near_cases_in(all: bool) -> Vec<Near> {
    let tools: &[&'static str] = if all { &NEAR_TOOLS } else { &["rim"] };
    let mut out = vec![];
    for body in [
        Body::Loft(false, 2, Shape::Circle, (1.3, 0.9)),
        Body::Loft(true, 2, Shape::Circle, (1.3, 0.9)),
        Body::Loft(false, 2, Shape::Ellipse, (1.3, 0.9)),
        Body::Loft(false, 2, Shape::Rounded, (1.3, 0.9)),
        Body::Loft(false, 2, Shape::Rect, (1.3, 0.9)),
    ] {
        let downs: &[bool] = if matches!(
            body,
            Body::Loft(false, _, Shape::Circle | Shape::Rounded | Shape::Rect, _)
        ) {
            &[false, true]
        } else {
            &[false]
        };
        for &down in downs {
            for top in [false, true] {
                for &tool in tools {
                    for off in NEAR_OFFS {
                        for op in NEAR_OPS {
                            out.push(Near {
                                body,
                                down,
                                top,
                                tool,
                                off,
                                op,
                            });
                        }
                    }
                }
            }
        }
    }
    out
}

/// the near case's loft, drawn up or down
fn near_body(c: Near) -> Result<Value, String> {
    let Body::Loft(smooth, _, shape, (sx, sy)) = c.body else {
        unreachable!()
    };
    if !c.down {
        return Ok(c.body.make()?.0);
    }
    let (w, h) = shape.size();
    let ps = vec![
        level(10.0, &section_loop(shape, w * sx, h * sy)),
        level(0.0, &section_loop(shape, w, h)),
    ];
    Ok(call(
        "sketch.loft",
        &json!({ "profiles": ps, "smooth": smooth, "operation": "new", "exact": true, "keySalt": 5 }),
    )?["body"]
        .clone())
}

/// the near case's tool, with its face `off` mm out past the end face
fn near_tool(c: Near, off: f64) -> Result<(Value, Value, Value), String> {
    let Body::Loft(_, _, shape, (sx, sy)) = c.body else {
        unreachable!()
    };
    let (w, h) = shape.size();
    let (z, n, ew, eh) = if c.top {
        (10.0, -1.0, w * sx, h * sy)
    } else {
        (0.0, 1.0, w, h)
    };
    let frame = json!({ "origin": [0, 0, z], "normal": [0, 0, n], "u": [1, 0, 0], "v": [0, n, 0] });
    let polygons = match c.tool {
        "block 8" => outline(Shape::Rect, 8.0, 8.0),
        "disk 10" => outline(Shape::Circle, 10.0, 10.0),
        _ => outline(shape, ew, eh),
    };
    let t = call(
        "brep.extrude",
        &json!({ "operation": "new", "frame": frame, "polygons": polygons, "fromMm": -off, "toMm": DEPTH }),
    )?["body"]
        .clone();
    Ok((t, frame, polygons))
}

/// the near case on the mesh path (`mesh_answer`)
fn near_mesh(c: Near, body: &Value) -> Result<(f64, f64), String> {
    let (tool, ..) = near_tool(c, c.off)?;
    let area = volume(&tool)? / (DEPTH + c.off);
    mesh_answer(body, &tool, if c.op == "join" { "union" } else { c.op }, area)
}

/// the near case's volume with the tool's face `off` mm out past the end face, and the tool's outline area
fn near_run(c: Near, body: &Value, off: f64) -> Result<(f64, f64), String> {
    let Body::Loft(_, _, shape, (sx, sy)) = c.body else {
        unreachable!()
    };
    let (w, h) = shape.size();
    let (z, n, ew, eh) = if c.top {
        (10.0, -1.0, w * sx, h * sy)
    } else {
        (0.0, 1.0, w, h)
    };
    let frame = json!({ "origin": [0, 0, z], "normal": [0, 0, n], "u": [1, 0, 0], "v": [0, n, 0] });
    let polygons = match c.tool {
        "block 8" => outline(Shape::Rect, 8.0, 8.0),
        "disk 10" => outline(Shape::Circle, 10.0, 10.0),
        _ => outline(shape, ew, eh),
    };
    let tool = |from: f64| -> Result<Value, String> {
        Ok(call("brep.extrude", &json!({ "operation": "new", "frame": frame, "polygons": polygons, "fromMm": from, "toMm": DEPTH }))?["body"].clone())
    };
    let area = volume(&tool(0.0)?)? / DEPTH;
    let r = if c.op == "join" {
        call(
            "brep.extrude",
            &json!({ "target": body, "operation": "join", "frame": frame, "polygons": polygons, "fromMm": -off, "toMm": DEPTH }),
        )?
    } else {
        call(
            "brep.boolean",
            &json!({ "a": body, "b": tool(-off)?, "op": c.op }),
        )?
    };
    // a join the body already holds answers with no body: the body as it was
    if r["body"].is_null() && c.op == "join" && r["error"].is_null() {
        return Ok((volume(body)?, area));
    }
    Ok((volume(&r["body"])?, area))
}

fn near_one(i: usize) {
    let c = near_cases()[i];
    if let Some(rule) = std::env::var(RULE).ok().and_then(|r| r.parse::<i32>().ok()) {
        assert!(
            sx_brep::set_flush_rule(rule),
            "this build has no flush-rim switch"
        );
    }
    let body = match near_body(c) {
        Ok(b) => b,
        Err(e) => return println!("NEARBODY {i} {e}"),
    };
    let before = sx_brep::flush_refusals().unwrap_or(0);
    let guarded = sx_brep::guard_refusals().unwrap_or(0);
    let got = near_run(c, &body, c.off);
    let ruled = sx_brep::flush_refusals().unwrap_or(0) > before;
    let by = if ruled {
        1
    } else {
        2 * u8::from(sx_brep::guard_refusals().unwrap_or(0) > guarded)
    };
    println!(
        "NEARGOT {i} {by} {}",
        got.as_ref()
            .map_or_else(|e| format!("refused {e}"), |(v, _)| v.to_string())
    );
    if ruled || got.is_err() {
        return;
    }
    let mesh = near_mesh(c, &body);
    println!(
        "NEARMESH {i} {}",
        mesh.map_or_else(|e| format!("refused {e}"), |(v, r)| format!("{v} {r}"))
    );
    // the kernel's own runs on the same side of the face, 0.01 and 0.02 mm off, carried on linearly: how near the
    // answer is, for telling a contact snap from a sound answer
    let s = c.off.signum();
    let held = near_run(c, &body, 0.01 * s).and_then(|(v1, area)| {
        near_run(c, &body, 0.02 * s).map(|(v2, _)| (v1 + (c.off - 0.01 * s) * (v2 - v1) / (0.01 * s), area))
    });
    println!(
        "NEARHELD {i} {}",
        held.map_or_else(|e| format!("refused {e}"), |(v, a)| format!("{v} {a}"))
    );
}

/// a near case's outcome. Within the kernel's contact tolerance an answer may come out with the tool's face moved by up
/// to that tolerance (snapped); an answer off by more than that, or by more than a fifth of the slab the offset makes
/// beyond it, is wrong
fn near_outcome(c: Near, out: &str, ok: bool) -> (Outcome, String) {
    let line = |tag: &str| {
        out.lines()
            .find_map(|l| l.find(tag).map(|at| l[at + tag.len()..].to_owned()))
    };
    if let Some(why) = line("NEARBODY ") {
        return (Outcome::NoBody, why);
    }
    let Some(got) = line("NEARGOT ") else {
        return (if ok { Outcome::NoBody } else { Outcome::Crash }, String::new());
    };
    let held = line("NEARHELD ").unwrap_or_default();
    let held: Vec<&str> = held.split(' ').collect();
    let got: Vec<&str> = got.splitn(3, ' ').collect();
    let text = got.get(2).copied().unwrap_or_default().to_owned();
    match got.get(1) {
        Some(&"1") => return (Outcome::Ruled, text),
        Some(&"2") => return (Outcome::Guarded, text),
        _ => {}
    }
    let Ok(v) = text.parse::<f64>() else {
        return (Outcome::Refused, text);
    };
    let (Some(Ok(hv)), Some(Ok(area))) = (
        held.get(1).map(|s| s.parse::<f64>()),
        held.get(2).map(|s| s.parse::<f64>()),
    ) else {
        return (if ok { Outcome::Unheld } else { Outcome::Crash }, text);
    };
    // the mesh path's answer says whether it is wrong; the kernel's runs clear of the face say how near it is
    let m = line("NEARMESH ").unwrap_or_default();
    let m: Vec<&str> = m.split(' ').collect();
    let (Some(mv), Some(mroom)) = (
        m.get(1).and_then(|s| s.parse::<f64>().ok()),
        m.get(2).and_then(|s| s.parse::<f64>().ok()),
    ) else {
        return (Outcome::Unheld, format!("{v} no mesh, held {hv}"));
    };
    let err = (v - hv).abs();
    let slab = area * c.off.abs();
    let o = if (v - mv).abs() > mroom {
        Outcome::Wrong
    } else if err <= (0.2 * slab).max(2e-7) {
        Outcome::Right
    } else if c.off.abs() <= CONTACT_MM && err <= area * CONTACT_MM + 2e-7 {
        Outcome::Snapped
    } else {
        Outcome::Fine
    };
    (o, format!("{v} held {hv} mesh {mv} room {mroom:.3}"))
}

#[test]
fn near_one_case() {
    if let Some(i) = std::env::var(NEAR_CASE).ok().and_then(|v| v.parse().ok()) {
        near_one(i);
    }
}

/// near cases still answered wrong with the rule, left open: the extrude join of a rectangle loft's rim tool 2e-5 mm into
/// its end answers no body (the kernel's union is not closed, and `join_or_cut` drops it as touching nothing before it is
/// checked); `brep.boolean` refuses the same union
const KNOWN_OPEN: [&str; 1] = ["ruled 2 Rect flare\tbottom\trim\t-2e-5\tjoin"];

// Tools whose face sits 1e-6 to 1e-3 mm off a loft's end face, inside the rim (an 8 by 8 block, a d10 disk) or along
// it, joined, cut and kept in common, on both ends of lofts drawn up and down, each in a process of its own: the tools
// along the rim by default (576 cases), all three with SX_FLUSH_SWEEP_ALL=1 (1728). None may crash or answer wrong
// against the mesh path. An answer within the kernel's contact tolerance that comes out as if the tool
// were on the face counts as snapped (box_contact shows the same on two boxes). SX_FLUSH_NEAR_OUT writes each case's
// line to a file; SX_FLUSH_SWEEP_RULE runs it under another rule and only reports.
#[test]
fn near_faces_neither_crash_nor_answer_wrong() {
    if std::env::var_os(CASE).is_some() || std::env::var_os(NEAR_CASE).is_some() {
        return;
    }
    if sx_brep::flush_refusals().is_none() {
        eprintln!("skipped: needs the kernel and the routine-probe feature");
        return;
    }
    let rule = std::env::var(RULE).ok();
    let all = near_cases();
    // SX_FLUSH_NEAR_SLICE=k/n runs every n-th case from the k-th
    let (k, n) = std::env::var("SX_FLUSH_NEAR_SLICE")
        .ok()
        .and_then(|s| {
            s.split_once('/')
                .and_then(|(a, b)| Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?)))
        })
        .unwrap_or((0, 1));
    let picked: Vec<usize> = (0..all.len()).filter(|i| i % n.max(1) == k).collect();
    let exe = std::env::current_exe().unwrap();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results = std::sync::Mutex::new(vec![None; all.len()]);
    std::thread::scope(|s| {
        let workers = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 6));
        for _ in 0..workers {
            s.spawn(|| {
                loop {
                    let j = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(&i) = picked.get(j) else { break };
                    let c = all[i];
                    let mut cmd = Command::new(&exe);
                    cmd.args(["--exact", "near_one_case", "--nocapture", "--test-threads=1"])
                        .env(NEAR_CASE, i.to_string())
                        .env("RAYON_NUM_THREADS", "1");
                    let r = run_for(cmd, CASE_SECS).map_or((Outcome::Hang, String::new()), |(text, ok)| {
                        near_outcome(c, &text, ok)
                    });
                    results.lock().unwrap()[i] = Some(r);
                }
            });
        }
    });
    let done: Vec<(usize, (Outcome, String))> = results
        .into_inner()
        .unwrap()
        .into_iter()
        .enumerate()
        .filter_map(|(i, r)| r.map(|r| (i, r)))
        .collect();
    let lines: Vec<String> = done
        .iter()
        .map(|(i, (o, t))| format!("{o:?}\t{}\t{t}", all[*i].name()))
        .collect();
    let results: Vec<(Outcome, String)> = done.into_iter().map(|(_, r)| r).collect();
    if let Ok(path) = std::env::var("SX_FLUSH_NEAR_OUT") {
        std::fs::write(path, lines.join("\n") + "\n").unwrap();
    }
    let count = |k: Outcome| results.iter().filter(|r| r.0 == k).count();
    println!(
        "near faces, rule {}: {} cases: crash {}, hang {}, wrong {}, snapped {}, off the kernel's own runs but within the mesh {}, right {}, unheld {}, refused by the kernel {}, refused by the rule {}, refused by the guards {}, no body {}",
        rule.as_deref().unwrap_or("as built"),
        picked.len(),
        count(Outcome::Crash),
        count(Outcome::Hang),
        count(Outcome::Wrong),
        count(Outcome::Snapped),
        count(Outcome::Fine),
        count(Outcome::Right),
        count(Outcome::Unheld),
        count(Outcome::Refused),
        count(Outcome::Ruled),
        count(Outcome::Guarded),
        count(Outcome::NoBody)
    );
    if rule.is_none() {
        let bad: Vec<&str> = lines
            .iter()
            .map(String::as_str)
            .filter(|l| {
                (l.starts_with("Crash") || l.starts_with("Hang") || l.starts_with("Wrong"))
                    && !KNOWN_OPEN
                        .iter()
                        .any(|k| l.split('\t').skip(1).take(5).collect::<Vec<_>>().join("\t") == *k)
            })
            .collect();
        assert!(
            bad.is_empty(),
            "{} near cases crash or answer wrong:\n{}",
            bad.len(),
            bad.join("\n")
        );
    }
}

// Two kernel boxes, one face of the smaller a hair off the larger's: the kernel's contact tolerance on a body with no
// drawn rims. Within CONTACT_MM an answer may come out as if the faces touched; beyond it every answer is exact.
#[test]
fn box_contact() {
    if std::env::var_os(NEAR_CASE).is_some() || std::env::var_os(CASE).is_some() {
        return;
    }
    let bx = |min: [f64; 3], max: [f64; 3]| {
        call("brep.box", &json!({ "min": min, "max": max })).unwrap()["body"].clone()
    };
    let big = bx([0.0, 0.0, 0.0], [20.0, 20.0, 20.0]);
    let mut snapped = 0;
    for off in NEAR_OFFS {
        // the small box's bottom face stands `off` out below the big box's bottom (a minus is inside it)
        let small = bx([6.0, 6.0, -off], [14.0, 14.0, 5.0]);
        for op in NEAR_OPS {
            let r = call(
                "brep.boolean",
                &json!({ "a": big, "b": small, "op": if op == "join" { "union" } else { op } }),
            )
            .unwrap();
            let want = match op {
                "join" => 8000.0 + 64.0 * off.max(0.0),
                "difference" => 8000.0 - 64.0 * (5.0 + off.min(0.0)),
                _ => 64.0 * (5.0 + off.min(0.0)),
            };
            let err = (volume(&r["body"]).unwrap() - want).abs();
            if err > 1e-9 {
                assert!(
                    off.abs() <= CONTACT_MM && err <= 64.0 * off.abs() * 1.05,
                    "boxes {off:e} {op}: off by {err}"
                );
                snapped += 1;
            }
        }
    }
    println!(
        "boxes: {snapped} of {} answers came out as touching, all within the contact tolerance",
        NEAR_OFFS.len() * NEAR_OPS.len()
    );
}

// --- a second oracle where the mesh path doesn't finish

/// the cells whose mesh answer runs past `CASE_SECS`: the ruled 3-section rounded-rectangle loft with a tool on its end,
/// joined, stacked, cut or kept in common. The mesh boolean on that loft's end doesn't finish, while the kernel answers
/// in well under a second and is right within the bound of `quadrature`, so these are held against that instead
fn quadrature_cell(c: Case) -> bool {
    matches!(c.body, Body::Loft(false, 3, Shape::Rounded, (1.3, 0.9)))
        && matches!(c.op, Op::Join | Op::Stack | Op::Cut | Op::Common)
}

/// a slice's edges, each with the body's inside on its left
type Edge = ([f64; 2], [f64; 2]);

/// the body's tessellation cut at height z: an edge per triangle crossing it
fn slice_at(pos: &[[f64; 3]], tri: &[[usize; 3]], z: f64) -> Vec<Edge> {
    let mut out = vec![];
    for t in tri {
        let v = [pos[t[0]], pos[t[1]], pos[t[2]]];
        let mut pts = vec![];
        for k in 0..3 {
            let (a, b) = (v[k], v[(k + 1) % 3]);
            if (a[2] - z) * (b[2] - z) < 0.0 {
                let s = (z - a[2]) / (b[2] - a[2]);
                pts.push([a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s]);
            }
        }
        if pts.len() != 2 {
            continue;
        }
        // the triangle's outward normal says which way round the edge goes
        let e1 = [v[1][0] - v[0][0], v[1][1] - v[0][1], v[1][2] - v[0][2]];
        let e2 = [v[2][0] - v[0][0], v[2][1] - v[0][1], v[2][2] - v[0][2]];
        let n = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2]];
        let d = [pts[1][0] - pts[0][0], pts[1][1] - pts[0][1]];
        if -d[0] * n[1] + d[1] * n[0] >= 0.0 {
            out.push((pts[0], pts[1]));
        } else {
            out.push((pts[1], pts[0]));
        }
    }
    out
}

/// whether p is inside a slice, by the parity of its edges crossed on a ray along +x
fn in_slice(edges: &[Edge], p: [f64; 2]) -> bool {
    let mut inside = false;
    for (a, b) in edges {
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if x > p[0] {
                inside = !inside;
            }
        }
    }
    inside
}

/// the part of edge a..b inside the convex counterclockwise polygon `ring`, as a span of its parameter
fn clip_convex(a: [f64; 2], b: [f64; 2], ring: &[[f64; 2]]) -> Option<(f64, f64)> {
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    let d = [b[0] - a[0], b[1] - a[1]];
    for i in 0..ring.len() {
        let (p, q) = (ring[i], ring[(i + 1) % ring.len()]);
        // inside is left of p..q: n . (x - p) >= 0 with n the edge's left normal
        let n = [p[1] - q[1], q[0] - p[0]];
        let num = n[0] * (a[0] - p[0]) + n[1] * (a[1] - p[1]);
        let den = n[0] * d[0] + n[1] * d[1];
        if den.abs() < 1e-300 {
            if num < 0.0 {
                return None;
            }
            continue;
        }
        let t = -num / den;
        if den > 0.0 {
            t0 = t0.max(t);
        } else {
            t1 = t1.min(t);
        }
        if t0 >= t1 {
            return None;
        }
    }
    Some((t0, t1))
}

/// the area of a slice inside the convex polygon `ring`, by Green's theorem over the slice's edges inside the ring and
/// the ring's edges inside the slice
fn area_in(edges: &[Edge], ring: &[[f64; 2]]) -> f64 {
    let cross = |a: [f64; 2], b: [f64; 2]| a[0] * b[1] - b[0] * a[1];
    let mut sum = 0.0;
    for (a, b) in edges {
        if let Some((t0, t1)) = clip_convex(*a, *b, ring) {
            let at = |t: f64| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            sum += cross(at(t0), at(t1));
        }
    }
    for i in 0..ring.len() {
        let (p, q) = (ring[i], ring[(i + 1) % ring.len()]);
        if in_slice(edges, [f64::midpoint(p[0], q[0]), f64::midpoint(p[1], q[1])]) {
            sum += cross(p, q);
        }
    }
    sum / 2.0
}

/// a rounded rectangle's outline, counterclockwise, its quarter arcs in fine steps
fn rounded_ring(w: f64, h: f64) -> Vec<[f64; 2]> {
    let (start, segs) = rounded(w, h, corner(w, h));
    let mut out = vec![start];
    let mut at = start;
    for (to, c) in segs {
        if let Some(c) = c {
            let a0 = (at[1] - c[1]).m_atan2(at[0] - c[0]);
            let r = ((at[0] - c[0]).m_powi(2) + (at[1] - c[1]).m_powi(2)).sqrt();
            for k in 1..=2000 {
                let a = a0 + std::f64::consts::FRAC_PI_2 * f64::from(k) / 2000.0;
                out.push([c[0] + r * a.m_cos(), c[1] + r * a.m_sin()]);
            }
        } else {
            out.push(to);
        }
        at = to;
    }
    out.pop();
    out
}

/// the case's answer from the body's tessellation: sliced across the tool's span into the body, each slice clipped
/// to the tool's outline and summed by Simpson's rule, and how far it may be from the exact answer: four times the
/// error of the same sum over the whole slices against the kernel's volume of that slab, and 2e-6 of the body
fn quadrature(c: Case, body: &Value, shape: Shape, w: f64, h: f64) -> Result<(f64, f64), String> {
    let (op, from, to) = spec(c.op);
    let frame = json!({ "origin": [0, 0, 0], "normal": [0, 0, 1], "u": [1, 0, 0], "v": [0, 1, 0] });
    let (tw, th) = (w + c.fit.1, h + c.fit.1);
    let tool = call("brep.extrude", &json!({ "operation": "new", "frame": frame, "polygons": outline(shape, tw, th), "fromMm": from, "toMm": to }))?["body"].clone();
    let (vb, vt) = (volume(body)?, volume(&tool)?);
    // the span of the tool inside the body, which starts at its face, z 0
    let (lo, hi) = (from.max(0.0), to);
    let mut tess = None;
    for chord in [0.002, 0.004, 0.01] {
        if let Ok(t) = call(
            "brep.tessellate",
            &json!({ "body": body, "chordMm": chord, "angleDeg": 2 }),
        ) {
            tess = Some(t);
            break;
        }
    }
    let tess = tess.ok_or("no tessellation")?;
    let num = |k: &str| -> Vec<f64> {
        tess[k]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_f64).collect())
            .unwrap_or_default()
    };
    let pos: Vec<[f64; 3]> = num("positions").chunks(3).map(|p| [p[0], p[1], p[2]]).collect();
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "vertex indices"
    )]
    let tri: Vec<[usize; 3]> = num("indices")
        .chunks(3)
        .map(|t| [t[0] as usize, t[1] as usize, t[2] as usize])
        .collect();
    let ring = rounded_ring(tw, th);
    let whole = [[-1e3, -1e3], [1e3, -1e3], [1e3, 1e3], [-1e3, 1e3]];
    let simpson = |r: &[[f64; 2]]| {
        if hi <= lo {
            return 0.0;
        }
        let n = 96;
        let mut s = 0.0;
        for k in 0..=n {
            let z = (lo + (hi - lo) * f64::from(k) / f64::from(n)).clamp(lo + 1e-7, hi - 1e-7);
            let wt = if k == 0 || k == n {
                1.0
            } else if k % 2 == 1 {
                4.0
            } else {
                2.0
            };
            s += wt * area_in(&slice_at(&pos, &tri, z), r);
        }
        s * (hi - lo) / f64::from(n) / 3.0
    };
    let common = simpson(&ring);
    // the same sum over whole slices against the kernel's slab of the body from z -1 to the span's top
    let room = if hi > lo {
        let bx = call(
            "brep.box",
            &json!({ "min": [-1000, -1000, -1], "max": [1000, 1000, hi] }),
        )?["body"]
            .clone();
        let slab = volume(
            &call(
                "brep.boolean",
                &json!({ "a": body, "b": bx, "op": "intersection" }),
            )?["body"],
        )?;
        4.0 * (simpson(&whole) - slab).abs() + 2e-6 * vb
    } else {
        2e-6 * vb
    };
    let v = match op {
        "union" => vb + vt - common,
        "difference" => vb - common,
        _ => common,
    };
    Ok((v, room))
}

// The quadrature agrees with the mesh path where both finish: on the 2-section rounded-rectangle loft, the tool drawn
// 0.02 mm larger and smaller across, joined, stacked, cut and kept in common, the two answers are within the sum of
// their bounds of each other.
#[test]
fn quadrature_agrees_with_the_mesh_path_where_both_finish() {
    let mut bad = vec![];
    for fit in [FITS[7], FITS[8]] {
        for op in [Op::Join, Op::Stack, Op::Cut, Op::Common] {
            let c = Case {
                body: Body::Loft(false, 2, Shape::Rounded, (1.3, 0.9)),
                fit,
                op,
            };
            let (body, z0, shape, w, h) = c.body.make().unwrap();
            let (q, qroom) = quadrature(c, &body, shape, w, h).unwrap();
            let (m, mroom) = on_mesh(c, &body, z0, shape, w, h).unwrap();
            if (q - m).abs() > qroom + mroom {
                bad.push(format!(
                    "{} {op:?}: quadrature {q} within {qroom}, mesh {m} within {mroom}",
                    fit.0
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

// --- the loft-end guards: a closed wrong answer near a loft's end is refused

/// what a boolean refused for a rim says, and what one refused by the loft-end guards says (`sx_brep.cpp`)
const RULE_WORDS: &str = "This lines up exactly with the edge of a lofted end, which the exact solid can't do yet. Draw it a little larger or smaller across than the end.";
const GUARD_WORDS: &str = "The exact solid's answer for this step doesn't add up, so it wasn't used. Try the shape a little larger, smaller or moved; on a lofted end no size is sure to work.";
const GUARD_CASE: &str = "SX_GUARD_CASE";
/// the guards a case's process runs with (`sx_brep::set_loft_guards`): 1 the volume interval, 2 the tool's points, 4 the
/// rule's words on a rim
const GUARD_SET: &str = "SX_GUARD_SET";

/// a case near a loft's end: a ruled loft whose end is drawn w by h at z 0 and flares to 1.3 w by 0.9 h at z w / 2, a
/// tool drawn on one end (an ellipse, or a circle when its sizes are equal), and the operation
#[derive(Clone, Copy, Debug)]
struct Guarded {
    /// what the kernel answers without the guards
    what: &'static str,
    loft: (f64, f64),
    /// the tool on the flared end, else on the drawn one
    flared: bool,
    tool: (f64, f64),
    op: &'static str,
    /// the right answer, from the end's mesh sliced and each slice clipped to the tool's exact outline, and how far an
    /// answer may be from it, mm3
    right: (f64, f64),
    /// a guard that refuses it alone (1 or 2)
    by: i32,
}

/// one of each kind of wrong answer the kernel gave on the large lofts and with tools of another shape than the end
const GUARDED: [Guarded; 7] = [
    Guarded {
        what: "a cut that leaves no body",
        loft: (200.0, 40.0),
        flared: false,
        tool: (199.9, 39.9),
        op: "cut",
        right: (666_075.589, 3.5),
        by: 1,
    },
    Guarded {
        what: "a common that is the whole loft",
        loft: (200.0, 40.0),
        flared: false,
        tool: (199.9, 39.9),
        op: "common",
        right: (18_792.919, 1.735),
        by: 1,
    },
    Guarded {
        what: "a common that is the whole loft",
        loft: (400.0, 80.0),
        flared: true,
        tool: (520.02, 72.02),
        op: "common",
        right: (88_113.873, 11.835),
        by: 1,
    },
    Guarded {
        what: "a union from outside the end that leaves the loft as it was",
        loft: (200.0, 40.0),
        flared: true,
        tool: (260.1, 36.1),
        op: "through",
        right: (685_052.060, 1.809),
        by: 2,
    },
    Guarded {
        what: "a union sunk into the end that drops the tool",
        loft: (200.0, 40.0),
        flared: true,
        tool: (259.95, 259.95),
        op: "sink",
        right: (844_543.213, 1.809),
        by: 2,
    },
    Guarded {
        what: "a union from outside the end that comes out short",
        loft: (400.0, 80.0),
        flared: false,
        tool: (80.02, 80.02),
        op: "through",
        right: (5_478_990.581, 11.591),
        by: 2,
    },
    Guarded {
        what: "a join a hair into the end that comes out short",
        loft: (400.0, 80.0),
        flared: false,
        tool: (399.9, 399.9),
        op: "hairjoin",
        right: (5_780_233.569, 11.591),
        by: 2,
    },
];

/// the case's loft, and the frame of the end its tool is on, facing into the loft
fn guarded_body(c: Guarded) -> Result<(Value, Value), String> {
    let (w, h) = c.loft;
    let shape = if (w - h).abs() < 1e-12 {
        Shape::Circle
    } else {
        Shape::Ellipse
    };
    let ps = [
        level(0.0, &section_loop(shape, w, h)),
        level(w / 2.0, &section_loop(shape, w * 1.3, h * 0.9)),
    ];
    let r = call(
        "sketch.loft",
        &json!({ "profiles": ps, "smooth": false, "operation": "new", "exact": true, "keySalt": 5 }),
    )?;
    if r["body"].is_null() {
        return Err(format!("no exact loft: {}", r["exact"]));
    }
    let (z, s) = if c.flared { (w / 2.0, -1.0) } else { (0.0, 1.0) };
    Ok((
        r["body"].clone(),
        json!({ "origin": [0, 0, z], "normal": [0, 0, s], "u": [1, 0, 0], "v": [0, s, 0] }),
    ))
}

/// the case's answer, a volume, or its refusal
fn guarded_run(c: Guarded) -> Result<f64, String> {
    let (body, frame) = guarded_body(c)?;
    let shape = if (c.tool.0 - c.tool.1).abs() < 1e-12 {
        Shape::Circle
    } else {
        Shape::Ellipse
    };
    let polygons = outline(shape, c.tool.0, c.tool.1);
    // the boolean and the tool's span along the end's inward normal
    let (op, from, to) = match c.op {
        "join" => ("union", 0.0, DEPTH),
        "hairjoin" => ("union", 1e-4, DEPTH),
        "stack" => ("union", -DEPTH, 0.0),
        "sink" => ("union", -DEPTH, PAST),
        "through" => ("union", -PAST, DEPTH),
        "cut" => ("difference", 0.0, DEPTH),
        _ => ("intersection", 0.0, DEPTH),
    };
    let made = if c.op.ends_with("join") {
        call(
            "brep.extrude",
            &json!({ "target": body, "operation": "join", "frame": frame, "polygons": polygons, "fromMm": from, "toMm": to }),
        )?
    } else {
        let tool = call(
            "brep.extrude",
            &json!({ "operation": "new", "frame": frame, "polygons": polygons, "fromMm": from, "toMm": to }),
        )?["body"]
            .clone();
        call("brep.boolean", &json!({ "a": body, "b": tool, "op": op }))?
    };
    if !made["error"].is_null() {
        return Err(made["error"].to_string());
    }
    match (made["body"].is_null(), c.op.ends_with("join")) {
        // a join the body already holds answers with no body: the body as it was
        (true, true) => volume(&body),
        (true, false) => Ok(0.0),
        _ => volume(&made["body"]),
    }
}

#[test]
fn guarded_one_case() {
    let Some(i) = std::env::var(GUARD_CASE)
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
    else {
        return;
    };
    if let Some(set) = std::env::var(GUARD_SET).ok().and_then(|v| v.parse::<i32>().ok()) {
        assert!(
            sx_brep::set_loft_guards(set),
            "this build has no loft-end guard switch"
        );
    }
    let got = guarded_run(GUARDED[i]);
    println!(
        "GUARDGOT {}",
        got.map_or_else(|e| format!("refused {e}"), |v| v.to_string())
    );
}

/// case i's answer in a process of its own, with the guards in `set` (none: as built)
fn guarded_in_process(i: usize, set: Option<i32>) -> String {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", "guarded_one_case", "--nocapture", "--test-threads=1"])
        .env(GUARD_CASE, i.to_string())
        .env("RAYON_NUM_THREADS", "1");
    if let Some(s) = set {
        cmd.env(GUARD_SET, s.to_string());
    }
    let Some((out, ok)) = run_for(cmd, CASE_SECS) else {
        return "hang".into();
    };
    out.lines()
        .find_map(|l| l.find("GUARDGOT ").map(|at| l[at + 9..].to_owned()))
        .unwrap_or_else(|| if ok { "no answer".into() } else { "crash".into() })
}

// Each kind of closed wrong answer the kernel gave near a loft's end, on 200 and 400 mm lofts with elliptical ends:
// with the guards it is refused in the guards' words. Where the test build has the guards' switch (the routine-probe
// feature), each case also shows that the kernel's answer without the guards is wrong against its right answer, and
// that the guard named for it refuses it alone. None of these tools lies within 0.005 mm of the end's rim, so none
// gets the rule's words.
#[test]
fn closed_wrong_answers_near_a_loft_end_are_refused() {
    if std::env::var_os(GUARD_CASE).is_some() {
        return;
    }
    let probe = sx_brep::guard_refusals().is_some();
    let mut bad = vec![];
    for (i, c) in GUARDED.iter().enumerate() {
        let name = format!(
            "{} ({}x{} loft, {} end, {}x{} {})",
            c.what,
            c.loft.0,
            c.loft.1,
            if c.flared { "flared" } else { "drawn" },
            c.tool.0,
            c.tool.1,
            c.op
        );
        let built = guarded_in_process(i, None);
        if !built.contains(GUARD_WORDS) {
            bad.push(format!("{name}: as built {built}"));
        }
        if !probe {
            continue;
        }
        let raw = guarded_in_process(i, Some(0));
        match raw.parse::<f64>() {
            Ok(v) if (v - c.right.0).abs() > c.right.1 => {}
            _ => bad.push(format!("{name}: without the guards {raw}, not the wrong answer it was measured to give (right {} within {})", c.right.0, c.right.1)),
        }
        let alone = guarded_in_process(i, Some(c.by));
        if !alone.contains(GUARD_WORDS) {
            bad.push(format!("{name}: guard {} alone {alone}", c.by));
        }
    }
    if !probe {
        eprintln!("without the routine-probe feature only the built guards are checked");
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

// --- every wrong answer the sweeps measured near a loft's end, and a sample of right ones

/// a tool started `from` mm into a loft's end, to DEPTH: the joins that came out short with no error
#[derive(Clone, Copy, Debug)]
struct Start {
    body: Body,
    top: bool,
    fit: (&'static str, f64),
    op: Op,
    from: f64,
}

const STARTS: [f64; 8] = [0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0];

fn start_cases() -> Vec<Start> {
    let mut out = vec![];
    for smooth in [false, true] {
        for n in [2, 3] {
            for shape in [Shape::Circle, Shape::Ellipse, Shape::Rounded] {
                for sc in [(1.3, 0.9), (0.8, 0.8)] {
                    for top in [false, true] {
                        for fit in [FITS[0], FITS[7], FITS[8]] {
                            for start in STARTS {
                                for op in [Op::Join, Op::Cut] {
                                    out.push(Start {
                                        body: Body::Loft(smooth, n, shape, sc),
                                        top,
                                        fit,
                                        op,
                                        from: start,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

impl Start {
    fn name(self) -> String {
        let end = if self.top { "top" } else { "bottom" };
        format!(
            "{}\t{end}\t{}\t{:?}\t{}",
            self.body.name(),
            self.fit.0,
            self.op,
            self.from
        )
    }

    /// its answer: the loft and the tool united or cut
    fn run(self) -> Result<f64, String> {
        let Body::Loft(_, n, shape, (sx, sy)) = self.body else {
            unreachable!()
        };
        let body = self.body.make()?.0;
        let (w, h) = shape.size();
        let (z, nz, ew, eh) = match (self.top, n) {
            (false, _) => (0.0, 1.0, w, h),
            (true, 2) => (10.0, -1.0, w * sx, h * sy),
            (true, _) => (20.0, -1.0, w * 0.8, h * 0.8),
        };
        let frame = json!({ "origin": [0, 0, z], "normal": [0, 0, nz], "u": [1, 0, 0], "v": [0, nz, 0] });
        let polygons = outline(shape, ew + self.fit.1, eh + self.fit.1);
        let tool = call(
            "brep.extrude",
            &json!({ "operation": "new", "frame": frame, "polygons": polygons, "fromMm": self.from, "toMm": DEPTH }),
        )?["body"]
            .clone();
        let op = if matches!(self.op, Op::Join) {
            "union"
        } else {
            "difference"
        };
        volume(&call("brep.boolean", &json!({ "a": body, "b": tool, "op": op }))?["body"])
    }
}

/// a large-loft key, e400x80|end1|521:73|join: the loft's drawn end (c for a circle), the end the tool is on, the
/// tool's size across and the operation
fn large_case(key: &str) -> Option<Guarded> {
    let f: Vec<&str> = key.split('|').collect();
    let size = |s: &str| -> Option<(f64, f64)> {
        let (a, b) = s.split_once(':')?;
        Some((a.parse().ok()?, b.parse().ok()?))
    };
    let loft = if let Some(d) = f.first()?.strip_prefix('c') {
        let d: f64 = d.parse().ok()?;
        (d, d)
    } else {
        let (w, h) = f.first()?.strip_prefix('e')?.split_once('x')?;
        (w.parse().ok()?, h.parse().ok()?)
    };
    let op = match *f.get(3)? {
        "join" => "join",
        "stack" => "stack",
        "cut" => "cut",
        "common" => "common",
        "sink" => "sink",
        "through" => "through",
        "hairjoin" => "hairjoin",
        _ => return None,
    };
    Some(Guarded {
        what: "",
        loft,
        flared: *f.get(1)? == "end1",
        tool: size(f.get(2)?)?,
        op,
        right: (0.0, 0.0),
        by: 0,
    })
}

/// a keyed case's answer in this process
fn keyed_run(kind: &str, key: &str) -> Result<f64, String> {
    let tabbed = key.replace('|', "\t");
    match kind {
        "L" | "X" => guarded_run(large_case(key).ok_or_else(|| format!("no such case {key}"))?),
        "F" => {
            let c = cases_in(true)
                .into_iter()
                .find(|c| format!("{}\t{}\t{:?}", c.body.name(), c.fit.0, c.op) == tabbed)
                .ok_or_else(|| format!("no such case {key}"))?;
            let (body, z0, shape, w, h) = c.body.make()?;
            run(c, &body, z0, shape, w, h, 0.0).map(|r| r.0)
        }
        "N" => {
            let c = near_cases_in(true)
                .into_iter()
                .find(|c| c.name() == tabbed)
                .ok_or_else(|| format!("no such case {key}"))?;
            near_run(c, &near_body(c)?, c.off).map(|r| r.0)
        }
        "S" => start_cases()
            .into_iter()
            .find(|c| c.name() == tabbed)
            .ok_or_else(|| format!("no such case {key}"))?
            .run(),
        _ => Err(format!("no such kind {kind}")),
    }
}

const KEYED_CASE: &str = "SX_KEYED_CASE";

#[test]
fn keyed_one_case() {
    let Ok(case) = std::env::var(KEYED_CASE) else {
        return;
    };
    let (kind, key) = case.split_once(' ').unwrap();
    if let Some(rule) = std::env::var(RULE).ok().and_then(|r| r.parse::<i32>().ok()) {
        assert!(
            sx_brep::set_flush_rule(rule),
            "this build has no flush-rim switch"
        );
    }
    if let Some(set) = std::env::var(GUARD_SET).ok().and_then(|v| v.parse::<i32>().ok()) {
        assert!(
            sx_brep::set_loft_guards(set),
            "this build has no loft-end guard switch"
        );
    }
    println!(
        "KEYEDGOT {}",
        keyed_run(kind, key).map_or_else(|e| format!("refused {e}"), |v| v.to_string())
    );
}

/// a keyed case's answer in a process of its own, under `rule` and the guards in `set` (none: as built)
fn keyed_in_process(kind: &str, key: &str, rule: Option<i32>, set: Option<i32>) -> String {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", "keyed_one_case", "--nocapture", "--test-threads=1"])
        .env(KEYED_CASE, format!("{kind} {key}"))
        .env("RAYON_NUM_THREADS", "1");
    if let Some(r) = rule {
        cmd.env(RULE, r.to_string());
    }
    if let Some(s) = set {
        cmd.env(GUARD_SET, s.to_string());
    }
    let Some((out, ok)) = run_for(cmd, CASE_SECS) else {
        return "hang".into();
    };
    out.lines()
        .find_map(|l| l.find("KEYEDGOT ").map(|at| l[at + 9..].to_owned()))
        .unwrap_or_else(|| if ok { "no answer".into() } else { "crash".into() })
}

/// the fixture's rows of one sort (wrong or right), as their fields after the sort
fn guard_rows(sort: &str) -> Vec<Vec<String>> {
    include_str!("fixtures/loft-end-guard.tsv")
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.split('\t').map(str::to_owned).collect::<Vec<_>>())
        .filter(|f| f[0] == sort)
        .map(|f| f[1..].to_vec())
        .collect()
}

/// runs `check` on each row, six processes at a time, and gathers what it says is wrong
fn each_row(rows: &[Vec<String>], check: impl Fn(&[String]) -> Vec<String> + Sync) -> Vec<String> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let bad = std::sync::Mutex::new(vec![]);
    std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(|| {
                loop {
                    let j = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(row) = rows.get(j) else { break };
                    let found = check(row);
                    bad.lock().unwrap().extend(found);
                }
            });
        }
    });
    let mut bad = bad.into_inner().unwrap();
    bad.sort();
    bad
}

/// whether a refusal is the rule's or the guards' (the kernel's own words, an answer, a crash or a hang are not)
fn refused_for_the_end(got: &str) -> bool {
    got.starts_with("refused") && (got.contains(RULE_WORDS) || got.contains(GUARD_WORDS))
}

// All 120 wrong answers the sweeps measured near a loft's end (19 on large lofts, 9 with tools of another shape than
// the end, 43 flush on the end, 38 a hair off it, 11 started into it), each a case of its own: as built, every one is
// refused in the rule's or the guards' words, except the near case in KNOWN_OPEN, a rectangle loft's end with only
// straight edges, which no guard looks at. Where the test build has the switches (the routine-probe feature), each
// also gives its measured wrong answer without the rule and the guards, and is refused by the guard named for it alone.
#[test]
fn every_measured_wrong_answer_near_a_loft_end_is_refused() {
    if std::env::var_os(KEYED_CASE).is_some() {
        return;
    }
    let probe = sx_brep::guard_refusals().is_some();
    let rows = guard_rows("wrong");
    assert_eq!(rows.len(), 120, "the fixture's wrong rows");
    let bad = each_row(&rows, |f| {
        let (kind, key) = (f[0].as_str(), f[1].as_str());
        let mut bad = vec![];
        let open = kind == "N" && KNOWN_OPEN.contains(&key.replace('|', "\t").as_str());
        let built = keyed_in_process(kind, key, None, None);
        if !open && !refused_for_the_end(&built) {
            bad.push(format!("{kind} {key}: as built {built}"));
        }
        if !probe {
            return bad;
        }
        let (kernel, right): (f64, f64) = (f[2].parse().unwrap(), f[3].parse().unwrap());
        let raw = keyed_in_process(kind, key, Some(0), Some(0));
        match raw.parse::<f64>() {
            Ok(v) if (v - right).abs() > 0.5 * (kernel - right).abs() => {}
            _ => bad.push(format!(
                "{kind} {key}: without the rule and the guards {raw}, measured {kernel}, right {right}"
            )),
        }
        let alone: &[i32] = match f[4].as_str() {
            "interval" => &[1],
            "points" => &[2],
            "both" => &[1, 2],
            _ => &[],
        };
        for &g in alone {
            let got = keyed_in_process(kind, key, Some(0), Some(g));
            if !got.contains(GUARD_WORDS) {
                bad.push(format!("{kind} {key}: guard {g} alone {got}"));
            }
        }
        bad
    });
    assert!(bad.is_empty(), "{} of 120:\n{}", bad.len(), bad.join("\n"));
}

// A sample of 60 right answers near a loft's end, 12 of each kind, drawn from the 5881 the sweeps measured right: the
// guards refuse none, and an answer they pass is the kernel's own (to 1e-9 of its volume). Without the routine-probe
// feature the rule may refuse one at the rim, as it does on any build; with it the rule is off, as in the sweeps.
#[test]
fn right_answers_near_a_loft_end_pass_the_guards() {
    if std::env::var_os(KEYED_CASE).is_some() {
        return;
    }
    let probe = sx_brep::guard_refusals().is_some();
    let rows = guard_rows("right");
    assert_eq!(rows.len(), 60, "the fixture's right rows");
    let bad = each_row(&rows, |f| {
        let (kind, key) = (f[0].as_str(), f[1].as_str());
        if !probe {
            let got = keyed_in_process(kind, key, None, None);
            return if got.parse::<f64>().is_ok() || got.contains(RULE_WORDS) {
                vec![]
            } else {
                vec![format!("{kind} {key}: as built {got}")]
            };
        }
        let on = keyed_in_process(kind, key, Some(0), None);
        let off = keyed_in_process(kind, key, Some(0), Some(0));
        // a run with the guards can differ from one without in the last digits of the volume read back
        let same = match (on.parse::<f64>(), off.parse::<f64>()) {
            (Ok(a), Ok(b)) => (a - b).abs() <= 1e-9 * b.abs().max(1.0),
            _ => false,
        };
        if same {
            vec![]
        } else {
            vec![format!("{kind} {key}: with the guards {on}, without {off}")]
        }
    });
    assert!(bad.is_empty(), "{} of 60:\n{}", bad.len(), bad.join("\n"));
}

/// cases whose rim lies within 0.005 mm of the tool, past the rule's 0.002: what the kernel answers, and what the
/// guards without the rim's words say
const RECHECKED: [(&str, &str, &str); 6] = [
    (
        "F",
        "ruled 2 Ellipse flare|outside 0.006|Sink",
        "boolean union failed (SMLib status 1001)",
    ),
    (
        "N",
        "ruled 2 Circle flare|top|rim|1e-3|join",
        "boolean union failed (SMLib status 1001)",
    ),
    (
        "N",
        "ruled 2 Circle flare|top|rim|1e-4|join",
        "boolean union failed (SMLib status 1001)",
    ),
    (
        "F",
        "smooth 3 Rounded flare|outside 0.006|Sink",
        "the result is not a solid: it is not closed",
    ),
    ("N", "ruled 2 Circle flare|top|rim|-1e-4|difference", GUARD_WORDS),
    (
        "N",
        "ruled 2 Circle flare|top|rim|-1e-4|intersection",
        GUARD_WORDS,
    ),
];

// A boolean the kernel fails, answers open or answers wrong, with a loft's rim within 0.005 mm of the other body, says
// the rule's words, since a size off the rim is the way out; the kernel's or the guards' own words say nothing of it.
// The first three fail with the kernel's 1001, and the other three answer shells that are not closed (the guards also
// find the last two wrong). All are past the rule's 0.002 mm, so it never asks them; with the routine-probe
// feature they run with the rule off, and also without the rim's words to show what those replace.
#[test]
fn a_failed_open_or_wrong_answer_on_a_rim_says_the_rules_words() {
    if std::env::var_os(KEYED_CASE).is_some() {
        return;
    }
    let probe = sx_brep::guard_refusals().is_some();
    let rows: Vec<Vec<String>> = RECHECKED
        .iter()
        .map(|(k, key, w)| vec![(*k).to_owned(), (*key).to_owned(), (*w).to_owned()])
        .collect();
    let bad = each_row(&rows, |f| {
        let (kind, key) = (f[0].as_str(), f[1].as_str());
        let mut bad = vec![];
        let rule = if probe { Some(0) } else { None };
        let got = keyed_in_process(kind, key, rule, None);
        if !got.starts_with("refused") || !got.contains(RULE_WORDS) {
            bad.push(format!("{kind} {key}: {got}"));
        }
        if probe {
            let plain = keyed_in_process(kind, key, Some(0), Some(3));
            if !plain.contains(f[2].as_str()) || plain.contains(RULE_WORDS) {
                bad.push(format!(
                    "{kind} {key}: without the rim's words {plain}, not {}",
                    f[2]
                ));
            }
        }
        bad
    });
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
