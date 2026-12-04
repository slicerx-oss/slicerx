# CAD engine

SlicerX is a slicer, and its modeling tools cover what people need to make or fix a part for printing: free sketching with extrude and revolve, push and pull on a face, dimensions that stay on the model, fillet and chamfer, an editable CAD history and STEP import. The engine is mesh-first: every body is a closed triangle mesh, and there is no B-rep kernel. Sketches have no constraint solver; positions and sizes are typed.

## 1. Tools

| Tool | What it does | Engine |
| --- | --- | --- |
| Booleans | Union, difference and intersection of any closed meshes | `boolean.rs` on manifold-rust |
| Arrays | Linear, grid and circular copies as plate instances, or merged into one mesh | `array.rs`, `xform.rs` |
| Measure | Pick a point, edge, hole rim, face, cylinder or surface; read distance, angle, radius, diameter, length or area | `measure.rs` |
| Face shape tool | Pick the bed or a flat face, place a rectangle, circle, slot, polygon or text with typed dimensions, extrude it as a new body, joined, or cut; repeat it in a line, a grid or round a circle as one step (the sketch's extrude too) | `face.rs` |
| Text | TrueType and OpenType text with kerning, as a solid or as a face shape | `outline.rs` |
| Automatic import | Repair every import, suggest a unit with an undo toast, split loose bodies | `import/auto.rs` |
| Fit check | Warn where print-in-place parts come closer than the printer can keep apart | `fit.rs` |
| Free sketch | Lines, arcs and circles with typed sizes on the bed or a face, checked for closure and crossings, with corner fillets and chamfers; extruded or revolved as a new body, joined or cut | `sketch.rs`, `sketch_corner.rs`, `face.rs` |
| Push and pull | Move a flat face along its normal, adding or cutting material | `push.rs` |
| Kept dimensions | Dimensions anchored to the model that follow later edits | `dimension.rs` |
| Fillet and chamfer | Round or bevel straight edges on a flat face, with sphere corners and edges along a round as one mitered tool, and the round edge where a flat face meets a cylinder square to it (a hole's rim, a boss's root); on exact solids, a rolling ball round along curved edges | `edge.rs`, `edge/rim.rs`, `edge/curved.rs`, docs/cad-fillet.md |
| Hole tool | Find a round hole from a pick (through or blind, its depth and diameter) and make it another size in place, with a counterbore or a countersink at its entry | `hole.rs` |
| Shell tool | Hollow a body to a wall thickness with the faces picked left open (trays, boxes, enclosures): an exact wall for a flat-faced body, the voxel wall for one with curved faces, and the toast says which; in the full engine only | `shell.rs` |
| Thread tool | Cut an ISO metric coarse thread, M3 to M30, into a picked hole or onto a rod or boss, with the measured fit as clearance; in the full engine only | `thread.rs` |
| Named values | A project's table of named sizes (`wall = 2`, `lip = wall * 1.5`, the built-in `clearance` and `nozzle`) that any typed size takes; a step typed with one follows it when it changes | app (`packages/app/src/cad/values.ts`), docs/cad-history.md |
| Editable history | Each object keeps its CAD steps; editing a step replays the ones after it | `packages/cad-history` (model, replay, file parts), app (`packages/app/src/cad/history`: recording and the timeline), docs/cad-history.md |
| STEP and IGES import | STEP and IGES files tessellated by occt-import-js in a worker, then repaired like any import | app (`step-worker.ts`) |

The other mesh tools are cut and split with connectors, repair, hollow, simplify, emboss, SVG extrude, primitives and calibration models.

### The cadTools switch

The switch hides the drawing tools. It is on by default. It never hides repair or simplify, and first-run setup does not ask about it. Booleans, arrays, measure, text and the face shape tool are always on.

### Design notes

- Booleans use manifold-rust 0.15.0 (Apache-2.0), a pure Rust port of Manifold with an exact engine and a robust one. A pure Rust library keeps the web and mobile builds cargo only. The engine is picked automatically: exact for clean inputs, robust for soup or self-intersecting meshes. Output is always manifold, or the call fails with a message.
- The mesh code's lookup maps (welds, edges, shells, repair) hash with rustc-hash 2.1.3 (Apache-2.0 or MIT), already in the lockfile through other crates. Its hasher costs a fraction of the standard library's SipHash per key, most of all in WebAssembly. Maps whose order shows in a result keep the standard hasher; the ones changed are only looked up in, so results do not change.
- Plane cuts use the convex path in `convex.rs`, which is exact and cheap.
- Flat faces are filled again after a boolean, an extrude, a push and a fillet or chamfer (`remesh.rs`): caps and footprints come out of the kernel as fans of slivers, so each flat face gets a constrained Delaunay triangulation (spade 2.15.1, MIT or Apache-2.0) refined to a 20 degree smallest angle where its outline allows, with its long edges split where both sides are flat faces. Edges along a round are not split, so its facets stay as they are, and the surface and the volume do not change. A fillet or chamfer first takes the extra vertices off the straight edges and the flat faces (`coarsen_flat`), since its strips follow every vertex along an edge. The fill after an op is also tried on the result with those extra vertices taken off first (each face id on its own, so faces sharing a plane keep the line between them), and the one with fewer poor triangles is kept: a pushed box leaves its old top's corners on its side edges, and filling round them gave a plain box dozens of slivers.
- A shape is its type, its dimensions and its place on the face; a free sketch is its loops. Both are stored as a history step (docs/cad-history.md), so editing one later reopens it with its numbers and replays the steps after it.
- Face frames: on the bed and on faces that look up or down, `u` is +X; on walls `u` is horizontal and `v` points up, so typed positions read the way the face is seen.
- Text uses the built-in font (Hanken Grotesk semibold, Latin subset, 24.5 KB, OFL) or any TTF or OTF file the user picks.
- Automatic import repairs each object with all its parts together, so color patches that are open on their own are not capped. Unit order: a unit the file declares, then the STL header, then size (under 0.4 reads as meters, up to 9 as inches, with high confidence when every side is a whole number of sixteenths of an inch). Loose shells are grouped: a cavity stays with the shell around it, shells that touch or overlap become parts of one object, and separate shells become separate objects. Shells that cross themselves are rebuilt one at a time, so two overlapping bodies stay two parts.

### Targets

Union of two 100k triangle meshes in 150 ms native and 500 ms in the browser. Test set: 30 hard cases (coplanar faces, near-touching, thin slivers), procedural or openly licensed.

## 2. Worker API

The engine runs in a Web Worker in the browser (`packages/geom/wasm`, loaded on the first geometry call) and natively in the desktop app. Both take the same JSON: an operation name and a request object. The app calls it through typed functions in `packages/app/src/geom/cad.ts`.

Meshes are flat (`{positions: [x, y, z, ...], indices: [a, b, c, ...]}`) or base64 STL. A mesh input can carry its plate transform as `{mesh, transform}`, where `transform` is three.js `Matrix4.elements` (16 numbers, column-major, local to world). The engine works in world millimeters. A mesh that replaces an input (a boolean result, a merged array, a join or cut) comes back in that input's local frame, so the object keeps its transform. Picks, features, face frames and new bodies are in world coordinates.

| Operation | Request | Response |
| --- | --- | --- |
| `boolean` | `op` (union, difference, intersection), `a` and `b` (lists of meshes), `options.engine` | mesh in `a[0]`'s frame, shells, volume, watertight, `report` |
| `array` | `mesh`, `spec` (linear or circular), `merge` | `transforms` per copy, `overlapping`; with `merge`, the union |
| `measure.feature` | `mesh`, `pick` (`triangle`, world `at`), `snapMm` | `feature` (point, edge, circle, plane, cylinder, surface) |
| `measure` | `a`, optional `b` (features) | distance with end points, center distance, angle, parallel, radius, diameter, length, area |
| `face.pick` | `mesh`, `triangle`, `at` | `frame`, `outline`, area, bounds, face triangles |
| `shape.profile` | `shape`, `placement`, `fontBase64` | outline polygons in the face frame, for the live preview |
| `shape.extrude` | `frame`, `shape`, `placement`, `spec` (distance, extent, flip, taper, operation), `target`, optional `pattern` (`linear` with `count`, `stepMm` and for a grid `count2`, `step2Mm`; `circular` with `count`, `center` and `angleDeg`; `points` with `offsets`; all in the face's u and v, mm; at most 500 copies, whose tools are joined before the one boolean) | mesh, `frame` (target or world), `tool`, `report` |
| `text.mesh` | `text`, `heightMm`, `options` (size, spacing, align, kerning), `frame`, `fontBase64` | mesh, text bounds, characters the font lacks |
| `import.auto` | `data` (`base64`), `name`, `format`, `auto` (repair, split, declared unit); for an STL already read and welded exactly, `stlMesh` (a mesh) in place of `data` | objects with parts and repair counts, unit suggestion, summary sentences, warnings |
| `paint.texture` | `source` (`obj`: `base64`, `text` or `path`, with `files`, the MTL and images by name; or `threemf`: `base64` or `path`), `parts` (meshes in the file's coordinates), `filaments` (`#rrggbb`, slot 1 first), optional `mode` (`nearest` or `palette`), `minEdgeMm` (0.4), `maxDepth` (8), `maxLeaves` (2,000,000, never under the painted triangle count), `scale`, `paintEvery` (part indices whose paint keeps every filament) | per part its `slot` (the filament with the most area) and `paint` (color texts by triangle); `slots` with areas, `colors`, `palette`, `images`, `notes` |
| `fit.check` | `mesh` or `meshes`, `minGapMm`, `minVerticalGapMm`, `layerHeightMm` | parts, gaps (size, limit, horizontal, vertical or fused, end points), warning sentences |
| `interference` | `a`, `b` (each a mesh, or a mesh and its transform) | interferes, overlapMm3 (shared volume; under 0.001 mm3 counts as touching), clearanceMm (smallest distance between the surfaces, 0 when touching or interfering), from and to (the closest pair, when clear); refuses a body that is not closed |
| `hole.find` | `mesh`, `triangle`, `at` (a pick on the hole's wall); or `mesh`, `at` and `axis` with no `triangle` (a point inside the hole's circle on its axis line, and the axis either way round; where holes share the line, as a counterbore over its shaft, the narrowest) | `entry` (center on the entry face, world), `axis` (out through the entry), `diameterMm`, `depthMm`, `through`; the entry is the end nearest `at`. A pick that finds no hole says what face is there (a flat face, the outside of a boss, a cone) |
| `hole.apply` | `mesh`, `hole` (as `hole.find` returns it), `spec` (`diameterMm`, optional `depthMm` for a blind hole, optional `counterbore` `{diameterMm, depthMm}` or `countersink` `{diameterMm, angleDeg}`, 90 by default) | mesh in the item's frame, `report` (volume change, watertight, shells); a smaller hole or a shallower blind one first fills the old one flush with its ends |
| `shell` | `mesh`, `open` (faces to leave open, each `at` and `normal`, world), `wallMm` | mesh in the item's frame, `report` (`exact`, `note` when the wall is the voxel one, `openFaces`, volume change, watertight, shells); an open face is found again by its place and normal |
| `thread.find` | `mesh`, `triangle`, `at` (a pick on a hole's wall or a rod's or boss's side) | `start` (center of the end nearest `at`, world), `axis` (out through it), `diameterMm`, `lengthMm`, `internal`, `openEnd`, `suggested` (the ISO size that suits it), `sizes` (M3 to M30 coarse: `name`, `majorMm`, `pitchMm`) |
| `thread.apply` | `mesh`, `thread` (as `thread.find` returns it), `spec` (`size`, optional `lengthMm`, `clearanceMm` a side, at most a quarter of the pitch) | mesh in the item's frame, `report` (size, pitch, major and minor diameter as cut, length, `maxLayerMm`, volume change, watertight, shells); a hole is first sized to the thread's minor diameter, and a thread stops half a pitch short of a closed end |
| `resume` | `meshes` (every object with its transform) or `mesh`, `measuredHeightMm` or `failedLayer`, layer heights or `layerTopsMm` | layer to resume at, printed height, resume Z, warnings, optionally the part left to print |

A request may carry `keySalt` (a history step's, up to 2^52): the faces the operation makes get keys from it, a mesh that comes without keys gets a base's keys, and every mesh that comes back has its faces' keys in `faces.keys` (docs/cad-history.md, "Face keys"). `shell` takes an optional `key` per open face and reports `openKeys`; `edge.pick` gives each edge its faces' `keys`, and `edge.fillet` and `edge.chamfer` find a straight edge by them first and reply with `refs` (the edges as found, with keys) and `notes`. An edge that goes around an ellipse (the rim of an extruded ellipse, say) takes neither: `edge.pick` says it is not supported and why, and `edge.fillet` and `edge.chamfer` refuse it in the same words.

Errors come back as a message the UI can show as is, for example "the cut removes the whole body".

A merged circular array of a part with a round on the array's axis (a hub with teeth, for example) covers the round once with a prism whose side count suits the copies, then joins the copies to it. A tooth, boss or lug joined on the round's wall keeps it a round; a groove or step cut into the wall does not, and that part takes the plain join. Known tolerance: each copy's corners on the prism move 0.001 mm into it, along the copy's own faces, so the copies cut into the prism instead of only touching it, which would leave faces that cross once the result is stored in f32. The move stays inside the part, so the shape and volume outside do not change. Copies whose roots overlap on the prism are not moved.

Bundle size: the worker's wasm is under 3 MB (under 1 MB gzip). manifold-rust and its exact arithmetic add about 880 KB of code, and the font reader (read-fonts) about 96 KB plus the 24.5 KB font. The main app bundle does not include it.

### Engine features

The optional parts of sx-geom are cargo features, all on by default: `cad` (face picks, the shape and text tools, sketches, push and pull, edge rounds, kept dimensions, and face ids on meshes and booleans), `holes` (the hole tool, which needs `cad`), `threads` (ISO metric threads, which need `holes`), `shell` (hollowing with open faces, which needs `cad` and `hollow`), `text`, `svg`, `nest`, `calib`, `hollow`, `formats` (3MF projects read whole: parts and their types, paint, plates and settings), `texture` (PNG and JPEG textures for `paint.texture`, which needs `formats`) and `trace` (tracing a PNG or JPEG image into sketch loops, which needs `cad`). The core (booleans, cut, arrays, measure, repair, simplify, import, fit check, resume) is always in. An operation a build leaves out answers "X is not in this build; it leaves out F", and `operations()` lists only the ones a build has.

The browser gets two builds (`packages/geom/wasm/scripts/build.sh`). The worker loads `sx_geom_core.wasm` first: every feature but `cad`, `holes`, `threads`, `shell`, `texture` and `trace`, 922 KB gzip, within the 1024 KB budget for each wasm. It loads `sx_geom_wasm.wasm`, the full engine, the first time a call needs an operation the core lacks or sends a mesh with face ids, then sends it every call after that (`packages/app/src/geom/modules.ts`). The full engine has a budget of its own, 1600 KB gzip, and the heavier modules (threads, the shell, and the sketch solver still to come) go there only. Someone who never uses a modeling tool never downloads it. The desktop app runs the full engine natively.

Canceling a history replay ends the browser geometry worker immediately, including synchronous exact-kernel work. Other pending calls receive an interruption error that asks the caller to retry. The next call starts a new worker; the replay's cached body handles expire with the old worker. A failed worker is also terminated, and late replies cannot settle calls in its replacement. This does not silently retry an exact edit on the mesh path. Native hosts provide cancellation through their own GeomProvider; this browser policy does not terminate an external native process. The MCP native engine wrapper kills a process that exceeds its configured deadline and propagates an interruption through exact replay, without retrying the edit on the mesh path. A later call starts a fresh process.

An edition turns the modeling tools off with `features.cad: false` in its config. The app then leaves their commands and menu items out, and `edition-build` builds the worker with every feature but `cad`, `holes`, `threads`, `shell` and `trace` (so `texture` stays, since it needs `formats` and not `cad`) (set `SX_GEOM_FEATURES` to build `packages/geom/wasm` with any other list). Worker sizes, gzip: the core alone 610 KB, without the modeling tools 1079 KB, everything (with `texture` and `trace`) 1424 KB (measured 2026-11-07, the edition without the modeling tools 2026-11-08; the other figures are older). Each feature on top of the core: `cad` with text and SVG 214 KB, `holes` 7 KB more, `threads` 6 KB more, `shell` 7 KB more (patterns are part of `cad`, 2.5 KB; face keys 8.4 KB with edges), `calib` 59 KB, `svg` 23 KB, `nest` 71 KB, `hollow` 12 KB, `text` under 1 KB, `trace` 168 KB (the PNG and JPEG readers and the fitting).

## 3. Print rescue

"Print the rest from this height". The person measures the part left on the bed, or reads the layer number off the printer. `resume.rs` turns that into the first layer to print again: the last layer whose top is at or below the measurement (within half the thinnest layer) counts as done, and a layer number from the printer is printed again because it is likely incomplete. When both are given and disagree by more than a layer, the measurement wins and a warning says so. Jobs that varied their layer height pass their layer tops, so the plan matches the layers that were printed.

The plate is then sliced whole, as before, with `resumeFromLayer` set. The engine writes G-code only from that layer, after a start sequence that heats and homes X and Y but not Z and draws no purge line. Walls and infill line up with what is on the bed. With `resumeZ` the G-code declares the nozzle height (G92 Z) at the top of the printed part, and the slice result carries a manual step warning to move the nozzle there first.

App calls: `planResume` and `resumeSliceOptions` in `packages/app/src/geom/resume.ts`.

## 4. Fit check

Print-in-place parts (hinges, chains, captive pins) fail when two parts print too close and fuse. `fit.rs` treats every closed shell of an object as a part, with any cavity shells inside it, and finds the exact smallest gap between each pair from triangle-to-triangle distances. A gap that runs mostly up and down is compared with the vertical limit, which defaults to the layer height because a thinner gap closes when sliced. Any other gap is compared with the clearance the person measured. The hole tolerance test measures the extra diameter where a peg fits, so the per-side gap is half of it (`gapFromHoleTolerance` in `cad.ts`). Parts that touch, cross or sit inside each other are reported as fused. Each gap comes with its two end points so the viewport can draw it.

App call: `fitCheck` in `packages/app/src/geom/cad.ts`.

## 5. Viewport

The viewport (`packages/ui/viewport`, three.js, WebGL2) has an MSAA HDR scene pass, half-resolution ambient occlusion, a selection outline, FXAA, render modes (studio, clay, xray, overhang, filament) and display styles. The look preset picks a clean studio look or a technical one. The reference device is an Apple M-series laptop.

Quality targets, each checkable:

1. Lighting: three point studio rig plus image-based ambient; matte, glossy and metallic materials that follow the filament type.
2. Edges: feature edges (crease angle 30 degrees) and silhouettes in one pass, constant pixel width, hidden edges dimmed.
3. Ambient occlusion: full quality on still frames, half resolution while moving, no halos at depth edges.
4. Shadows: a soft contact shadow on the bed per model, and an optional directional shadow in studio mode.
5. Anti-aliasing: 4x MSAA on still frames, FXAA while moving, no shimmer on thin toolpaths in Preview.
6. Camera: damped orbit with inertia, zoom to cursor, view changes animated over 150 to 250 ms, a view cube and axis gizmo that match the look presets.
7. Selection and hover: hover highlight within one frame; outlines, handles and gizmo hit areas that scale with the screen.
8. Performance: 60 fps orbit on 1 million triangles, Preview with 5 million toolpath instances at 60 fps, BVH picking under 2 ms.

## 6. Not built yet

- A constraint solver for sketches (sketches use typed sizes).
- A B-rep kernel. The engine stays mesh-first; STEP files are tessellated on import.
- A WebGPU renderer path.

## 7. Modeling operations

Push and pull, free sketch with extrude and revolve, an SVG outline on a face, and dimensions that stay on the model. Same rules as section 2: JSON in and out, world millimeters, angles in degrees, meshes flat or `{mesh, transform}`. A mesh that replaces an input comes back in that input's local frame. Errors are thrown as one plain sentence of the form `field: what is wrong`, ready to show. This section only grows; nothing in it is renamed or removed.

Shared shapes:

- `Vec2` is `[u, v]` in a face frame, `Vec3` is `[x, y, z]`.
- `FaceFrame` and `Polygon` are as `face.pick` returns them. Outer rings are counterclockwise seen from outside the face, holes clockwise.
- `MeshResult` is the usual mesh reply: `mesh`, `shells`, `triangles`, `bounds`, `volumeMm3`, `edges`, `watertight`.

### Push and pull

`face.push`: move a flat face along its normal.

| Field | Type | Notes |
| --- | --- | --- |
| `mesh` | item | the body |
| `triangle`, `at` | number, Vec3 | the pick, as for `face.pick` (world) |
| `distanceMm` | number | positive pulls out and adds material, negative pushes in and cuts. Pushing past the far side makes a hole. Not 0, at most 10000 |
| `options` | BooleanOptions | optional |

The face is the whole connected flat region `face.pick` finds, holes included. Walls run straight along the normal, as in a push and pull tool; sloped neighbors are not extended. The walls go through the face's own corners, so a face with a rounded corner moves without leaving hairline flaps at the old height. A flat face with rounds all the way round its rim is a face to pick: it meets only strips much narrower than itself, while a facet of a curved surface meets facets of its own size.

Reply: `MeshResult` in the body's local frame, plus
- `tool`: the swept prism (world),
- `operation`: `"join"` or `"cut"`,
- `report`: `volumeChangeMm3` (signed), `shells`, `watertight`, `boolean`,
- `moved`: `{frame, outline, distanceMm}` (world). Pass it to `dimension.evaluate` so dimensions on the moved face follow it.

Errors: `distanceMm: must not be zero (at most 10000 mm)`, `face: pick a flat face`, `face.push: the cut removes the whole body`.

`face.push.preview`: the prism only, no boolean, for drawing while dragging. Request `{frame, outline, distanceMm}` straight from `face.pick`. Reply `{tool, operation}`. Run `face.push` once on release.

### Sketches

A sketch is a plane plus closed loops. The plane is a `FaceFrame` (a picked face, or the bed when absent). Points are `Vec2` in that frame. There is no constraint solver: the engine checks the loops and reports problems with the loop and segment that cause them.

A loop is one of:
- `{start: Vec2, segments: Segment[]}`
- `{type: "circle", center: Vec2, diameterMm}`
- `{type: "ellipse", center: Vec2, widthMm, heightMm, angleDeg?}`: full axis lengths, the width axis turned `angleDeg` (default 0) counterclockwise from `u`. It stays a true curve in the history and on exact solids (`sketch.curves` returns it as given); the mesh path draws it within 0.005 mm. Trim, extend and intersect refuse it, and a sweep path cannot be one
- `{points: Vec2[]}`: straight sides through the points, closed back to the first

A segment starts where the previous one ended:

| Segment | Meaning |
| --- | --- |
| `{type: "line", to}` | straight to a point |
| `{type: "line", lengthMm, angleDeg}` | `angleDeg` is the direction in the plane, 0 along `u`, counterclockwise |
| `{type: "line", lengthMm, turnDeg}` | direction relative to the end of the previous segment, positive turns left; the first segment starts along `u` |
| `{type: "arc", center, sweepDeg}` | around `center`, positive counterclockwise |
| `{type: "arc", to, through}` | three point arc |
| `{type: "arc", to, radiusMm, clockwise?, large?}` | arc of that radius; `large` takes the longer of the two |
| `{type: "arc", radiusMm, sweepDeg}` | tangent to the end of the previous segment, positive turns left |

A loop is closed when its last segment ends within 0.001 mm of `start`. Loops inside loops become holes, and a loop inside a hole is an island.

`sketch.check`: request `{loops}`. Reply:
- `ok`: true when the sketch can be extruded,
- `polygons`: the filled region (Polygon[]),
- `areaMm2`,
- `loops`: per loop `{index, role: "outer" | "hole", areaMm2, lengthMm}`,
- `issues`: `{loop, segment, kind, message, at?}`. `loop` and `segment` count from 0; the message counts from 1 for people, for example "Loop 1: segment 4 crosses segment 2." Kinds: `open`, `zeroLength`, `selfCrossing`, `loopsCross`, `badArc`, `tooSmall`, `tooDense` (a spline that bends too sharply to draw within 0.005 mm, with its segment, or a loop or sketch past its point budget once drawn).

It does not throw for bad geometry, only for a request it cannot read.

New `Shape` types for `shape.profile` and `shape.extrude`:
- `{type: "sketch", loops}`. With the default placement the loops sit in the frame exactly as typed. `shape.extrude` throws the first issue's message when the sketch is not `ok`.
- `{type: "ellipse", widthMm, heightMm}`: centered on the placement, its width along `u` before the placement's turn.
- `{type: "svg", svg, widthMm, toleranceMm?}`: the filled outline of SVG artwork (all colors merged), scaled to `widthMm`, centered on the placement's center, SVG up along `v`.

Both take every `ExtrudeSpec` field: `distanceMm`, `extent` (`oneSide`, `symmetric`, `twoSides`), `distance2Mm`, `flip`, `taperDeg` (draft) and `operation` (`new`, `join`, `cut`).

`sketch.revolve`: request `{frame?, loops, axis: {point: Vec2, direction: Vec2}, angleDeg?, operation?, target?}`. `angleDeg` is the sweep (default 360, up to 360), counterclockwise about `direction` by the right hand rule. The profile must stay on one side of the axis; touching it is fine. Reply as `shape.extrude`. Errors: `axis: the profile crosses the axis`, `axis: direction must not be zero`.

`sketch.snaps`: snap targets on a sketch plane. Request `{frame, outline?: Polygon[], meshes?: item[], nearMm?}`. `outline` is the picked face's outline from `face.pick`; `meshes` adds the sharp edges of those bodies that lie in the plane (within `nearMm`, default 0.01). Reply `{points: [{at, kind, radiusMm?}], edges: [{a, b}]}` with kinds `vertex`, `midpoint` and `center` (centers of circles and arcs, with their radius). `edges` is the outline with straight runs merged, for edge snaps and for drawing the projected outline.

`sketch.project`: model geometry projected onto a sketch plane along its normal, as sketch loops. Request `{parts: item[], frame, source}`, the parts of one body each with its transform, and `source` one of `{kind: "edges", part?, edges: EdgeRef[]}` (found again between the faces with their `keys`, else on their saved line or circle; edges that meet are chained into one loop), `{kind: "face", part?, face: {at, normal, key?}}` (the face's outline, holes kept; found by its key, else by its point on a mesh without keys) or `{kind: "silhouette"}` (every triangle of every part filled: the outline seen along the normal, with the holes that go right through). References are in the part's own frame. Reply `{loops}`: lines, arcs `{to, through}` and splines where the projected points allow, within 0.005 mm, and a circle for a ring that is one. True arcs stay arcs; a run of three or more arcs becomes one spline only when its points lie on one ellipse that is no circle (a round seen at a tilt). A closed loop starts at a straight run when it has one. Errors: a source that is gone or was split, a face seen edge on, and edges seen end on.

`sketch.offset`: request `{loops}` or `{polygons}`, plus `distanceMm` (positive grows) and `join?` (`round`, default, or `miter`). Reply `{polygons, areaMm2}`. Error: `distanceMm: the offset leaves nothing`.

`sketch.svg`: SVG artwork as sketch loops to edit. Request `{svg, options?: {scale?, fitWidthMm?, fitHeightMm?, center?, toleranceMm?}}`. Each closed path of a filled or stroked shape becomes one loop: straight runs are lines, circular arcs (and cubics within the tolerance of one) are three point arcs, a whole circle is a circle loop, other curves are splines through points of the curve within `toleranceMm` (0.001 to 1, default 0.01), with a warning for any curve that still misses it at 64 points. Holes stay as loops inside, and transforms apply. A fill closes its paths; an open path with only a stroke is left out with a warning, as are text and images. `scale` is mm per SVG unit (default: the file's own size); without it `fitWidthMm` or `fitHeightMm` sizes the artwork. The middle of the artwork lands on `center` (default the origin), SVG up along the sketch's y. Reply `{loops, counts: {lines, arcs, splines, circles}, sizeMm, mmPerUnit, check, warnings}`, where `check` is `sketch.check` of the loops. Errors: `svg: the artwork has no closed shapes`, a file of more than 50000 path pieces, coordinates out of range or artwork over 100000 mm, and out of range options. A number that is not finite cuts its path short with a warning.

`sketch.trace`: a PNG or JPEG traced into sketch loops to edit (the `trace` feature, on by default). Request `{image, options?}`, where `image` is `{base64}` (the file), `{path}` (read as other file inputs are) or `{rgba, width, height, fileWidth?, fileHeight?}` (decoded pixels as base64, 4 bytes each, row by row from the top, each side 1 to 4096; `fileWidth` and `fileHeight`, given together, are the size of the file the pixels were shrunk from, so `mmPerPx`, `imagePx` and the reply's `mmPerPx` mean the same as for the file). Options, all optional: `mode` (`auto`, the default: opaque areas when the image has transparency, else the dark side of an automatic split; `dark` or `light` against `threshold` 0 to 255; `color`, within `colorTolerance` (0 to 100, default 12) of any of `colors`, up to 8 as `#rrggbb`; `alpha`, opaque areas), `speckMm2` (inside specks and outside pinholes under this area are cleaned away, default 0.5), `smoothingMm` (how far a fitted curve may stray from the traced edge, 0.01 to 10, default half a working pixel), `fit` (`lines`, `arcs` or `curves`, the default), `cornerAngleDeg` (a turn sharper than this over about 2 px is a corner, 1 to 179, default 50), one of `widthMm`, `heightMm` or `mmPerPx` (mm per pixel of the image as given; default a 50 mm width), `center` (where the middle of the trace lands, default the origin; image up is sketch +y), `maxSidePx` (the long side the image is shrunk to first, in linear light, 16 to 4096, default 2048) and `previewImage`. Edges are found to a fraction of a pixel (inside 8-connected, outside 4-connected, so loops never touch), thinned, split at corners, and each run fitted with a line, an arc or a spline through points; a ring with no corners that fits a circle is a circle loop. A fit that crosses itself or a neighbor is fitted again with the traced points round the crossing kept, both loops of a pair that cross; a loop still crossing after the last round is kept as traced, so a trace never comes back crossing or short a loop. Reply `{loops, counts, sizeMm, mmPerPx, imagePx, workingPx, dropped: {specks, holes}, check, warnings, mode, threshold?, pxToMm: [scale, dx, dy], previewPng?}`, where `mode` is the one used, `threshold` the split used for a luminance mode, `pxToMm` maps a working pixel (y up) to sketch mm, and `previewPng` (with `previewImage`) is the working image, at most 1024 px, with the loops drawn over it, as base64. Errors: not a PNG or JPEG, a PNG over 16384 px or a JPEG over 8192 px a side, a JPEG whose frame needs more bytes than the file has or more than 256 MB to decode (counted as if every component were full size; a progressive one, or a baseline one whose first scan holds fewer components than the frame, keeps every coefficient until its last scan, so such photos over about 25 megapixels are refused, and the refusal says to save the image smaller or as a baseline JPEG), nothing inside (nothing near the picked colors in the color mode), outlines too detailed, more than 2000 loops or 20000 segments (raise Remove specks under or Smoothing), outlines too close together to keep apart within the segments a sketch takes, an outline too small to draw at the size asked, a trace over 100000 mm, an image that takes too long to trace (more than about a second of fitting), and out of range options. The refusals name the Trace image dialog's settings: Remove specks under is `speckMm2`, Smoothing `smoothingMm`, the tolerance `colorTolerance`.

### Dimensions that stay on the model

Reference dimensions: they read the model and never drive it. Each end is an anchor stored in the object's local mesh frame, so moving, rotating, scaling and mirroring the object (transform changes) keep it exactly. Mesh edits re-find it.

```
Anchor    = { object: string, pick: { triangle, at: Vec3 }, snapMm: number, feature: Feature }
Dimension = { id: string, kind: "distance" | "angle" | "radius" | "diameter" | "length",
              a: Anchor, b?: Anchor, value?: number }
```

`object` is the caller's object id. `at` and `feature` (as `measure.feature` returns it) are local. `distance` and `angle` need `b`; `radius`, `diameter` and `length` read `a` alone (a circle or cylinder, or an edge for length). `value` is the last value the caller saw.

`dimension.anchor`: request `{object, mesh: item, pick: {triangle, at}, snapMm?}` with `at` in world coordinates. Reply `{anchor, feature}`: the anchor in local coordinates and the feature in world coordinates for drawing.

`dimension.evaluate`: request `{dimensions, objects: {[id]: item}, moves?: [{object, frame, outline, distanceMm}]}`. Each move is a `face.push` reply's `moved` plus the object id. Reply `{dimensions: [...]}` in the same order, each with:
- `id`, `status`: `"ok"` or `"lost"`,
- `value` and `unit` (`"mm"` or `"deg"`), `changed` (true when it differs from the stored `value` by more than 0.0005),
- `measurement`: the full `measure` reply in world coordinates (`from`, `to` and so on, for drawing),
- `a`, `b`: the anchors as found on the current mesh, to store back,
- `lost`: `["a"]`, `["b"]` or both, with `message`, for example "The face this dimension started from is gone."

An anchor is lost when its object is missing or the feature cannot be found again (same kind, same place within 0.001 mm or 0.01 degrees, after any move). A lost dimension keeps its old anchors so undo brings it back.

Project files: dimensions are saved as `Metadata/slicerx_dimensions.json` in the 3MF, `{version: 1, dimensions: Dimension[]}` with `object` set to the 3MF object id. It is a new optional part, so older files open with no dimensions and other slicers ignore it.

#### The dimensions part, exactly

`Metadata/slicerx_dimensions.json` is UTF-8 JSON, written only when the project has at least one dimension:

```json
{
  "version": 1,
  "dimensions": [
    {
      "id": "d1",
      "kind": "distance",
      "a": {
        "object": "3",
        "pick": { "triangle": 2, "at": [10, 10, 20] },
        "snapMm": 0,
        "feature": { "kind": "plane", "point": [10, 10, 20], "normal": [0, 0, 1], "areaMm2": 400 }
      },
      "b": {
        "object": "3",
        "pick": { "triangle": 0, "at": [10, 10, 0] },
        "snapMm": 0,
        "feature": { "kind": "plane", "point": [10, 10, 0], "normal": [0, 0, -1], "areaMm2": 400 }
      },
      "value": 20
    }
  ]
}
```

- `object` is the `id` of the object in `3D/3dmodel.model`; `pick.at` and `feature` are in that object's mesh coordinates, before its build item transform.
- `kind` is one of `distance`, `angle`, `radius`, `diameter`, `length`. `b` is present for `distance` and `angle` only. `value` is optional.
- A plane feature's `triangles` list may be left out when saving; it is only a hint.
- Readers ignore a `version` above the one they know and dimensions whose object is missing. On load the app runs `dimension.evaluate` once and shows lost dimensions as lost.

#### Engine notes

- Native and wasm results are byte for byte the same: every transcendental function in sx-geom goes through `fm::Fm` (the `libm` crate), and `packages/geom/clippy.toml` refuses the standard methods.
