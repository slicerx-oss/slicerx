// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// CAD batch 1 tooltip loops: the Model tools that make a solid from finished sketches (loft, sweep, revolve) and the
// feature pattern's kinds. Hand actions show the pointer where to act; the first press lands at 0.5 s. Same stage,
// look and 3.5 s cycle as batch 2.
import { box, cyl, disc, hud, iso, kf, LOOP, pointer, r1, rowFrames, run, S, when } from './stage.mjs'
import { A1, join, op, rel, st, T3 } from './kit.mjs'

const EASE = 'animation-timing-function:cubic-bezier(.65,0,.35,1)'
const px = (dx, dy) => `translate:${r1(dx)}px ${r1(dy)}px`
/** A sketch's line as the other sketch loops draw it, in both themes: the accent at 2 px. */
const sketchLine = (d) => `<path class="s-n"${st(A1, 2)} d="${d}"/>`
/** The same line once picked: heavier, with the pick glow (and a tint inside when `fill`). */
const picked = (cls, d, fill = true) => `<path class="${cls} s-a ${fill ? 's-af' : 's-n'}" style="stroke:var(${A1});stroke-width:2.6;filter:url(#sxs-glow)" d="${d}"/>`
/** A sketch's points as the other sketch loops mark them, small white squares, each at a stage point [x, y]. */
const nodes = (id, ps) => `<g class="${id}-n s-a"><defs><rect id="${id}-n" x="-1.6" y="-1.6" width="3.2" height="3.2" style="fill:#fff;stroke:var(--stage-ol,#1a1b24);stroke-width:.8"/></defs>${ps.map(([x, y]) => `<use href="#${id}-n" x="${r1(x)}" y="${r1(y)}"/>`).join('')}</g>`
/** The points step aside as the solid forms over [a, a + 0.2], and come back as the loop ends. */
const nodesOff = (id, a) => run(`${id}-n`) + kf(`${id}-n`, [[a, op(1)], [a + 0.2, op(0)], [3.3, op(0)], [3.45, op(1)]])
const dashed = (d, c = T3) => `<path class="s-n" style="stroke:var(${c});stroke-width:1.2;stroke-dasharray:3 2.5" d="${d}"/>`

/** The 2D convex hull of stage points (monotone chain), counterclockwise. */
function hull(ps) {
  const p = [...ps].sort((a, b) => a[0] - b[0] || a[1] - b[1])
  const cross = (o, a, b) => (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
  const half = (list) => {
    const h = []
    for (const q of list) {
      while (h.length >= 2 && cross(h[h.length - 2], h[h.length - 1], q) <= 0) h.pop()
      h.push(q)
    }
    h.pop()
    return h
  }
  return [...half(p), ...half([...p].reverse())]
}

// ---------- loft: a square sketch on the plate and a circle sketch above it, picked in order, then lofted ----------
export function loft() {
  // the two profiles, in mm: a 16 mm square on the plate and a 7 mm radius circle 14 mm above it, on one axis
  const C = 10, H = 14, R = 7, SQ = [[2, 2, 0], [18, 2, 0], [18, 18, 0], [2, 18, 0]]
  const top = disc(C, C, H, R)
  const ring = `M${r1(top.cx - top.rx)} ${top.cy}a${top.rx} ${top.ry} 0 1 0 ${r1(2 * top.rx)} 0a${top.rx} ${top.ry} 0 1 0 ${r1(-2 * top.rx)} 0z`
  const square = rel(SQ)
  // the top sketch's plane, dashed, so the circle reads as lying on a plane above the plate
  const plane = dashed(rel([[C - 11, C - 11, H], [C + 11, C - 11, H], [C + 11, C + 11, H], [C - 11, C + 11, H]]))
  // the lofted body: the outline of the square's corners and the circle, filled like a turned surface, with the
  // rulings from each visible corner to the circle at the same angle so the square-to-round change reads
  const ell = Array.from({ length: 72 }, (_, k) => iso(C + R * Math.cos((k / 72) * 2 * Math.PI), C + R * Math.sin((k / 72) * 2 * Math.PI), H))
  const sil = hull([...SQ.map((p) => iso(...p)), ...ell])
  const silD = `M${sil.map((q) => join(q)).join('L')}Z`
  const rulings = [[18, 2], [18, 18], [2, 18]].map(([x, y]) => {
    const a = Math.atan2(y - C, x - C)
    return rel([[x, y, 0], [C + R * Math.cos(a), C + R * Math.sin(a), H]], false)
  }).join('')
  const front = rel([[18, 2, 0], [18, 18, 0], [2, 18, 0]], false)
  const body3d = `<path class="s-cya s-aol" d="${silD}"/><path class="s-n" style="stroke:var(--stage-aol);stroke-width:1;opacity:.55" d="${rulings}"/><path class="s-n s-aol" d="${front}"/><path class="s-g1 s-aol" d="${ring}"/>`
  // the body grows from the square up to the circle: a SMIL clip whose top edge rises (a still, whole copy under
  // reduced motion)
  const [, yTop] = iso(C, C, H)
  const y0 = r1(yTop - top.ry - 4), y1 = r1(iso(18, 18, 0)[1] + 4)
  const grow = (a, b) => {
    const kt = [0, a, b, 1].map((t) => Math.round(t * 1000) / 1000).join(';')
    const ys = [y1, y1, y0, y0].join(';'), hs = [0, 0, y1 - y0, y1 - y0].map(r1).join(';')
    return `<clipPath id="lo-c"><rect x="40" width="170" y="${y1}" height="0"><animate attributeName="y" dur="3.5s" repeatCount="indefinite" keyTimes="${kt}" values="${ys}" calcMode="spline" keySplines="0 0 1 1;.65 0 .35 1;0 0 1 1"/><animate attributeName="height" dur="3.5s" repeatCount="indefinite" keyTimes="${kt}" values="${hs}" calcMode="spline" keySplines="0 0 1 1;.65 0 .35 1;0 0 1 1"/></rect></clipPath>`
  }
  const T = { click1: 0.5, move: [0.6, 0.95], click2: 1.0, grow: [1.08, 1.55], out: 3.2 }
  const solid = `${grow(T.grow[0] / 3.5, T.grow[1] / 3.5)}<g class="lo-v s-a"><g class="s-smil" clip-path="url(#lo-c)">${body3d}</g><g class="s-still">${body3d}</g></g>`

  // the pointer: on the square's front right edge, then to the circle's near rim
  const p1 = iso(18, 10, 0), p2 = iso(C + R * Math.SQRT1_2, C + R * Math.SQRT1_2, H)
  const d = [p2[0] - p1[0], p2[1] - p1[1]]
  // the pick order tags beside each profile
  const tag = (cls, x, y, n) => `<g class="${cls} s-a"><rect class="sxs-pill" x="${r1(x - 8)}" y="${r1(y - 8)}" width="16" height="16" rx="8" style="stroke:var(${A1})"/><text x="${r1(x - 3)}" y="${r1(y + 3.7)}" class="s-add">${n}</text></g>`
  const [sx, sy] = iso(2, 18, 0), ex = r1(top.cx - top.rx), ey = top.cy
  const pop = (name, a) => run(name) + kf(name, [[a, `${op(0)};scale:.3`], [a + 0.18, `${op(1)};scale:1`], [T.out, op(1)], [T.out + 0.2, op(0)]])
  const lit = (name, a) => run(name) + kf(name, [[a, op(0)], [a + 0.08, op(1)], [T.out, op(1)], [T.out + 0.2, op(0)]])
  const css = [
    '.sxs .lo-t1,.sxs .lo-t2{transform-box:fill-box;transform-origin:center}',
    lit('lo-a', T.click1), lit('lo-b', T.click2), pop('lo-t1', T.click1 + 0.02), pop('lo-t2', T.click2 + 0.02),
    run('lo-v') + kf('lo-v', [[0, op(1)], [T.out, op(1)], [T.out + 0.2, op(0)]]),
    run('lo-p') + kf('lo-p', [[0, `translate:0 0;${op(0)}`], [0.15, `translate:0 0;${op(1)}`], [T.move[0], `translate:0 0;${EASE}`], [T.move[1], px(...d)], [T.grow[0], `${px(...d)};${EASE}`], [T.grow[1], px(d[0] + 62, d[1] + 14)], [3.05, `${px(d[0] + 62, d[1] + 14)};${op(1)};${EASE}`], [3.4, `translate:0 0;${op(0)}`]]),
    nodesOff('lo', T.grow[0]),
    `.sxs .lo-r{animation-delay:${r1((T.click2 - 0.5) * 100) / 100}s}`,
    '.sxs .lo-h{animation-name:lo-h;animation-timing-function:steps(1,end)}' + rowFrames('lo-h', [[0, 0], [T.click2, 1], [3.3, 0]]),
  ].join('')
  // the readout pill beside the circle: how many profiles are picked, as the Loft panel counts them
  const hx = r1(top.cx + top.rx + 14), hy = r1(top.cy - 20)
  const hudG = `<g class="s-hud s-a"><use href="#sxs-hud-lo" x="${hx}" y="${hy}"/><clipPath id="lo-hw"><rect x="${r1(hx + 6)}" y="${r1(hy - 8)}" width="68" height="16"/></clipPath><g clip-path="url(#lo-hw)"><g class="lo-h s-a"><use href="#sxs-rows-lo" x="${hx}" y="${hy}"/></g></g></g>`
  const body = [
    // the square on the plate, then lit when picked; the sketches' points sit under the solid, so it covers them
    `${sketchLine(square)}${picked('lo-a', square)}${nodes('lo', [...SQ.map((p) => iso(...p)), iso(C, C, H)])}`,
    plane,
    solid,
    // the circle above, drawn over the body so its rim stays a clear line
    `${sketchLine(ring)}${picked('lo-b', ring)}`,
    tag('lo-t1', r1(sx - 14), r1(sy - 2), 1), tag('lo-t2', r1(ex - 14), ey, 2),
    `<g class="lo-p s-a">${pointer(r1(p1[0]), r1(p1[1]))}<circle class="sxs-rip lo-r s-a" cx="${r1(p1[0])}" cy="${r1(p1[1])}" r="9"/></g>`,
    hudG,
  ].join('')
  return { id: 'lo', about: 'Loft: a square sketch on the plate and a circle sketch above it, picked in that order, then a solid runs from one to the other.', css, body, badge: { add: T.grow[0] }, readout: { rows: ['1 profile', '2 profiles'], w: 80 } }
}

/** A SMIL path morph over the loop from [seconds, d] pairs, held at both ends (no still copy: the caller adds one). */
function morphAnim(frames) {
  const s = [...frames]
  if (s[0][0] > 0) s.unshift([0, s[0][1]])
  if (s[s.length - 1][0] < LOOP) s.push([LOOP, s[s.length - 1][1]])
  return `<animate attributeName="d" dur="${LOOP}s" repeatCount="indefinite" keyTimes="${s.map(([t]) => Math.round((t / LOOP) * 1000) / 1000).join(';')}" values="${s.map(([, d]) => d).join(';')}"/>`
}

// ---------- sweep: a round profile picked, then a path sketch, and a tube runs along the path ----------
export function sweep() {
  // the path, in mm at the tube's middle height: back from the profile, round a half turn, and forward again
  const R = 3.2, Z = R, X0 = 1, X1 = 21, Y0 = 8, Y1 = 20, P = [[X0, Y1, Z]]
  for (let k = 0; k <= 14; k++) {
    const a = Math.PI - (k / 14) * Math.PI
    P.push([(X0 + X1) / 2 + ((X1 - X0) / 2) * Math.cos(a), Y0 - ((X1 - X0) / 2) * Math.sin(a), Z])
  }
  P.push([X1, Y1, Z])
  const d = rel(P, false)
  // the profile: a circle across the path's start, in the plane square to it
  const ring = (cx, cy) => rel(Array.from({ length: 24 }, (_, k) => [cx + R * Math.cos((k / 24) * 2 * Math.PI), cy, Z + R * Math.sin((k / 24) * 2 * Math.PI)]))
  const w = r1(2 * R * S)
  const T = { click1: 0.5, move: [0.6, 0.95], click2: 1.0, grow: [1.05, 1.5], out: 3.2 }
  // the tube is three strokes along the path, drawn in together: the outline, the body and a light band over its top
  const tube = (cls, extra) => `<path class="sw-t s-a s-n" pathLength="100" style="stroke-dasharray:100;${extra}" d="${d}"/>`
  const body3d = tube('', `stroke:var(--stage-aol);stroke-width:${r1(w + 2.8)}`) + tube('', `stroke:var(--stage-a2);stroke-width:${w}`)
    + `<g transform="translate(0 ${r1(-R * S * 0.35)})">${tube('', `stroke:var(--stage-a1);stroke-width:${r1(w * 0.42)}`)}</g>`
  // the two ends' faces, solid once the tube runs from them
  const face = (cls, x) => `<path class="${cls} s-a s-g1 s-aol" d="${ring(x, Y1)}"/>`
  const [p1x, p1y] = iso(X0 + R, Y1, Z - R * 0.3), mid = iso(X1, 14, Z)
  const dp = [mid[0] - p1x, mid[1] - p1y]
  const lit = (name, a) => run(name) + kf(name, [[a, op(0)], [a + 0.08, op(1)], [T.out, op(1)], [T.out + 0.2, op(0)]])
  const css = [
    lit('sw-a', T.click1), lit('sw-b', T.click2),
    run('sw-t') + kf('sw-t', [[T.grow[0], `stroke-dashoffset:100;${op(0)};${EASE}`], [T.grow[0] + 0.01, `stroke-dashoffset:100;${op(1)};${EASE}`], [T.grow[1], 'stroke-dashoffset:0'], [T.out, op(1)], [T.out + 0.2, op(0)]]),
    run('sw-e') + kf('sw-e', [[T.grow[1] - 0.04, op(0)], [T.grow[1] + 0.04, op(1)], [T.out, op(1)], [T.out + 0.2, op(0)]]),
    run('sw-s') + kf('sw-s', [[T.grow[0], op(0)], [T.grow[0] + 0.08, op(1)], [T.out, op(1)], [T.out + 0.2, op(0)]]),
    run('sw-p') + kf('sw-p', [[0, `translate:0 0;${op(0)}`], [0.15, `translate:0 0;${op(1)}`], [T.move[0], `translate:0 0;${EASE}`], [T.move[1], px(...dp)], [T.grow[0], `${px(...dp)};${EASE}`], [T.grow[1], px(dp[0] + 36, dp[1] + 10)], [3.05, `${px(dp[0] + 36, dp[1] + 10)};${op(1)};${EASE}`], [3.4, `translate:0 0;${op(0)}`]]),
    nodesOff('sw', T.grow[0]),
    `.sxs .sw-r{animation-delay:${r1((T.click2 - 0.5) * 100) / 100}s}`,
    '.sxs .sw-h{animation-name:sw-h;animation-timing-function:steps(1,end)}' + rowFrames('sw-h', [[0, 0], [T.click2, 1], [3.3, 0]]),
  ].join('')
  const body = [
    // the path sketch, then the tube over it, then the profile at its start (its face is the tube's end)
    `${sketchLine(d)}${picked('sw-b', d, false)}${nodes('sw', [iso(...P[0]), iso(...P[P.length - 1])])}`,
    body3d, face('sw-e', X1),
    `${sketchLine(ring(X0, Y1))}${picked('sw-a', ring(X0, Y1))}`, face('sw-s', X0),
    `<g class="sw-p s-a">${pointer(r1(p1x), r1(p1y))}<circle class="sxs-rip sw-r s-a" cx="${r1(p1x)}" cy="${r1(p1y)}" r="9"/></g>`,
    hud('sw', 176, 34, { w: 112 }, 'sw-h'),
  ].join('')
  return { id: 'sw', about: 'Sweep: a round profile sketch picked, then a U-shaped path sketch, and a tube runs along the path from the profile.', css, body, badge: { add: T.grow[0] }, readout: { rows: ['Profile picked', 'Profile and path'], w: 112 } }
}

// ---------- revolve: a stepped profile on a plane, its straight edge picked as the axis, turned a full turn ----------
export function revolve() {
  // the profile in (radius, height) mm: a wide base and a narrower post on one side of the axis
  const PROF = [[0, 0], [9, 0], [9, 4], [4.5, 4], [4.5, 12], [0, 12]]
  const C = 8, [ax, ay] = iso(C, C, 0)
  // a point of the profile turned to screen angle u (0 is its start, square to the view; u grows clockwise from above)
  const rx = (r) => r * S * Math.SQRT2 * Math.cos(Math.PI / 6), ry = (r) => (r * S * Math.SQRT2) / 2
  const at = (r, z, u) => [ax + rx(r) * Math.cos(u), ay - z * S + ry(r) * Math.sin(u)]
  const capD = (u) => {
    const q = PROF.map(([r, z]) => at(r, z, u))
    return `M${join(q[0])}l${join(q.slice(1).flatMap((p, i) => [p[0] - q[i][0], p[1] - q[i][1]]))}z`
  }
  const deg = (a) => (a * Math.PI) / 180
  // the turn eases over [t0, t1]; u(t) is the angle reached
  const T = { click: 0.5, turn: [0.6, 1.5], out: 3.2 }
  const tAt = (a) => when(a / 360, ...T.turn)
  // the solid in 45 degree sectors: the sides of the front half, the base's top ring and the post's top, each sector
  // filling in as the profile passes it
  const pt = (r, z, a) => join(at(r, z, deg(a)))
  const arc = (r, a, b, z, back = false) => `A${r1(rx(r))} ${r1(ry(r))} 0 0 ${back ? 0 : 1} ${pt(r, z, back ? a : b)}`
  const side = (r, z0, z1, a, b) => `M${pt(r, z1, a)}${arc(r, a, b, z1)}L${pt(r, z0, b)}${arc(r, a, b, z0, true)}Z`
  const ringTop = (r0, r1_, z, a, b) => `M${pt(r1_, z, a)}${arc(r1_, a, b, z)}L${pt(r0, z, b)}${arc(r0, a, b, z, true)}Z`
  const discTop = (r, z, a, b) => `M${pt(0, z, a)}L${pt(r, z, a)}${arc(r, a, b, z)}Z`
  const SEC = Array.from({ length: 8 }, (_, k) => [k * 45, k * 45 + 45])
  // the side's shading runs across the whole cylinder, not each sector, so the sectors join without a seam
  const stops = '<stop offset="0" style="stop-color:var(--stage-a2)"/><stop offset=".28" style="stop-color:var(--stage-a1)"/><stop offset=".7" style="stop-color:var(--stage-a2)"/><stop offset="1" style="stop-color:var(--stage-a3)"/>'
  const grad = (id, r, inner) => `<linearGradient id="${id}" gradientUnits="userSpaceOnUse" x1="${r1(ax - rx(r))}" x2="${r1(ax + rx(r))}"${inner ? ` href="#${inner}"/>` : `>${stops}</linearGradient>`}`
  const piece = (k, d, look) => `<path class="rv-${k} rv-s${look} s-a" d="${d}"/>`
  const front = SEC.slice(0, 4)
  // the back sectors' two tops never meet the post's sides on screen, so each pair is one shape
  const solid = [
    front.map(([a, b], k) => piece(k, side(9, 0, 4, a, b), 'b')).join(''),
    SEC.map(([a, b], k) => piece(k, ringTop(4.5, 9, 4, a, b) + (k > 3 ? discTop(4.5, 12, a, b) : ''), 't')).join(''),
    '<use href="#rv-cap" class="rv-m s-a"/>',
    front.map(([a, b], k) => piece(k, side(4.5, 4, 12, a, b), 'p')).join(''),
    front.map(([a, b], k) => piece(k, discTop(4.5, 12, a, b), 't')).join(''),
  ].join('')
  // the finished solid's outline, once the turn is done
  const e = (r, z) => { const [x, y] = at(0, z, 0); return { cx: r1(x), cy: r1(y), rx: r1(rx(r)), ry: r1(ry(r)) } }
  const full = (o) => `M${r1(o.cx - o.rx)} ${o.cy}a${o.rx} ${o.ry} 0 1 0 ${r1(2 * o.rx)} 0a${o.rx} ${o.ry} 0 1 0 ${r1(-2 * o.rx)} 0`
  const lower = (o, o2) => `M${r1(o.cx - o.rx)} ${o.cy}V${o2.cy}a${o2.rx} ${o2.ry} 0 0 0 ${r1(2 * o2.rx)} 0V${o.cy}`
  const b0 = e(9, 0), b4 = e(9, 4), p4 = e(4.5, 4), p12 = e(4.5, 12)
  const outline = `<path class="rv-o s-a s-n s-aol" d="${lower(b4, b0)}${full(b4)}${lower(p12, p4)}${full(p12)}"/>`
  // the moving face: one shape, shown over the solid while it faces the view, under the post while it comes back
  // round, and hidden while its back is turned
  const frames = Array.from({ length: 19 }, (_, i) => [tAt(i * 20), capD(deg(i * 20))])
  const cap = `<defs>${grad('rv-g9', 9)}${grad('rv-g4', 4.5, 'rv-g9')}<path id="rv-cap" style="fill:var(--stage-a1);fill-opacity:.35;stroke:var(--stage-a1);stroke-width:2" d="${capD(0)}">${morphAnim(frames)}</path></defs>`
  // the sketch: the profile and its plane, square to the view, with the axis along the profile's straight edge
  const plane = dashed(`M${pt(-3, -1, 0)}L${pt(12, -1, 0)}L${pt(12, 15, 0)}L${pt(-3, 15, 0)}Z`)
  const axis = `M${pt(0, -2.5, 0)}L${pt(0, 15.5, 0)}`
  const [px0, py0] = at(0, 8, 0)
  const fadeIn = (name, a, b) => run(name) + kf(name, [[a, op(0)], [b, op(1)], [T.out, op(1)], [T.out + 0.2, op(0)]])
  const css = [
    '.sxs .rv-sb{fill:url(#rv-g9);stroke:url(#rv-g9)}.sxs .rv-sp{fill:url(#rv-g4);stroke:url(#rv-g4)}.sxs .rv-st{fill:var(--stage-a1);stroke:var(--stage-a1)}.sxs .rv-sb,.sxs .rv-sp,.sxs .rv-st{stroke-width:.6}',
    ...SEC.map(([a, b], k) => fadeIn(`rv-${k}`, tAt(a), tAt(b))),
    // over the solid for the first quarter turn, under the post for the last, hidden between
    run('rv-c') + kf('rv-c', [[0, op(0)], [T.click, op(0)], [T.click + 0.08, op(1)], [tAt(90), op(1)], [tAt(90) + 0.01, op(0)]]) + '.sxs .rv-c,.sxs .rv-m{animation-timing-function:steps(1,end)}',
    run('rv-m') + kf('rv-m', [[0, op(0)], [tAt(270), op(0)], [tAt(270) + 0.01, op(1)], [T.turn[1] + 0.02, op(1)], [T.turn[1] + 0.03, op(0)]]),
    run('rv-g') + kf('rv-g', [[0, op(1)], [T.turn[0], op(1)], [T.turn[0] + 0.25, op(0)], [LOOP - 0.25, op(0)], [LOOP, op(1)]]),
    run('rv-a') + kf('rv-a', [[T.click, op(0)], [T.click + 0.08, op(1)], [T.turn[1], op(1)], [T.turn[1] + 0.2, op(0)]]),
    fadeIn('rv-o', T.turn[1] - 0.05, T.turn[1] + 0.1),
    run('rv-p') + kf('rv-p', [[0, `translate:0 0;${op(0)}`], [0.15, `translate:0 0;${op(1)}`], [T.turn[0], `translate:0 0;${EASE}`], [T.turn[1] - 0.3, px(70, 18)], [3.05, `${px(70, 18)};${op(1)};${EASE}`], [3.4, `translate:0 0;${op(0)}`]]),
  ].join('')
  const body = [
    cap,
    `<g class="rv-g s-a">${plane}${sketchLine(capD(0))}${nodes('rv', PROF.map(([r, z]) => at(r, z, 0)))}</g>`,
    // the axis, under the solid: it shows above and below it while the profile turns
    `<path class="rv-a s-a s-n" style="stroke:var(${A1});stroke-width:1.6;stroke-dasharray:4 3" d="${axis}"/>`,
    solid,
    '<use href="#rv-cap" class="rv-c s-a"/>',
    outline,
    `<g class="rv-p s-a">${pointer(r1(px0 + 1), r1(py0))}</g>`,
  ].join('')
  return { id: 'rv', about: 'Revolve: a stepped profile sketch on a plane, its straight edge picked as the axis, turned a full turn into a solid.', css, body, badge: { add: T.turn[0] } }
}

// ---------- feature pattern: a post on a plate copied in a line, a grid or a circle ----------
function patternLoop(kind) {
  const id = { line: 'pl', grid: 'pg', circle: 'pc' }[kind]
  const SLAB = [[0, 0, 0], [28, 18, 3]], Z0 = SLAB[1][2], H = 3.5, R = 1.5, CR = 6.5, CX = 14, CY = 9
  const at = {
    line: [[4, 9], [14, 9], [24, 9]],
    grid: [[4, 5], [14, 5], [24, 5], [4, 13], [14, 13], [24, 13]],
    circle: Array.from({ length: 6 }, (_, k) => [CX + CR * Math.cos(Math.PI + (k * Math.PI) / 3), CY + CR * Math.sin(Math.PI + (k * Math.PI) / 3)]),
  }[kind]
  // the first is the feature, the rest its copies, popping in one after another; drawn back to front
  const T = { pop: [0.55, 1.4], out: 3.2 }
  const n = at.length - 1
  const css = [`.sxs .${id}-c{transform-box:fill-box;transform-origin:50% 100%}`]
  const posts = at.map(([x, y], i) => ({ x, y, i })).sort((a, b) => a.x + a.y - (b.x + b.y)).map(({ x, y, i }) => {
    if (i === 0) return cyl(x, y, Z0, Z0 + H, R)
    const t = T.pop[0] + ((i - 1) / n) * (T.pop[1] - T.pop[0])
    css.push(run(`${id}-${i}`) + kf(`${id}-${i}`, [[t, `${op(0)};scale:.3`], [t + 0.12, `${op(1)};scale:1.12`], [t + 0.24, 'scale:1'], [T.out, op(1)], [T.out + 0.2, op(0)]]))
    return `<g class="${id}-c ${id}-${i} s-a">${cyl(x, y, Z0, Z0 + H, R, true)}</g>`
  }).join('')
  // a guide on the plate's top: the line the copies run along, or the circle round its center
  const guide = kind === 'line' ? rel([[2, CY, Z0], [26, CY, Z0]], false) : kind === 'circle' ? rel(Array.from({ length: 36 }, (_, k) => [CX + CR * Math.cos((k / 36) * 2 * Math.PI), CY + CR * Math.sin((k / 36) * 2 * Math.PI), Z0])) : ''
  const [gx, gy] = iso(CX, CY, Z0)
  if (guide) css.push(run(`${id}-g`) + kf(`${id}-g`, [[0.15, op(0)], [0.45, op(1)], [T.out, op(1)], [T.out + 0.2, op(0)]]))
  // the guide lies on the plate's light top, so it takes the deeper accent to show in both themes
  const guideSvg = guide ? `<g class="${id}-g s-a"><path class="s-n" style="stroke:var(--stage-a2);stroke-width:1.4;stroke-dasharray:3 2.5" d="${guide}"/>${kind === 'circle' ? `<circle cx="${gx}" cy="${gy}" r="1.6" style="fill:var(--stage-a2)"/>` : ''}</g>` : ''
  const body = `${box(...SLAB)}${guideSvg}${posts}`
  const about = { line: 'a row of three', grid: 'a grid of three columns and two rows', circle: 'a circle of six round the middle of the plate' }[kind]
  return { id, about: `Pattern, ${kind}: a post on a plate copied into ${about}.`, css: css.join(''), body, badge: { add: T.pop[0] } }
}
export const patternLine = () => patternLoop('line')
export const patternGrid = () => patternLoop('grid')
export const patternCircle = () => patternLoop('circle')

export const LOOPS = { loft, sweep, revolve, 'pattern-line': patternLine, 'pattern-grid': patternGrid, 'pattern-circle': patternCircle }
