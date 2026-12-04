// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A cutter whose curved side runs flat along a face of the block it cuts before it bends away: lying on the block's
// floor from outside (the cutter only touches it there) and on its top from inside (a pocket open along it). The
// kernel fails such a difference or answers an open solid; each must come out as one closed solid that took what the
// cutter covers. Empty without the typed feature, and skipped in a build without the kernel.
#![cfg(feature = "typed")]
use serde_json::{Value, json};
use sx_brep::{Body, Path, Sheet, Tessellation, handover};

type P = [f64; 3];

/// where the cutter runs along x
const X0: f64 = 5.0;
const X1: f64 = 55.0;
/// how far a cutter lying on the block may be moved off it, mm, as `sx_brep.cpp` moves it
const MOVE_MM: f64 = 0.01;

fn at(x: f64, q: [f64; 2]) -> P {
    [x, q[0], q[1]]
}

/// a loop of the cutter's section, across y and z: a curve of cubic pieces, then straight lines back to its start
struct Section {
    curve: Vec<[[f64; 2]; 4]>,
    lines: Vec<[f64; 2]>,
}

impl Section {
    fn curve_at(&self, x: f64) -> Path {
        Path::Cubics(self.curve.iter().map(|c| c.map(|q| at(x, q))).collect())
    }

    /// the corners the straight lines run through, from the curve's end back to its start
    fn corners(&self) -> Vec<[f64; 2]> {
        let mut c = vec![self.curve.last().unwrap()[3]];
        c.extend(&self.lines);
        c.push(self.curve[0][0]);
        c
    }

    fn loop_at(&self, x: f64) -> Vec<Path> {
        let mut paths = vec![self.curve_at(x)];
        let c = self.corners();
        paths.extend(c.windows(2).map(|w| Path::Lines(vec![at(x, w[0]), at(x, w[1])])));
        paths
    }

    fn cutter(&self) -> Body {
        let mut sheets = vec![Sheet::Ruled(self.curve_at(X0), self.curve_at(X1))];
        let c = self.corners();
        for w in c.windows(2) {
            sheets.push(Sheet::Ruled(
                Path::Lines(vec![at(X0, w[0]), at(X0, w[1])]),
                Path::Lines(vec![at(X1, w[0]), at(X1, w[1])]),
            ));
        }
        sheets.push(Sheet::Flat(self.loop_at(X0)));
        sheets.push(Sheet::Flat(self.loop_at(X1)));
        Body::stitched(&sheets).expect("the cutter").0
    }

    /// the section's area, from the curve sampled finely and the lines
    fn area(&self) -> f64 {
        let mut pts = Vec::new();
        for c in &self.curve {
            for k in 0..2000 {
                let t = f64::from(k) / 2000.0;
                let s = 1.0 - t;
                let w = [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t];
                pts.push([0, 1].map(|i| (0..4).map(|j| w[j] * c[j][i]).sum::<f64>()));
            }
        }
        pts.extend(self.corners());
        let n = pts.len();
        (0..n)
            .map(|i| {
                let (a, b) = (pts[i], pts[(i + 1) % n]);
                a[0] * b[1] - b[0] * a[1]
            })
            .sum::<f64>()
            .abs()
            / 2.0
    }
}

/// straight from a to b as a cubic
fn straight(a: [f64; 2], b: [f64; 2]) -> [[f64; 2]; 4] {
    let p = |t: f64| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
    [a, p(1.0 / 3.0), p(2.0 / 3.0), b]
}

/// a quarter circle about c from a to b, as a cubic leaving a along `ta` and reaching b along `tb`
fn quarter(a: [f64; 2], b: [f64; 2], ta: [f64; 2], tb: [f64; 2]) -> [[f64; 2]; 4] {
    let r = ((a[0] - b[0]).abs()).max((a[1] - b[1]).abs());
    let k = 0.552_284_749_830_793_6 * r;
    [
        a,
        [a[0] + k * ta[0], a[1] + k * ta[1]],
        [b[0] - k * tb[0], b[1] - k * tb[1]],
        b,
    ]
}

fn call(op: &str, request: &Value) -> Result<Value, String> {
    sx_brep::call(op, &request.to_string()).map(|r| serde_json::from_str(&r).expect("JSON"))
}

/// how many separate pieces a body's mesh has
fn pieces(body: &Body) -> usize {
    fn top(up: &mut [usize], mut i: usize) -> usize {
        while up[i] != i {
            up[i] = up[up[i]];
            i = up[i];
        }
        i
    }
    let mesh = body.tessellate(&Tessellation::default()).expect("a mesh");
    let mut up: Vec<usize> = (0..mesh.positions.len()).collect();
    for t in &mesh.triangles {
        let a = top(&mut up, t[0] as usize);
        for &k in &t[1..] {
            let b = top(&mut up, k as usize);
            up[b] = a;
        }
    }
    let mut roots: Vec<usize> = mesh
        .triangles
        .iter()
        .map(|t| top(&mut up, t[0] as usize))
        .collect();
    roots.sort_unstable();
    roots.dedup();
    roots.len()
}

/// the block less the cutter, as one closed solid that lost `taken` mm3 give or take a move of the cutter
fn cut_clean(what: &str, section: &Section, taken: f64, contact_mm: f64) {
    let block = Body::cuboid([0.0, 0.0, 0.0], [60.0, 30.0, 20.0]).expect("the block");
    let cutter = section.cutter();
    let (a, b) = (
        handover::lend(&block).expect("lent"),
        handover::lend(&cutter).expect("lent"),
    );
    let reply = call(
        "boolean",
        &json!({ "op": "difference", "a": a.number(), "b": b.number() }),
    )
    .unwrap_or_else(|e| panic!("{what}: {e}"));
    drop((a, b));
    let made =
        handover::adopt(reply["body"].as_i64().expect("a body")).unwrap_or_else(|e| panic!("{what}: {e}"));
    assert_eq!(pieces(&made), 1, "{what}: one piece");
    let volume = made.volume().expect("volume");
    let want = 60.0 * 30.0 * 20.0 - taken;
    // moving the cutter shifts its faces that lie along the block by at most the move, over their width and length
    let slack = MOVE_MM * contact_mm * (X1 - X0) + 1e-3;
    assert!(
        (volume - want).abs() <= slack,
        "{what}: {volume} mm3, want {want} within {slack}"
    );
}

#[test]
fn a_cutter_lying_along_the_floor_it_cuts_leaves_one_closed_solid() {
    if !sx_brep::KERNEL {
        return;
    }
    // along the floor from y 6 to 20, then a quarter circle up to the back wall at y 30, z 10; below and behind
    let section = Section {
        curve: vec![
            straight([6.0, 0.0], [20.0, 0.0]),
            quarter([20.0, 0.0], [30.0, 10.0], [1.0, 0.0], [0.0, 1.0]),
        ],
        lines: vec![[60.0, 10.0], [60.0, -30.0], [6.0, -30.0]],
    };
    // in the block it covers only the corner outside the quarter circle
    let corner = Section {
        curve: vec![quarter([20.0, 0.0], [30.0, 10.0], [1.0, 0.0], [0.0, 1.0])],
        lines: vec![[30.0, 0.0]],
    };
    cut_clean("on the floor", &section, corner.area() * (X1 - X0), 14.0 + 20.0);
}

#[test]
fn a_pocket_lying_along_the_top_from_inside_leaves_one_closed_solid() {
    if !sx_brep::KERNEL {
        return;
    }
    // along the top from y 6 to 20, then a quarter circle down to y 30, z 10, and back under it
    let section = Section {
        curve: vec![
            straight([6.0, 20.0], [20.0, 20.0]),
            quarter([20.0, 20.0], [30.0, 10.0], [1.0, 0.0], [0.0, -1.0]),
        ],
        lines: vec![[30.0, 5.0], [6.0, 5.0]],
    };
    let area = section.area();
    cut_clean("in from the top", &section, area * (X1 - X0), 14.0);
}
