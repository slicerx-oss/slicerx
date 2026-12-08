// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! JSON entries for the modeling operations

use crate::array::{self, ArraySpec};
use crate::boolean::{self, BoolOp, BooleanOptions};
#[cfg(feature = "cad")]
use crate::build;
#[cfg(feature = "cad")]
use crate::dimension;
#[cfg(feature = "cad")]
use crate::edge;
use crate::error::{Error, Result};
#[cfg(feature = "cad")]
use crate::face::{self, ExtrudeSpec, FaceFrame, Placement, Shape};
use crate::fit::{self, FitOptions};
#[cfg(feature = "holes")]
use crate::hole::{self, Hole, HoleSpec};
use crate::import::auto::{self, AutoOptions};
use crate::interference;
#[cfg(feature = "cad")]
use crate::json::base64_decode;
use crate::json::{
    FileLoader, MeshOut, field, field_or, field_or_default, mesh_field, mesh_report, mesh_value, parse,
    read_model, to_value,
};
use crate::measure::{self, Feature, Pick};
use crate::mesh::TriMesh;
#[cfg(feature = "cad")]
use crate::outline::{self, TextOptions};
#[cfg(feature = "cad")]
use crate::poly2d::Polygon;
#[cfg(feature = "cad")]
use crate::push;
#[cfg(feature = "shell")]
use crate::shell::{self, OpenFace};
#[cfg(feature = "cad")]
use crate::sketch;
#[cfg(feature = "cad")]
use crate::sketch_corner;
#[cfg(feature = "cad")]
use crate::sketch_edit;
#[cfg(feature = "cad")]
use crate::sketch_loft;
#[cfg(feature = "cad")]
use crate::sketch_project;
#[cfg(feature = "cad")]
use crate::sketch_solve;
#[cfg(feature = "cad")]
use crate::sketch_sweep;
#[cfg(feature = "threads")]
use crate::thread::{self, ThreadSpec, ThreadTarget};
#[cfg(feature = "cad")]
use crate::vec3::V2;
use crate::xform::{self, IDENTITY, Mat4};
use serde_json::{Value, json};
#[cfg(feature = "cad")]
use std::collections::HashMap;

pub(crate) struct Item {
    mesh: TriMesh,
    transform: Mat4,
}

impl Item {
    pub(crate) fn world(&self) -> TriMesh {
        if self.transform == IDENTITY {
            self.mesh.clone()
        } else {
            xform::transformed(&self.mesh, &self.transform)
        }
    }

    /// the part in its own frame, as it is stored
    pub(crate) fn mesh(&self) -> &TriMesh {
        &self.mesh
    }

    /// a mesh in the part's own frame placed on the bed, as `world` places the part
    pub(crate) fn to_world(&self, m: &TriMesh) -> TriMesh {
        if self.transform == IDENTITY {
            m.clone()
        } else {
            xform::transformed(m, &self.transform)
        }
    }

    /// `to_local`, borrowing `m` when the part's frame is the bed's
    pub(crate) fn as_local<'a>(&self, m: &'a TriMesh) -> Result<std::borrow::Cow<'a, TriMesh>> {
        if self.transform == IDENTITY {
            return Ok(std::borrow::Cow::Borrowed(m));
        }
        self.to_local(m).map(std::borrow::Cow::Owned)
    }

    pub(crate) fn to_local(&self, m: &TriMesh) -> Result<TriMesh> {
        if self.transform == IDENTITY {
            return Ok(m.clone());
        }
        let inv = xform::invert(&self.transform)
            .ok_or_else(|| Error::invalid("transform", "must not flatten the part (scale 0)"))?;
        Ok(xform::transformed(m, &inv))
    }
}

fn item(v: &Value, key: &str, files: FileLoader<'_>) -> Result<Item> {
    let Some(m) = v.get("mesh") else {
        return Ok(Item {
            mesh: mesh_value(v, key, files)?,
            transform: IDENTITY,
        });
    };
    let mesh = mesh_value(m, key, files)?;
    let transform: Mat4 = field_or(v, "transform", IDENTITY)?;
    if !transform.iter().all(|x| x.is_finite()) {
        return Err(Error::invalid("transform", "16 finite numbers"));
    }
    Ok(Item { mesh, transform })
}

pub(crate) fn item_field(req: &Value, key: &str, files: FileLoader<'_>) -> Result<Item> {
    let v = req
        .get(key)
        .ok_or_else(|| Error::invalid("request", format!("missing \"{key}\"")))?;
    item(v, key, files)
}

fn items(req: &Value, key: &str, files: FileLoader<'_>) -> Result<Vec<Item>> {
    match req.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(list)) => list.iter().map(|v| item(v, key, files)).collect(),
        Some(v) => Ok(vec![item(v, key, files)?]),
    }
}

pub(crate) fn plate_mesh(req: &Value, files: FileLoader<'_>) -> Result<TriMesh> {
    if req.get("meshes").is_some() {
        let list = items(req, "meshes", files)?;
        if list.is_empty() {
            return Err(Error::invalid("meshes", "needs at least one mesh"));
        }
        let mut out = TriMesh::default();
        for it in &list {
            out.append(&it.world());
        }
        return Ok(out);
    }
    Ok(item_field(req, "mesh", files)?.world())
}

#[cfg(feature = "cad")]
fn font(req: &Value) -> Result<Option<Vec<u8>>> {
    let b64: Option<String> = field_or(req, "fontBase64", None)?;
    b64.map(|s| base64_decode(&s).ok_or_else(|| Error::invalid("fontBase64", "bad base64")))
        .transpose()
}

fn insert(v: &mut Value, key: &str, x: Value) {
    if let Some(o) = v.as_object_mut() {
        o.insert(key.to_owned(), x);
    }
}

pub(crate) fn call(op: &str, req: &Value, enc: MeshOut, files: FileLoader<'_>) -> Option<Result<Value>> {
    Some(match op {
        "boolean" => boolean_op(req, enc, files),
        "array" => array_op(req, enc, files),
        "measure" => measure_op(req),
        "measure.feature" => feature_op(req, files),
        #[cfg(feature = "cad")]
        "face.pick" => face_pick_op(req, files),
        #[cfg(feature = "cad")]
        "shape.profile" => profile_op(req),
        #[cfg(feature = "cad")]
        "shape.extrude" => extrude_op(req, enc, files),
        #[cfg(feature = "cad")]
        "text.mesh" => text_op(req, enc),
        "import.auto" => import_auto_op(req, enc, files),
        "import.selfIntersections" => self_crossing_op(req, enc, files),
        "fit.check" => fit_op(req, files),
        "interference" => interference_op(req, files),
        #[cfg(feature = "cad")]
        "face.push" => push_op(req, enc, files),
        #[cfg(feature = "cad")]
        "face.push.preview" => push_preview_op(req, enc),
        #[cfg(feature = "cad")]
        "sketch.check" => loops(req).and_then(|l| to_value(&sketch::check(&l))),
        #[cfg(feature = "cad")]
        "sketch.curves" => loops(req).and_then(|l| to_value(&sketch::curves(&l)?)),
        #[cfg(feature = "cad")]
        "sketch.revolve" => sketch_revolve_op(req, enc, files),
        #[cfg(feature = "cad")]
        "sketch.loft" => sketch_loft_op(req, enc, files),
        #[cfg(feature = "cad")]
        "sketch.loft.rings" => sketch_loft_rings_op(req),
        #[cfg(feature = "cad")]
        "sketch.sweep" => sketch_sweep_op(req, enc, files),
        #[cfg(feature = "cad")]
        "sketch.snaps" => sketch_snaps_op(req, files),
        #[cfg(feature = "cad")]
        "sketch.offset" => sketch_offset_op(req),
        #[cfg(feature = "cad")]
        "sketch.project" => sketch_project_op(req, files),
        #[cfg(feature = "cad")]
        "dimension.anchor" => dimension_anchor_op(req, files),
        #[cfg(feature = "cad")]
        "dimension.evaluate" => dimension_evaluate_op(req, files),
        #[cfg(feature = "cad")]
        "edge.pick" => edge_pick_op(req, files),
        #[cfg(feature = "cad")]
        "edge.chamfer" => edge_op(req, enc, files, false),
        #[cfg(feature = "cad")]
        "edge.fillet" => edge_op(req, enc, files, true),
        #[cfg(feature = "cad")]
        "edge.chamfer.preview" => edge_preview_op(req, enc, files, false),
        #[cfg(feature = "cad")]
        "edge.fillet.preview" => edge_preview_op(req, enc, files, true),
        #[cfg(feature = "holes")]
        "hole.find" => hole_find_op(req, files),
        #[cfg(feature = "holes")]
        "hole.apply" => hole_apply_op(req, enc, files),
        #[cfg(feature = "shell")]
        "shell" => shell_op(req, enc, files),
        #[cfg(feature = "threads")]
        "thread.find" => thread_find_op(req, files),
        #[cfg(feature = "threads")]
        "thread.apply" => thread_apply_op(req, enc, files),
        #[cfg(feature = "cad")]
        "sketch.fillet" => sketch_corner_op(req, true),
        #[cfg(feature = "cad")]
        "sketch.chamfer" => sketch_corner_op(req, false),
        #[cfg(feature = "cad")]
        "sketch.solve" => sketch_solve_op(req),
        #[cfg(feature = "cad")]
        "sketch.intersect" => {
            loops(req).and_then(|l| to_value(&json!({ "hits": sketch_edit::intersections(&l)? })))
        }
        #[cfg(feature = "cad")]
        "sketch.trim" => sketch_edit_op(req, "trim"),
        #[cfg(feature = "cad")]
        "sketch.extend" => sketch_edit_op(req, "extend"),
        #[cfg(feature = "cad")]
        "sketch.mirror" => sketch_edit_op(req, "mirror"),
        #[cfg(feature = "cad")]
        "sketch.pattern" => sketch_edit_op(req, "pattern"),
        #[cfg(feature = "cad")]
        "sketch.svg" => sketch_svg_op(req),
        #[cfg(feature = "trace")]
        "sketch.trace" => sketch_trace_op(req, files),
        _ => return None,
    })
}

#[cfg(feature = "cad")]
fn sketch_svg_op(req: &Value) -> Result<Value> {
    let text: String = field(req, "svg")?;
    let opts: crate::sketch_svg::SvgSketchOptions = field_or_default(req, "options")?;
    to_value(&crate::sketch_svg::sketch_svg(&text, &opts)?)
}

/// `{image: {base64} | {path} | {rgba, width, height, fileWidth?, fileHeight?}, options}`: a PNG or JPEG file, or pixels
/// already decoded (rgba base64, rows from the top, shrunk from a file of the size given when they were), traced into
/// sketch loops.
#[cfg(feature = "trace")]
fn sketch_trace_op(req: &Value, files: FileLoader<'_>) -> Result<Value> {
    use crate::raster::{self, Raster};
    use crate::sketch_trace::{self, SketchTraceOptions};
    use std::borrow::Cow;
    let opts: SketchTraceOptions = field_or_default(req, "options")?;
    let image = req
        .get("image")
        .ok_or_else(|| Error::invalid("image", "a file as base64 or a path, or rgba pixels"))?;
    let bytes = |b: &str| base64_decode(b).ok_or_else(|| Error::invalid("image", "bad base64"));
    if let Some(rgba) = image.get("rgba").and_then(Value::as_str) {
        let (w, h): (usize, usize) = (field(image, "width")?, field(image, "height")?);
        if w == 0 || h == 0 || w > raster::MAX_SIDE || h > raster::MAX_SIDE {
            return Err(Error::invalid(
                "image",
                format!("rgba pixels are 1 to {} a side", raster::MAX_SIDE),
            ));
        }
        let data = bytes(rgba)?;
        if data.len() != w * h * 4 {
            return Err(Error::invalid("image", "rgba holds width x height x 4 bytes"));
        }
        let px = data.as_chunks::<4>().0.to_vec();
        let mut r = Raster::new(w, h, px).map_err(|_| Error::invalid("image", "rgba pixels"))?;
        // the file the pixels were shrunk from, so a pixel size means the same as for the file itself
        let file: Option<usize> = field_or(image, "fileWidth", None)?;
        let file_h: Option<usize> = field_or(image, "fileHeight", None)?;
        match (file, file_h) {
            (None, None) => {}
            (Some(fw), Some(fh)) if (1..=65_535).contains(&fw) && (1..=65_535).contains(&fh) => {
                r.file_size = (fw, fh);
            }
            _ => {
                return Err(Error::invalid(
                    "image",
                    "fileWidth and fileHeight come together, each 1 to 65535",
                ));
            }
        }
        return to_value(&sketch_trace::sketch_trace(Cow::Owned(r), &opts)?);
    }
    let file = if let Some(b) = image.get("base64").and_then(Value::as_str) {
        bytes(b)?
    } else if let Some(p) = image.get("path").and_then(Value::as_str) {
        files(p)?
    } else {
        return Err(Error::invalid(
            "image",
            "a file as base64 or a path, or rgba pixels",
        ));
    };
    to_value(&sketch_trace::sketch_trace_bytes(&file, &opts)?)
}

fn boolean_op(req: &Value, enc: MeshOut, files: FileLoader<'_>) -> Result<Value> {
    let op: BoolOp = field(req, "op")?;
    let a = items(req, "a", files)?;
    let b = items(req, "b", files)?;
    let Some(first) = a.first() else {
        return Err(Error::invalid("a", "needs at least one mesh"));
    };
    if op != BoolOp::Union && b.is_empty() {
        return Err(Error::invalid(
            "b",
            "difference and intersection need a second mesh",
        ));
    }
    let opts: BooleanOptions = field_or_default(req, "options")?;
    let wa: Vec<TriMesh> = a.iter().map(Item::world).collect();
    let wb: Vec<TriMesh> = b.iter().map(Item::world).collect();
    let (m, mut r) = boolean::boolean(&wa, &wb, op, &opts)?;
    let (m, unfilled) = boolean::tidy_kept(m, &mut r);
    // a needle along a seam (a swept bar's end crossing a face) can lie flat once stored: turn it away and look again
    let (m, kept) = boolean::stored_or_unfilled(&m, unfilled, |m| {
        let mut local = first.to_local(m)?;
        boolean::storage_mesh(&local).or_else(|e| {
            crate::convex::flip_needles_in_faces(&mut local);
            boolean::storage_mesh(&local).map_err(|_| e)
        })
    })?;
    if kept {
        r.triangles = m.triangles.len();
    }
    let mut v = mesh_report(&m, enc);
    insert(&mut v, "report", to_value(&r)?);
    Ok(v)
}

fn array_op(req: &Value, enc: MeshOut, files: FileLoader<'_>) -> Result<Value> {
    let it = item_field(req, "mesh", files)?;
    let spec: ArraySpec = field(req, "spec")?;
    let world = it.world();
    let ts = array::transforms_for(&world, &spec)?;
    let transforms: Vec<Mat4> = ts.iter().map(|t| xform::mul(t, &it.transform)).collect();
    let mut v = json!({
        "count": ts.len(),
        "transforms": transforms,
        "overlapping": array::overlapping(&world, &ts),
    });
    if field_or(req, "merge", false)? {
        let opts: BooleanOptions = field_or_default(req, "options")?;
        let (m, r) = array::merged(&world, &spec, &opts)?;
        // like a join, a merged array that would not store is refused here, not at save
        let local = boolean::stored(
            &it.to_local(&m)?,
            "array",
            "the merged copies are",
            "try another count, or keep the copies unmerged",
        )?;
        let merged = mesh_report(&local, enc);
        if let (Some(o), Value::Object(extra)) = (v.as_object_mut(), merged) {
            o.extend(extra);
        }
        insert(&mut v, "report", to_value(&r)?);
    }
    Ok(v)
}

fn measure_op(req: &Value) -> Result<Value> {
    let a: Feature = field(req, "a")?;
    let b: Option<Feature> = field_or(req, "b", None)?;
    to_value(&measure::measure(&a, b.as_ref()))
}

fn feature_op(req: &Value, files: FileLoader<'_>) -> Result<Value> {
    let it = item_field(req, "mesh", files)?;
    let pick: Pick = field(req, "pick")?;
    let snap: f64 = field_or(req, "snapMm", 0.0)?;
    if !(snap.is_finite() && snap >= 0.0) {
        return Err(Error::invalid("snapMm", "must be 0 or more"));
    }
    let f = measure::resolve(&it.world(), pick, snap)?;
    Ok(json!({ "feature": to_value(&f)? }))
}

#[cfg(feature = "cad")]
fn face_pick_op(req: &Value, files: FileLoader<'_>) -> Result<Value> {
    let it = item_field(req, "mesh", files)?;
    let triangle: u32 = field(req, "triangle")?;
    let at = field(req, "at")?;
    to_value(&face::pick_face(&it.world(), triangle, at)?)
}

#[cfg(feature = "cad")]
fn profile_op(req: &Value) -> Result<Value> {
    let shape: Shape = field(req, "shape")?;
    let at: Placement = field_or_default(req, "placement")?;
    let font = font(req)?;
    let polys = face::profile(&shape, &at, font.as_deref())?;
    Ok(json!({ "polygons": to_value(&polys)? }))
}

#[cfg(feature = "cad")]
fn extrude_op(req: &Value, enc: MeshOut, files: FileLoader<'_>) -> Result<Value> {
    let frame: FaceFrame = field_or(req, "frame", FaceFrame::bed([0.0, 0.0]))?;
    let shape: Shape = field(req, "shape")?;
    let at: Placement = field_or_default(req, "placement")?;
    let spec: ExtrudeSpec = field(req, "spec")?;
    let target = match req.get("target") {
        None | Some(Value::Null) => None,
        Some(v) => Some(item(v, "target", files)?),
    };
    let pattern: Option<face::Pattern> = field_or_default(req, "pattern")?;
    let font = font(req)?;
    let world = target.as_ref().map(Item::world);
    let r = face::extrude_stored(
        &frame,
        &shape,
        &at,
        font.as_deref(),
        &spec,
        world
            .as_ref()
            .zip(target.as_ref())
            .map(|(world, t)| face::Stored {
                world,
                placed: &t.transform,
                own: Some(&t.mesh),
            }),
        pattern.as_ref(),
    )?;
    tool_reply(r, target.as_ref(), spec.operation, enc, boolean::storage_mesh)
}

#[cfg(feature = "cad")]
fn tool_reply(
    r: face::ExtrudeResult,
    target: Option<&Item>,
    op: face::Operation,
    enc: MeshOut,
    stored: fn(&TriMesh) -> Result<TriMesh>,
) -> Result<Value> {
    let local = matches!(
        (target, op),
        (Some(_), face::Operation::Join | face::Operation::Cut)
    );
    let store = |m: &TriMesh| match target {
        Some(t) if local => stored(&t.to_local(m)?),
        _ => stored(m),
    };
    let (mesh, kept) = boolean::stored_or_unfilled(&r.mesh, r.unfilled, store)?;
    let mut report = r.report;
    if let (true, Some(b)) = (kept, report.boolean.as_mut()) {
        b.triangles = mesh.triangles.len();
    }
    let mut v = mesh_report(&mesh, enc);
    insert(&mut v, "frame", json!(if local { "target" } else { "world" }));
    insert(&mut v, "tool", enc.mesh(&r.tool));
    insert(&mut v, "report", to_value(&report)?);
    Ok(v)
}

#[cfg(feature = "cad")]
fn dimension_anchor_op(req: &Value, files: FileLoader<'_>) -> Result<Value> {
    let object: String = field(req, "object")?;
    let it = item_field(req, "mesh", files)?;
    let pick: Pick = field(req, "pick")?;
    let snap: f64 = field_or(req, "snapMm", 0.0)?;
    if !(snap.is_finite() && snap >= 0.0) {
        return Err(Error::invalid("snapMm", "must be 0 or more"));
    }
    let (anchor, feature) = dimension::anchor(&object, &it.mesh, &it.transform, pick, snap)?;
    Ok(json!({ "anchor": to_value(&anchor)?, "feature": to_value(&feature)? }))
}

#[cfg(feature = "cad")]
fn dimension_evaluate_op(req: &Value, files: FileLoader<'_>) -> Result<Value> {
    let dims: Vec<dimension::Dimension> = field(req, "dimensions")?;
    let moves: Vec<dimension::ObjectMove> = field_or_default(req, "moves")?;
    let mut owned = Vec::new();
    if let Some(Value::Object(map)) = req.get("objects") {
        for (id, v) in map {
            owned.push((id.clone(), item(v, "objects", files)?));
        }
    }
    let objects: HashMap<&str, dimension::Object<'_>> = owned
        .iter()
        .map(|(id, it)| {
            (
                id.as_str(),
                dimension::Object {
                    mesh: &it.mesh,
                    transform: it.transform,
                },
            )
        })
        .collect();
    Ok(json!({ "dimensions": to_value(&dimension::evaluate(&dims, &objects, &moves))? }))
}

#[cfg(feature = "cad")]
fn loops(req: &Value) -> Result<Vec<sketch::Loop>> {
    field(req, "loops")
}

#[cfg(feature = "cad")]
fn sketch_revolve_op(req: &Value, enc: MeshOut, files: FileLoader<'_>) -> Result<Value> {
    #[derive(serde::Deserialize)]
    struct Axis {
        point: V2,
        direction: V2,
    }
    let frame: FaceFrame = field_or(req, "frame", FaceFrame::bed([0.0, 0.0]))?;
    let axis: Axis = field(req, "axis")?;
    let angle: f64 = field_or(req, "angleDeg", 360.0)?;
    let op: face::Operation = field_or_default(req, "operation")?;
    let target = match req.get("target") {
        None | Some(Value::Null) => None,
        Some(v) => Some(item(v, "target", files)?),
    };
    let polys = sketch::polygons(&loops(req)?)?;
    let tool = sketch::revolve(&frame.checked()?, &polys, axis.point, axis.direction, angle)?;
    let world = target.as_ref().map(Item::world);
    let r = face::apply(tool, op, world.as_ref())?;
    tool_reply(r, target.as_ref(), op, enc, boolean::storage_mesh)
}

#[cfg(feature = "cad")]
fn loft_options(req: &Value) -> Result<sketch_loft::Options> {
    Ok(sketch_loft::Options {
        smooth: field_or_default(req, "smooth")?,
        closed: field_or_default(req, "closed")?,
        thicken: field_or_default(req, "thicken")?,
    })
}

#[cfg(feature = "cad")]
fn sketch_loft_op(req: &Value, enc: MeshOut, files: FileLoader<'_>) -> Result<Value> {
    let profiles: Vec<sketch_loft::Profile> = field(req, "profiles")?;
    let opts = loft_options(req)?;
    let op: face::Operation = field_or_default(req, "operation")?;
    let target = match req.get("target") {
        None | Some(Value::Null) => None,
        Some(v) => Some(item(v, "target", files)?),
    };
    let tool = sketch_loft::loft_with(&profiles, &opts)?;
    let asked: bool = field_or_default(req, "exact")?;
    #[cfg(feature = "brep")]
    let (tool, exact) = {
        let mut tool = tool;
        let exact = if asked {
            Some(loft_exact(
                req,
                &profiles,
                &opts,
                op,
                target.is_some(),
                &mut tool,
            )?)
        } else {
            None
        };
        (tool, exact)
    };
    // a build without the kernel's code makes no exact body and says so
    #[cfg(not(feature = "brep"))]
    let exact = asked.then(|| json!({ "exact": { "made": false, "why": NO_KERNEL } }));
    let world = target.as_ref().map(Item::world);
    let mut r = face::apply(tool, op, world.as_ref())?;
    if exact.is_some() {
        // the tool in the reply is the mesh loft as it is without the ask: the keys put on it so the boolean
        // hands them on are the result's to carry
        if let Some(f) = r.tool.faces.as_mut() {
            f.keys.clear();
        }
    }
    let mut v = tool_reply(r, target.as_ref(), op, enc, loft_stored)?;
    if let Some(Value::Object(fields)) = exact {
        for (key, x) in fields {
            insert(&mut v, &key, x);
        }
    }
    Ok(v)
}

/// The rings `sketch.loft` lofts through for the same request, one per profile in loft order, point `i` of every ring
/// on rail `i`: the mesh loft's (`route` "mesh"), or with `exact` the rails the exact body is made on (`route`
/// "exact"). When the exact body would not be made, the mesh loft's rings with `exact` as `sketch.loft` gives it.
/// Makes no mesh, keeps no body and ignores `operation` and `target`.
#[cfg(feature = "cad")]
fn sketch_loft_rings_op(req: &Value) -> Result<Value> {
    let profiles: Vec<sketch_loft::Profile> = field(req, "profiles")?;
    let opts = loft_options(req)?;
    // the mesh loft's rings first, so a refusal is the loft's own
    let mesh = sketch_loft::matched_rings(&profiles, &opts)?;
    let asked: bool = field_or_default(req, "exact")?;
    #[cfg(feature = "brep")]
    let built = asked.then(|| loft_built_rails(&profiles, &opts));
    #[cfg(not(feature = "brep"))]
    let built: Option<std::result::Result<sketch_loft::Rails, String>> =
        asked.then(|| Err(NO_KERNEL.to_owned()));
    Ok(match built {
        Some(Ok(rails)) => {
            let rings: Vec<Vec<crate::vec3::V3>> = rails.rings.into_iter().map(|r| r.points).collect();
            json!({ "rings": rings, "wrap": rails.wrap, "closedRings": rails.ring_closed, "route": "exact" })
        }
        Some(Err(why)) => {
            let mut v = rings_reply(&mesh);
            insert(&mut v, "exact", json!({ "made": false, "why": why }));
            v
        }
        None => rings_reply(&mesh),
    })
}

/// The mesh loft's rings as `sketch.loft.rings` answers them.
#[cfg(feature = "cad")]
fn rings_reply(m: &sketch_loft::Matched) -> Value {
    json!({ "rings": m.rings, "wrap": m.wrap, "closedRings": m.ring_closed, "route": "mesh" })
}

/// The rails an exact loft is made on, or why it would not be made, worded as `sketch.loft` words it.
#[cfg(all(feature = "cad", feature = "brep"))]
fn loft_built_rails(
    profiles: &[sketch_loft::Profile],
    opts: &sketch_loft::Options,
) -> std::result::Result<sketch_loft::Rails, String> {
    if !sx_brep::KERNEL {
        return Err(NO_KERNEL.to_owned());
    }
    sketch_loft::exact::built_rails(profiles, opts).map_err(|e| sentence(&e))
}

/// What a build without the kernel answers a loft asked to be exact.
#[cfg(feature = "cad")]
const NO_KERNEL: &str = "This build has no exact kernel.";

/// What a loft asked to be exact (`exact`) adds to its reply. The reply is otherwise the one the loft gives without
/// the ask, byte for byte: the mesh loft is made either way and `tool` is its mesh, which gets the keys its faces
/// would have had anyway.
///
/// When the body is made: `body`, its number in the engine's table, and `bodyKeys`, its faces' keys in face order
/// (0 for none); or, with `save`, `bodySmb`, the body as the text `brep.load` reads, for a caller whose engine does
/// not outlive the call. Unlike the brep ops, `save` leaves no body in the table and sends no number beside the
/// text, and refuses a body past `exact::sendable`'s counts. When it is not made: `exact`, with `made` false and
/// `why` in one sentence. Apart from that refusal, a loft the mesh path can make is never an error because of the ask.
#[cfg(all(feature = "cad", feature = "brep"))]
fn loft_exact(
    req: &Value,
    profiles: &[sketch_loft::Profile],
    opts: &sketch_loft::Options,
    op: face::Operation,
    on_target: bool,
    tool: &mut TriMesh,
) -> Result<Value> {
    let save: bool = field_or_default(req, "save")?;
    let not_made = |why: &str| json!({ "exact": { "made": false, "why": why } });
    if !sx_brep::KERNEL {
        return Ok(not_made(NO_KERNEL));
    }
    if on_target || op != face::Operation::New {
        return Ok(not_made("An exact loft is made only as a new body for now."));
    }
    let handle = match sketch_loft::exact::hold_through(profiles, opts, tool) {
        Ok(handle) => handle,
        Err(e) => return Ok(not_made(&sentence(&e))),
    };
    if save {
        let text = crate::exact::with(handle, |held| held.body.saved(&held.keys));
        crate::exact::free(handle);
        return Ok(match text {
            // a body too detailed to send back as text is refused, saying what was counted
            Some(Ok(smb)) => {
                crate::exact::sendable(&smb)?;
                json!({ "bodySmb": smb })
            }
            Some(Err(e)) => not_made(&sentence(&Error::geometry("loft", e.to_string()))),
            None => not_made("The exact body could not be kept."),
        });
    }
    let keys = crate::exact::with(handle, |held| held.keys.clone()).unwrap_or_default();
    Ok(json!({ "body": handle, "bodyKeys": keys }))
}

/// Why an exact body was not made, as one sentence: the refusal's own words, started with a capital and ended.
#[cfg(all(feature = "cad", feature = "brep"))]
fn sentence(e: &Error) -> String {
    let why = match e {
        Error::Geometry { why, .. } | Error::Invalid { why, .. } => why.clone(),
        other => other.to_string(),
    };
    let mut letters = why.chars();
    let mut out: String = letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default();
    if !out.ends_with('.') {
        out.push('.');
    }
    out
}

/// [`boolean::storage_mesh`] for a loft, refused with what a loft can change: it has no cut or placement
#[cfg(feature = "cad")]
fn loft_stored(mesh: &TriMesh) -> Result<TriMesh> {
    boolean::stored(
        mesh,
        "loft",
        "the result is",
        "change the loft's profiles or the spacing between them",
    )
}

#[cfg(feature = "cad")]
fn sketch_sweep_op(req: &Value, enc: MeshOut, files: FileLoader<'_>) -> Result<Value> {
    let profile: sketch_loft::Profile = field(req, "profile")?;
    let path: sketch_sweep::Path = field(req, "path")?;
    let thicken: Option<crate::thicken::Thicken> = field_or_default(req, "thicken")?;
    let law = sketch_sweep::Law {
        scale_end: field_or_default(req, "scaleEnd")?,
        twist_deg: field_or(req, "twistDeg", 0.0)?,
        ease: field_or_default(req, "ease")?,
    };
    let op: face::Operation = field_or_default(req, "operation")?;
    let target = match req.get("target") {
        None | Some(Value::Null) => None,
        Some(v) => Some(item(v, "target", files)?),
    };
    let to: Option<sketch_loft::Profile> = field_or_default(req, "endProfile")?;
    let tool = sketch_sweep::sweep_morph(&profile, to.as_ref(), &path, thicken.as_ref(), &law)?;
    let world = target.as_ref().map(Item::world);
    let r = face::apply(tool, op, world.as_ref())?;
    tool_reply(r, target.as_ref(), op, enc, boolean::storage_mesh)
}

#[cfg(feature = "cad")]
fn sketch_snaps_op(req: &Value, files: FileLoader<'_>) -> Result<Value> {
    let frame: FaceFrame = field(req, "frame")?;
    let outline: Vec<Polygon> = field_or_default(req, "outline")?;
    let meshes: Vec<TriMesh> = items(req, "meshes", files)?.iter().map(Item::world).collect();
    let near: f64 = field_or(req, "nearMm", 0.01)?;
    to_value(&sketch::snaps(&frame.checked()?, &outline, &meshes, near))
}

#[cfg(feature = "cad")]
fn sketch_project_op(req: &Value, files: FileLoader<'_>) -> Result<Value> {
    let frame: FaceFrame = field(req, "frame")?;
    let source: sketch_project::Source = field(req, "source")?;
    let parts: Vec<sketch_project::Part> = items(req, "parts", files)?
        .into_iter()
        .map(|it| sketch_project::Part {
            mesh: it.mesh,
            transform: it.transform,
        })
        .collect();
    if parts.is_empty() {
        return Err(Error::invalid("parts", "needs at least one mesh"));
    }
    let loops = sketch_project::project(&parts, &frame.checked()?, &source)?;
    Ok(json!({ "loops": to_value(&loops)? }))
}

#[cfg(feature = "cad")]
fn sketch_offset_op(req: &Value) -> Result<Value> {
    let polys: Vec<Polygon> = if req.get("loops").is_some() {
        sketch::polygons(&loops(req)?)?
    } else {
        field(req, "polygons")?
    };
    let d: f64 = field(req, "distanceMm")?;
    let join: sketch::Join = field_or_default(req, "join")?;
    let out = sketch::offset(&polys, d, join)?;
    let area: f64 = out.iter().map(Polygon::area).sum();
    Ok(json!({ "polygons": to_value(&out)?, "areaMm2": area }))
}

#[cfg(feature = "cad")]
fn text_op(req: &Value, enc: MeshOut) -> Result<Value> {
    let text: String = field(req, "text")?;
    let height: f64 = field(req, "heightMm")?;
    if !(height.is_finite() && height > 0.0 && height <= 10_000.0) {
        return Err(Error::invalid("heightMm", "between 0 and 10000 mm"));
    }
    let opts: TextOptions = field_or_default(req, "options")?;
    let frame: FaceFrame = field_or(req, "frame", FaceFrame::bed([0.0, 0.0]))?;
    let font = font(req)?;
    let shape = outline::text_shape(&text, font.as_deref(), &opts)?;
    if shape.polygons.is_empty() {
        return Err(Error::invalid("text", "no visible characters"));
    }
    let m = build::extrude(&shape.polygons, &frame.checked()?, 0.0, height)?;
    let mut v = mesh_report(&m, enc);
    insert(&mut v, "min", json!(shape.min));
    insert(&mut v, "max", json!(shape.max));
    insert(&mut v, "missing", json!(shape.missing));
    Ok(v)
}

fn import_auto_op(req: &Value, enc: MeshOut, files: FileLoader<'_>) -> Result<Value> {
    let model = read_model(req, files)?;
    let opts: AutoOptions = field_or_default(req, "auto")?;
    let r = auto::auto_import(auto::objects_of(&model), &model.unit, &opts)?;
    let mut objects = Vec::with_capacity(r.objects.len());
    for o in &r.objects {
        let parts: Vec<Value> = o
            .parts
            .iter()
            .map(|p| {
                json!({
                    "name": p.name, "slot": p.slot, "color": p.color, "mesh": enc.mesh(&p.mesh),
                    "watertight": p.mesh.edge_report().is_watertight(),
                })
            })
            .collect();
        objects.push(json!({ "name": o.name, "parts": parts, "repair": to_value(&o.repair)?, "perShell": o.per_shell }));
    }
    let mut warnings = model.warnings.clone();
    warnings.extend(r.warnings.iter().cloned());
    Ok(json!({
        "name": model.name,
        "format": model.format,
        "objects": objects,
        "unit": to_value(&r.unit)?,
        "summary": r.summary,
        "warnings": warnings,
        "slotColors": model.slot_colors,
    }))
}

/// A part checked for faces that cross each other after the import showed it (the import itself can skip this with
/// `rebuildMaxTriangles` 0): `crossing`, and the rebuilt mesh when it was rebuilt.
fn self_crossing_op(req: &Value, enc: MeshOut, files: FileLoader<'_>) -> Result<Value> {
    let m = mesh_field(req, "mesh", files)?;
    let max: usize = field_or(
        req,
        "rebuildMaxTriangles",
        AutoOptions::default().rebuild_max_triangles,
    )?;
    let per_shell: bool = field_or(req, "perShell", true)?;
    Ok(match auto::self_crossing(&m, max, per_shell) {
        auto::SelfCrossing::None => json!({ "crossing": false }),
        auto::SelfCrossing::Fixed(r) => json!({ "crossing": true, "mesh": enc.mesh(&r) }),
        auto::SelfCrossing::Left => json!({ "crossing": true }),
    })
}

fn interference_op(req: &Value, files: FileLoader<'_>) -> Result<Value> {
    let a = item_field(req, "a", files)?.world();
    let b = item_field(req, "b", files)?.world();
    to_value(&interference::interference(&a, &b)?)
}

fn fit_op(req: &Value, files: FileLoader<'_>) -> Result<Value> {
    let opts: FitOptions = parse(req)?;
    // each mesh on its own, so a body keeps the mesh it came from
    let meshes: Vec<TriMesh> = if req.get("meshes").is_some() {
        items(req, "meshes", files)?.iter().map(Item::world).collect()
    } else {
        vec![item_field(req, "mesh", files)?.world()]
    };
    if meshes.is_empty() {
        return Err(Error::invalid("meshes", "needs at least one mesh"));
    }
    to_value(&fit::fit_check_items(&meshes, &opts)?)
}

#[cfg(feature = "cad")]
fn push_op(req: &Value, enc: MeshOut, files: FileLoader<'_>) -> Result<Value> {
    let it = item_field(req, "mesh", files)?;
    let triangle: u32 = field(req, "triangle")?;
    let at = field(req, "at")?;
    let d: f64 = field(req, "distanceMm")?;
    let opts: BooleanOptions = field_or_default(req, "options")?;
    let r = push::push_face(&it.world(), triangle, at, d, &opts)?;
    let mesh = boolean::storage_mesh(&it.to_local(&r.mesh)?)?;
    let mut v = mesh_report(&mesh, enc);
    insert(&mut v, "tool", enc.mesh(&r.tool));
    insert(&mut v, "operation", json!(r.operation));
    insert(&mut v, "report", to_value(&r.report)?);
    insert(&mut v, "moved", to_value(&r.moved)?);
    Ok(v)
}

#[cfg(feature = "cad")]
fn push_preview_op(req: &Value, enc: MeshOut) -> Result<Value> {
    let frame: FaceFrame = field(req, "frame")?;
    let outline: Vec<Polygon> = field(req, "outline")?;
    let d: f64 = field(req, "distanceMm")?;
    let (tool, op) = push::preview(&frame, &outline, d)?;
    Ok(json!({ "tool": enc.mesh(&tool), "operation": op }))
}

#[cfg(feature = "cad")]
fn edge_pick_op(req: &Value, files: FileLoader<'_>) -> Result<Value> {
    let it = item_field(req, "mesh", files)?;
    let triangle: u32 = field(req, "triangle")?;
    let at = field(req, "at")?;
    let world = it.world();
    // an exact solid's tessellation: its curved edges are picked too, for the kernel to round
    let exact: bool = req.get("exact").and_then(Value::as_bool).unwrap_or(false);
    let mut p = if exact {
        edge::pick_exact_edge(&world, triangle, at)?
    } else {
        edge::pick_edge(&world, triangle, at)?
    };
    // Every reference names its two faces by key too, so a history step finds it after an earlier step changes.
    p.edge = edge::keyed(&world, &p.edge);
    for e in &mut p.chain {
        *e = edge::keyed(&world, e);
    }
    for l in &mut p.ring {
        l.edge = edge::keyed(&world, &l.edge);
    }
    to_value(&p)
}

#[cfg(feature = "holes")]
fn hole_find_op(req: &Value, files: FileLoader<'_>) -> Result<Value> {
    let it = item_field(req, "mesh", files)?;
    let at = field(req, "at")?;
    // a triangle of the hole's wall, or a point on its axis line and the axis
    if req.get("triangle").is_none() && req.get("axis").is_some() {
        return to_value(&hole::find_on_axis(&it.world(), at, field(req, "axis")?)?);
    }
    let triangle: u32 = field(req, "triangle")?;
    to_value(&hole::find(&it.world(), triangle, at)?)
}

#[cfg(feature = "holes")]
fn hole_apply_op(req: &Value, enc: MeshOut, files: FileLoader<'_>) -> Result<Value> {
    let it = item_field(req, "mesh", files)?;
    let h: Hole = field(req, "hole")?;
    let spec: HoleSpec = field(req, "spec")?;
    let opts: BooleanOptions = field_or_default(req, "options")?;
    let (m, r) = hole::apply(&it.world(), &h, &spec, &opts)?;
    let mut v = mesh_report(&it.to_local(&m)?, enc);
    insert(&mut v, "report", to_value(&r)?);
    Ok(v)
}

/// The body hollowed to `wallMm` with the faces at `open` (world points and normals) left open.
#[cfg(feature = "shell")]
fn shell_op(req: &Value, enc: MeshOut, files: FileLoader<'_>) -> Result<Value> {
    let it = item_field(req, "mesh", files)?;
    let open: Vec<OpenFace> = field_or_default(req, "open")?;
    let wall: f64 = field(req, "wallMm")?;
    let opts: BooleanOptions = field_or_default(req, "options")?;
    let made = made_faces(req, &it);
    let (mut m, mut r) = shell::shell_made(&it.world(), made.as_ref(), &open, wall, &opts)?;
    // a cavity that crosses itself takes the robust cut, which leaves slivers and triangles with no area on the
    // wall's flat patches: they go as a boolean's do. Its flat faces are not filled again, so a clean result stays
    // as it was
    if let Some(clean) = crate::remesh::drop_slivers(&m) {
        let volume = clean.volume();
        r.volume_change_mm3 += volume - m.volume();
        r.boolean.volume_mm3 = volume;
        r.boolean.triangles = clean.triangles.len();
        m = clean;
    }
    let m = shell_stored(&it.to_local(&m)?, wall)?;
    let mut v = mesh_report(&m, enc);
    insert(&mut v, "report", to_value(&r)?);
    Ok(v)
}

/// The faces a part's mesh came with but no keys for (the faces the step that made the body gave it), placed as
/// the part is. The mesh itself has the faces found on it (`faces::base_keys`), so a saved reference still names
/// the face it named; these are only what its surfaces were made as.
#[cfg(feature = "shell")]
fn made_faces(req: &Value, it: &Item) -> Option<crate::faces::Faces> {
    let v = req.get("mesh")?;
    let f = v.get("mesh").unwrap_or(v).get("faces")?;
    let f: crate::faces::Faces = serde_json::from_value(f.clone()).ok()?;
    if !f.keys.is_empty() || f.ids.len() != it.mesh.triangles.len() {
        return None;
    }
    Some(if it.transform == IDENTITY {
        f
    } else {
        f.transformed(&it.transform)
    })
}

/// [`boolean::storage_mesh`] for a shell, refused at the shell with what it can change: its wall
#[cfg(feature = "shell")]
fn shell_stored(mesh: &TriMesh, wall: f64) -> Result<TriMesh> {
    boolean::stored_in(mesh, "shell", |reason| {
        let what = match reason {
            "collapsed triangles" => "it would keep triangles too thin to store".to_owned(),
            "intersecting faces" => "its inner faces would cross once stored".to_owned(),
            other => format!("it would not store cleanly ({other})"),
        };
        format!(
            "a {wall} mm wall does not work on this body, since {what}; try a wall a little thinner or thicker"
        )
    })
}

/// The round surface under a pick, with the size that suits it and every size there is.
#[cfg(feature = "threads")]
fn thread_find_op(req: &Value, files: FileLoader<'_>) -> Result<Value> {
    let it = item_field(req, "mesh", files)?;
    let triangle: u32 = field(req, "triangle")?;
    let at = field(req, "at")?;
    let t = thread::find(&it.world(), triangle, at)?;
    let mut v = to_value(&t)?;
    insert(&mut v, "suggested", json!(thread::suggest(&t)));
    let sizes: Vec<Value> = thread::ISO_COARSE
        .iter()
        .map(|(name, major, pitch)| json!({ "name": name, "majorMm": major, "pitchMm": pitch }))
        .collect();
    insert(&mut v, "sizes", Value::Array(sizes));
    Ok(v)
}

#[cfg(feature = "threads")]
fn thread_apply_op(req: &Value, enc: MeshOut, files: FileLoader<'_>) -> Result<Value> {
    let it = item_field(req, "mesh", files)?;
    let target: ThreadTarget = field(req, "thread")?;
    let spec: ThreadSpec = field(req, "spec")?;
    let opts: BooleanOptions = field_or_default(req, "options")?;
    let (m, r) = thread::apply(&it.world(), &target, &spec, &opts)?;
    let mut v = mesh_report(&it.to_local(&m)?, enc);
    insert(&mut v, "report", to_value(&r)?);
    Ok(v)
}

#[cfg(feature = "cad")]
fn edge_profile(req: &Value, fillet: bool) -> Result<edge::Profile> {
    if fillet {
        let radius: f64 = field(req, "radiusMm")?;
        let tolerance: f64 = field_or(req, "toleranceMm", edge::DEFAULT_TOLERANCE_MM)?;
        Ok(edge::Profile::Fillet { radius, tolerance })
    } else {
        let d1: f64 = field(req, "distanceMm")?;
        let d2: f64 = field_or(req, "distance2Mm", d1)?;
        Ok(edge::Profile::Chamfer { d1, d2 })
    }
}

#[cfg(feature = "cad")]
fn edge_op(req: &Value, enc: MeshOut, files: FileLoader<'_>, fillet: bool) -> Result<Value> {
    let it = item_field(req, "mesh", files)?;
    let edges: Vec<edge::EdgeRef> = field(req, "edges")?;
    let profile = edge_profile(req, fillet)?;
    let opts: BooleanOptions = field_or_default(req, "options")?;
    let all: bool = field_or(req, "allOrNothing", true)?;
    let r = edge::apply_some(&it.world(), &edges, profile, &opts, !all)?;
    let mut v = mesh_report(&it.to_local(&r.mesh)?, enc);
    insert(&mut v, "report", to_value(&r.report)?);
    insert(&mut v, "edges", to_value(&r.edges)?);
    insert(&mut v, "corners", to_value(&r.corners)?);
    insert(&mut v, "refs", to_value(&r.refs)?);
    insert(&mut v, "notes", to_value(&r.notes)?);
    // only a call that may leave edges out says which it did
    if !all {
        insert(&mut v, "skipped", to_value(&r.skipped)?);
    }
    Ok(v)
}

#[cfg(feature = "cad")]
fn edge_preview_op(req: &Value, enc: MeshOut, files: FileLoader<'_>, fillet: bool) -> Result<Value> {
    let it = item_field(req, "mesh", files)?;
    let edges: Vec<edge::EdgeRef> = field(req, "edges")?;
    let profile = edge_profile(req, fillet)?;
    let all: bool = field_or(req, "allOrNothing", true)?;
    let (cut, join, skipped) = edge::preview_some(&it.world(), &edges, profile, !all)?;
    let mut v = json!({ "cut": enc.mesh(&cut), "join": enc.mesh(&join) });
    if !all {
        insert(&mut v, "skipped", to_value(&skipped)?);
    }
    Ok(v)
}

#[cfg(feature = "cad")]
fn sketch_corner_op(req: &Value, fillet: bool) -> Result<Value> {
    let lps = loops(req)?;
    let corners: Vec<sketch_corner::CornerRef> = field(req, "corners")?;
    let cut = if fillet {
        sketch_corner::CornerCut::Fillet(field(req, "radiusMm")?)
    } else {
        let d1: f64 = field(req, "distanceMm")?;
        sketch_corner::CornerCut::Chamfer(d1, field_or(req, "distance2Mm", d1)?)
    };
    to_value(&sketch_corner::corners(&lps, &corners, cut)?)
}

// points, entities and constraints at the top level, an optional drag beside them
#[cfg(feature = "cad")]
fn sketch_solve_op(req: &Value) -> Result<Value> {
    let s: sketch_solve::Sketch = parse(req)?;
    to_value(&sketch_solve::solve(&s, field_or(req, "drag", None)?)?)
}

// trim, extend, mirror and pattern: loops in, loops out with where each came from
#[cfg(feature = "cad")]
fn sketch_edit_op(req: &Value, op: &str) -> Result<Value> {
    let l = loops(req)?;
    let out = match op {
        "trim" => sketch_edit::trim(&l, field(req, "loop")?, field(req, "segment")?, field(req, "at")?)?,
        "extend" => sketch_edit::extend(&l, field(req, "loop")?, field(req, "end")?)?,
        "mirror" => {
            let axis: Value = field(req, "axis")?;
            sketch_edit::mirror(
                &l,
                &field::<Vec<usize>>(req, "pick")?,
                field(&axis, "point")?,
                field(&axis, "direction")?,
            )?
        }
        _ => sketch_edit::pattern(&l, &field::<Vec<usize>>(req, "pick")?, parse(req)?)?,
    };
    to_value(&out)
}

#[cfg(all(test, feature = "cad", feature = "holes"))]
mod tests {
    use crate::build;
    use crate::fm::Fm as _;
    use crate::json::{MeshOut, base64_encode, call};
    use serde_json::{Value, json};

    fn run(op: &str, req: &Value) -> Value {
        serde_json::from_str(&call(op, &req.to_string()).unwrap_or_else(|e| panic!("{op}: {e}"))).unwrap()
    }

    fn cube(min: [f64; 3], s: f64) -> Value {
        MeshOut::Flat.mesh(&build::box_mesh(min, [min[0] + s, min[1] + s, min[2] + s]))
    }

    fn translate(d: [f64; 3]) -> Value {
        json!([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, d[0], d[1], d[2], 1])
    }

    #[test]
    fn boolean_in_the_first_items_frame() {
        let req = json!({
            "op": "difference",
            "a": [{ "mesh": cube([0.0; 3], 10.0), "transform": translate([100.0, 0.0, 0.0]) }],
            "b": { "mesh": cube([0.0; 3], 10.0), "transform": translate([105.0, 5.0, 5.0]) },
        });
        let out = run("boolean", &req);
        assert!(
            (out["volumeMm3"].as_f64().unwrap() - 875.0).abs() < 1e-6,
            "{}",
            out["volumeMm3"]
        );
        assert_eq!(out["watertight"], true);
        assert!(out["bounds"]["min"][0].as_f64().unwrap().abs() < 1e-6);
        assert_eq!(out["report"]["shells"], 1);
        let err = call(
            "boolean",
            &json!({ "op": "difference", "a": [cube([0.0; 3], 1.0)] }).to_string(),
        );
        assert!(err.is_err());
    }

    #[test]
    fn faces_go_in_and_come_out_when_asked() {
        let tagged = |min: [f64; 3], s: f64| {
            MeshOut::FlatFaces.mesh(&build::box_mesh(min, [min[0] + s, min[1] + s, min[2] + s]))
        };
        assert_eq!(
            tagged([0.0; 3], 1.0)["faces"]["table"].as_array().unwrap().len(),
            6
        );
        let req = |with: bool| {
            json!({
                "op": "difference",
                "a": [{ "mesh": tagged([0.0; 3], 10.0), "transform": translate([100.0, 0.0, 0.0]) }],
                "b": { "mesh": tagged([3.0, 3.0, 2.0], 4.0), "transform": translate([100.0, 0.0, 5.0]) },
                "withFaces": with,
            })
        };
        let out = run("boolean", &req(true));
        // The block's six sides, the pocket's four walls and its floor, in the first item's frame.
        let faces = &out["mesh"]["faces"];
        assert_eq!(faces["table"].as_array().unwrap().len(), 11, "{faces}");
        assert_eq!(
            faces["ids"].as_array().unwrap().len() * 3,
            out["mesh"]["indices"].as_array().unwrap().len()
        );
        let floor = faces["table"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| {
                s["kind"] == "plane"
                    && s["normal"][2].as_f64().unwrap() > 0.5
                    && s["offset"].as_f64().unwrap() < 9.0
            })
            .unwrap();
        assert!((floor["offset"].as_f64().unwrap() - 7.0).abs() < 1e-6, "{floor}");
        assert!(run("boolean", &req(false))["mesh"].get("faces").is_none());
    }

    #[test]
    fn faces_that_do_not_fit_their_mesh_are_found_again() {
        let mut stale = MeshOut::FlatFaces.mesh(&build::box_mesh([0.0; 3], [10.0; 3]));
        // The caller moved the box without its faces.
        let moved: Vec<f64> = stale["positions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap() + 3.0)
            .collect();
        stale["positions"] = json!(moved);
        let mut short = MeshOut::FlatFaces.mesh(&build::box_mesh([0.0; 3], [10.0; 3]));
        short["faces"]["ids"].as_array_mut().unwrap().pop();
        for (mesh, right) in [(stale, 13.0), (short, 10.0)] {
            let out = run(
                "boolean",
                &json!({ "op": "union", "a": [mesh], "withFaces": true }),
            );
            let table = out["mesh"]["faces"]["table"].as_array().unwrap().clone();
            assert_eq!(table.len(), 6, "{table:?}");
            let side = table
                .iter()
                .find(|s| s["normal"][0].as_f64().unwrap() > 0.5)
                .unwrap();
            assert!((side["offset"].as_f64().unwrap() - right).abs() < 1e-6, "{side}");
        }
    }

    #[cfg(feature = "shell")]
    #[test]
    fn a_box_shelled_open_at_the_top_through_the_worker() {
        let m = build::box_mesh([0.0; 3], [40.0, 30.0, 20.0]);
        let item = json!({ "mesh": MeshOut::Flat.mesh(&m), "transform": translate([100.0, 0.0, 0.0]) });
        let out = run(
            "shell",
            &json!({ "mesh": item, "open": [{ "at": [105.0, 5.0, 20.0], "normal": [0, 0, 1] }], "wallMm": 2 }),
        );
        assert_eq!(out["watertight"], true);
        assert_eq!(out["report"]["exact"], true);
        assert_eq!(out["report"]["openFaces"], 1);
        let want = 40.0 * 30.0 * 20.0 - 36.0 * 26.0 * 18.0;
        assert!(
            (out["volumeMm3"].as_f64().unwrap() - want).abs() < 1e-3,
            "{}",
            out["volumeMm3"]
        );
        // In the item's own frame, as other ops reply.
        assert!(out["bounds"]["min"][0].as_f64().unwrap().abs() < 1e-6);
    }

    /// A half hull extruded with its plane faces, sent with them but no keys as a replay sends a new body, placed by
    /// a quarter turn and a move: the shell reads its planes, and the keys stay the ones found on the mesh.
    #[cfg(feature = "shell")]
    #[test]
    fn a_new_body_shelled_with_the_faces_it_was_made_with_through_the_worker() {
        let f = crate::vec3::Frame {
            origin: [0.0; 3],
            u: [0.0, 1.0, 0.0],
            v: [0.0, 0.0, 1.0],
            w: [1.0, 0.0, 0.0],
        };
        let outline = vec![
            [0.0, 30.0],
            [0.0, 8.0],
            [3.0, 3.0],
            [8.0, 0.5],
            [15.0, 0.0],
            [22.0, 2.0],
            [25.0, 8.0],
            [25.0, 30.0],
        ];
        let hull = build::extrude(&[crate::poly2d::Polygon::simple(outline)], &f, 0.0, 120.0).unwrap();
        assert!(hull.faces.as_ref().is_some_and(|f| f.keys.is_empty()));
        let turned = [
            0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 5.0, -3.0, 2.0, 1.0,
        ];
        // the top and the centerline (local y 0, facing -y), in world: a quarter turn takes local -y to world +x
        let open = json!([{ "at": [5.0 - 12.5, -3.0 + 60.0, 32.0], "normal": [0, 0, 1] }, { "at": [5.0, -3.0 + 60.0, 22.0], "normal": [1, 0, 0] }]);
        let ask = |mesh: Value| {
            run(
                "shell",
                &json!({ "mesh": { "mesh": mesh, "transform": turned }, "open": open, "wallMm": 1.5, "keySalt": 9, "withFaces": true }),
            )
        };
        let voxel = ask(MeshOut::Flat.mesh(&hull));
        let exact = ask(MeshOut::FlatFaces.mesh(&hull));
        assert_eq!(voxel["report"]["exact"], false);
        assert_eq!(exact["report"]["exact"], true, "{}", exact["report"]);
        assert_eq!(exact["report"]["openFaces"], 2);
        assert_eq!(exact["report"]["openKeys"], voxel["report"]["openKeys"]);
        assert!(
            exact["triangles"].as_u64().unwrap() < 1000,
            "{}",
            exact["triangles"]
        );
        let (a, b) = (
            exact["volumeMm3"].as_f64().unwrap(),
            voxel["volumeMm3"].as_f64().unwrap(),
        );
        assert!((a - b).abs() < 0.02 * b, "{a} vs {b}");
        // the outside keeps the keys found on the mesh, where the voxel wall keeps none
        let mut found = hull.clone();
        found.faces = None;
        crate::faces::with_key_salt(Some(9), || crate::faces::base_keys(&mut found));
        let base = found.faces.unwrap().keys;
        let kept = |v: &Value| {
            let mut k: Vec<u64> = v["mesh"]["faces"]["keys"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_u64)
                .filter(|k| base.contains(k))
                .collect();
            k.sort_unstable();
            k.dedup();
            k
        };
        let mut all = base.clone();
        all.sort_unstable();
        assert_eq!(kept(&exact), all);
        assert!(kept(&voxel).is_empty());
    }

    #[cfg(feature = "threads")]
    #[test]
    fn a_rod_found_and_threaded_through_the_worker() {
        let f = crate::vec3::Frame::WORLD;
        let m = build::cylinder(&f, 4.0, 0.0, 20.0, 64);
        let t = m
            .triangles
            .iter()
            .position(|&t| m.normal(t)[2].abs() < 1e-6)
            .unwrap();
        let c = m.corners(m.triangles[t]);
        let item = json!({ "mesh": MeshOut::Flat.mesh(&m), "transform": translate([100.0, 0.0, 0.0]) });
        let at = [c[0][0] + 100.0, c[0][1], 19.0];
        let found = run("thread.find", &json!({ "mesh": item, "triangle": t, "at": at }));
        assert_eq!(found["internal"], false);
        assert_eq!(found["suggested"], "M8");
        assert_eq!(found["sizes"].as_array().unwrap().len(), 11);
        assert_eq!(
            found["sizes"][4],
            json!({ "name": "M8", "majorMm": 8.0, "pitchMm": 1.25 })
        );
        assert!(
            (found["start"][0].as_f64().unwrap() - 100.0).abs() < 1e-6,
            "{found}"
        );
        let out = run(
            "thread.apply",
            &json!({ "mesh": item, "thread": found, "spec": { "size": "M8", "clearanceMm": 0.1 } }),
        );
        assert_eq!(out["watertight"], true);
        assert_eq!(out["report"]["size"], "M8");
        assert!((out["report"]["maxLayerMm"].as_f64().unwrap() - 0.3125).abs() < 1e-9);
        // In the item's own frame, as other ops reply.
        assert!(
            (out["bounds"]["min"][0].as_f64().unwrap() + 3.9).abs() < 0.01,
            "{}",
            out["bounds"]
        );
    }

    /// a box stored as a part is: f32 corners, placed by `at`
    #[allow(clippy::cast_possible_truncation, reason = "parts are stored as f32")]
    fn stored_box(min: [f64; 3], max: [f64; 3], at: [f64; 3]) -> Value {
        let f = |p: [f64; 3]| p.map(|v| f64::from(v as f32));
        json!({ "mesh": MeshOut::Flat.mesh(&build::box_mesh(f(min), f(max))), "transform": translate(at) })
    }

    /// a round pin joined out of the box's end face at `x`, drawn where the face is, not where its f32 copy is
    fn pin_on_end(x: f64, at: [f64; 3], diameter: f64, length: f64) -> crate::Result<Value> {
        let req = json!({
            "frame": { "origin": [x + at[0], at[1], 13.0 + at[2]], "normal": [1, 0, 0], "u": [0, 1, 0], "v": [0, 0, 1] },
            "shape": { "type": "circle", "diameterMm": diameter }, "placement": {},
            "spec": { "distanceMm": length, "extent": "oneSide", "operation": "join" },
            "target": stored_box([0.0, -10.0, 0.0], [x, 10.0, 26.0], at),
        });
        call("shape.extrude", &req.to_string()).map(|t| serde_json::from_str(&t).unwrap())
    }

    #[test]
    fn a_pin_started_on_a_stored_face_joins_however_its_coordinate_rounds_and_wherever_the_part_is() {
        // 54.8, 70.2 and 30.3 are stored a little low, 39.4 and 60.7 a little high, 24 and 101 exactly
        for x in [54.8, 70.2, 30.3, 39.4, 60.7, 24.0, 101.0] {
            let volumes: Vec<f64> = [[0.0, 0.0, 0.0], [100.3, -40.7, 0.0], [237.15, 12.6, 3.3]]
                .iter()
                .map(|&at| {
                    let out = pin_on_end(x, at, 6.0, 10.0)
                        .unwrap_or_else(|e| panic!("pin at x {x}, part at {at:?}: {e}"));
                    assert_eq!(out["shells"], 1, "pin at x {x}, part at {at:?}");
                    out["volumeMm3"].as_f64().unwrap()
                })
                .collect();
            assert!(
                volumes.iter().all(|&v| (v - volumes[0]).abs() <= 1e-9 * v),
                "pin at x {x}: {volumes:?}"
            );
        }
    }

    #[test]
    fn the_flexi_fish_tail_pin_joins_its_body() {
        // the creative eval's flexi-fish, step 18: a 4 mm pin on a face stored at 70.19999695 in a part placed at
        // 31.8 mm, drawn at 70.2
        let out = pin_on_end(70.2, [31.800_003_051_757_812, 90.0, 0.0], 4.0, 6.0).unwrap();
        assert_eq!(out["shells"], 1);
    }

    /// one f32 spacing at `v`, and `v` as an f32 keeps it
    #[allow(clippy::cast_possible_truncation, reason = "parts are stored as f32")]
    fn f32_at(v: f64) -> (f64, f64) {
        let f = v as f32;
        (
            f64::from(f),
            f64::from(f32::from_bits(f.to_bits() + 1)) - f64::from(f),
        )
    }

    const PLACES: [[f64; 3]; 3] = [[0.0, 0.0, 0.0], [100.3, -40.7, 0.0], [237.15, 12.6, 3.3]];

    fn extruded(req: &Value) -> crate::Result<Value> {
        call("shape.extrude", &req.to_string()).map(|t| serde_json::from_str(&t).unwrap())
    }

    /// a block joined out of a box's end face at x 18.4, its top at `z` beside the box's top at `top`
    fn block_beside_top(top: f64, z: f64, at: [f64; 3]) -> crate::Result<Value> {
        extruded(&json!({
            "frame": { "origin": [18.4 + at[0], at[1], at[2]], "normal": [1, 0, 0], "u": [0, 1, 0], "v": [0, 0, 1] },
            "shape": { "type": "rectangle", "widthMm": 20, "heightMm": z - 10.0 },
            "placement": { "center": [23.5, 10.0 + (z - 10.0) / 2.0] },
            "spec": { "distanceMm": 43.2, "extent": "oneSide", "operation": "join" },
            "target": stored_box([0.0, 0.0, 0.0], [18.4, 47.0, top], at),
        }))
    }

    /// a disc 0.8 mm thick each way about `mid`, over a box whose top is at `top`
    fn disc_over_top(top: f64, mid: f64, at: [f64; 3]) -> crate::Result<Value> {
        extruded(&json!({
            "frame": { "origin": [20.0 + at[0], 20.0 + at[1], mid + at[2]], "normal": [0, 0, 1], "u": [1, 0, 0], "v": [0, 1, 0] },
            "shape": { "type": "circle", "diameterMm": 16 }, "placement": {},
            "spec": { "distanceMm": 0.8, "extent": "symmetric", "operation": "join" },
            "target": stored_box([0.0, 0.0, 0.0], [40.0, 40.0, top], at),
        }))
    }

    /// a 60 mm slat started at `z` across a 40 mm box whose top is at `top`, so it hangs 20 mm past the box
    fn slat_on_top(top: f64, z: f64, at: [f64; 3]) -> crate::Result<Value> {
        extruded(&json!({
            "frame": { "origin": [at[0], 36.0 + at[1], z + at[2]], "normal": [0, 0, 1], "u": [1, 0, 0], "v": [0, 1, 0] },
            "shape": { "type": "rectangle", "widthMm": 60, "heightMm": 5 }, "placement": { "center": [20, 2.5] },
            "spec": { "distanceMm": 3.5, "extent": "oneSide", "operation": "join" },
            "target": stored_box([0.0, 0.0, 0.0], [40.0, 40.0, top], at),
        }))
    }

    /// every placement joins into one body of one volume
    fn joins_everywhere(what: &str, run: impl Fn([f64; 3]) -> crate::Result<Value>) {
        let volumes: Vec<f64> = PLACES
            .iter()
            .map(|&at| {
                let out = run(at).unwrap_or_else(|e| panic!("{what}, part at {at:?}: {e}"));
                assert_eq!(out["shells"], 1, "{what}, part at {at:?}");
                out["volumeMm3"].as_f64().unwrap()
            })
            .collect();
        assert!(
            volumes.iter().all(|&v| (v - volumes[0]).abs() <= 1e-9 * v),
            "{what}: {volumes:?}"
        );
    }

    #[test]
    fn a_block_whose_side_is_flush_with_a_stored_face_joins() {
        // 70.2 is stored a little low and 30.3 a little high: the block's top, drawn at the true height, misses the
        // box top's f32 copy by a fraction of a spacing
        for top in [70.2, 30.3] {
            joins_everywhere(&format!("block beside a top at {top}"), |at| {
                block_beside_top(top, top, at)
            });
        }
    }

    #[test]
    fn a_symmetric_disc_whose_end_lands_on_a_stored_face_joins() {
        for top in [6.2, 54.8] {
            joins_everywhere(&format!("disc on a top at {top}"), |at| {
                disc_over_top(top, top + 0.8, at)
            });
        }
        // an end drawn 0.3 spacing into the stored top
        let (stored, spacing) = f32_at(6.2);
        joins_everywhere("disc 0.3 spacing into a top at 6.2", |at| {
            disc_over_top(6.2, stored + 0.8 - 0.3 * spacing, at)
        });
    }

    #[test]
    fn a_slat_started_on_a_stored_face_it_hangs_past_joins() {
        for top in [54.1, 70.2] {
            joins_everywhere(&format!("slat on a top at {top}"), |at| slat_on_top(top, top, at));
        }
    }

    #[test]
    fn a_tool_off_a_stored_face_by_more_than_its_rounding_stays_where_it_was_asked() {
        for k in [0.6, 3.0, 300.0] {
            for &at in &PLACES {
                let (stored, spacing) = f32_at(6.2);
                let disc = disc_over_top(6.2, stored + k * spacing + 0.8, at).unwrap();
                assert_eq!(disc["shells"], 2, "disc {k} spacings above, part at {at:?}");
                let (stored, spacing) = f32_at(54.1);
                let slat = slat_on_top(54.1, stored + k * spacing, at).unwrap();
                assert_eq!(slat["shells"], 2, "slat {k} spacings above, part at {at:?}");
                // the block's top is a side of the tool: it keeps the height it was drawn at
                let (stored, spacing) = f32_at(70.2);
                let z = stored + k * spacing;
                let block = block_beside_top(70.2, z, at).unwrap();
                let top = block["bounds"]["max"][2].as_f64().unwrap();
                assert!(
                    (top - z).abs() < 0.5 * spacing,
                    "block {k} spacings above, part at {at:?}: top {top} for {z}"
                );
            }
        }
    }

    #[test]
    fn a_pattern_of_holes_in_one_extrude_call() {
        let m = build::box_mesh([0.0; 3], [60.0, 40.0, 5.0]);
        let item = json!({ "mesh": MeshOut::Flat.mesh(&m), "transform": translate([100.0, 0.0, 0.0]) });
        let frame =
            json!({ "origin": [130.0, 20.0, 5.0], "normal": [0, 0, 1], "u": [1, 0, 0], "v": [0, 1, 0] });
        let req = |pattern: Value| {
            json!({ "frame": frame, "shape": { "type": "circle", "diameterMm": 4 }, "placement": { "center": [-20, -10] },
                "spec": { "distanceMm": 5, "operation": "cut" }, "target": item, "pattern": pattern })
        };
        let one = 12_000.0
            - run("shape.extrude", &req(Value::Null))["volumeMm3"]
                .as_f64()
                .unwrap();
        let out = run(
            "shape.extrude",
            &req(json!({ "kind": "linear", "count": 3, "stepMm": [20, 0], "count2": 2, "step2Mm": [0, 20] })),
        );
        assert_eq!(out["watertight"], true);
        let removed = 12_000.0 - out["volumeMm3"].as_f64().unwrap();
        assert!((removed - 6.0 * one).abs() < 1e-3, "{removed} vs {}", 6.0 * one);
        let bad = call(
            "shape.extrude",
            &req(json!({ "kind": "spiral", "count": 3 })).to_string(),
        )
        .unwrap_err()
        .to_string();
        assert!(bad.contains("pattern"), "{bad}");
    }

    #[test]
    fn a_hole_found_and_made_smaller_through_the_worker() {
        let plate = build::box_mesh([0.0; 3], [30.0, 20.0, 5.0]);
        let f = crate::vec3::Frame {
            origin: [15.0, 10.0, 0.0],
            ..crate::vec3::Frame::WORLD
        };
        let bore = build::cylinder(&f, 3.0, -1.0, 6.0, 48);
        let m = crate::boolean::boolean(
            &[plate],
            &[bore],
            crate::boolean::BoolOp::Difference,
            &crate::boolean::BooleanOptions::default(),
        )
        .unwrap()
        .0;
        let t = m
            .triangles
            .iter()
            .position(|&t| {
                let c = m.corners(t);
                m.normal(t)[2].abs() < 1e-6 && c.iter().all(|p| (p[0] - 15.0).m_hypot(p[1] - 10.0) < 3.5)
            })
            .unwrap();
        let c = m.corners(m.triangles[t]);
        let at = [c[0][0], c[0][1], 4.9];
        let item = json!({ "mesh": MeshOut::Flat.mesh(&m), "transform": translate([100.0, 0.0, 0.0]) });
        let world_at = [at[0] + 100.0, at[1], at[2]];
        let found = run(
            "hole.find",
            &json!({ "mesh": item, "triangle": t, "at": world_at }),
        );
        assert_eq!(found["through"], true);
        assert!(
            (found["diameterMm"].as_f64().unwrap() - 6.0).abs() < 1e-6,
            "{found}"
        );
        assert!(
            (found["entry"][0].as_f64().unwrap() - 115.0).abs() < 1e-6,
            "{found}"
        );
        let out = run(
            "hole.apply",
            &json!({ "mesh": item, "hole": found, "spec": { "diameterMm": 3.4 } }),
        );
        assert_eq!(out["watertight"], true);
        let hole = std::f64::consts::PI * 1.7 * 1.7 * 5.0;
        assert!(
            (out["volumeMm3"].as_f64().unwrap() - (3000.0 - hole)).abs() < 0.02 * hole,
            "{}",
            out["volumeMm3"]
        );
        // In the item's own frame, as other ops reply.
        assert!(out["bounds"]["min"][0].as_f64().unwrap().abs() < 1e-6);
    }

    #[test]
    fn array_transforms_and_merge() {
        let req = json!({
            "mesh": { "mesh": cube([0.0; 3], 10.0), "transform": translate([0.0, 0.0, 0.0]) },
            "spec": { "kind": "linear", "count": 3, "step": [8, 0, 0] },
            "merge": true,
        });
        let out = run("array", &req);
        assert_eq!(out["count"], 3);
        assert_eq!(out["overlapping"], true);
        assert_eq!(out["transforms"][2][12], 16.0);
        assert!((out["volumeMm3"].as_f64().unwrap() - 2600.0).abs() < 1e-6);
        assert_eq!(out["shells"], 1);
    }

    #[test]
    fn measure_a_moved_part() {
        let mesh = json!({ "mesh": cube([0.0; 3], 10.0), "transform": translate([20.0, 0.0, 0.0]) });
        let top = run(
            "measure.feature",
            &json!({ "mesh": mesh, "pick": { "triangle": 2, "at": [25.0, 5.0, 10.0] } }),
        );
        assert_eq!(top["feature"]["kind"], "plane", "{top}");
        let bottom = run(
            "measure.feature",
            &json!({ "mesh": mesh, "pick": { "triangle": 0, "at": [25.0, 5.0, 0.0] } }),
        );
        let m = run("measure", &json!({ "a": top["feature"], "b": bottom["feature"] }));
        assert!((m["distanceMm"].as_f64().unwrap() - 10.0).abs() < 1e-9, "{m}");
    }

    #[test]
    fn face_pick_and_cut_a_hole() {
        let mesh = json!({ "mesh": cube([0.0; 3], 20.0), "transform": translate([50.0, 0.0, 0.0]) });
        let pick = run(
            "face.pick",
            &json!({ "mesh": mesh, "triangle": 2, "at": [60.0, 10.0, 20.0] }),
        );
        assert!((pick["areaMm2"].as_f64().unwrap() - 400.0).abs() < 1e-9);
        let out = run(
            "shape.extrude",
            &json!({
                "frame": pick["frame"],
                "shape": { "type": "circle", "diameterMm": 6.0 },
                "spec": { "distanceMm": 5.0, "operation": "cut" },
                "target": mesh,
            }),
        );
        assert_eq!(out["frame"], "target");
        assert_eq!(out["watertight"], true);
        let removed = 8000.0 - out["volumeMm3"].as_f64().unwrap();
        assert!(
            (removed - std::f64::consts::PI * 9.0 * 5.0).abs() < 1.0,
            "{removed}"
        );
        assert!(out["bounds"]["max"][0].as_f64().unwrap() < 20.0 + 1e-6);
        let prof = run(
            "shape.profile",
            &json!({ "shape": { "type": "slot", "lengthMm": 20.0, "widthMm": 6.0 } }),
        );
        assert_eq!(prof["polygons"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn push_a_moved_face_and_preview() {
        let mesh = json!({ "mesh": cube([0.0; 3], 20.0), "transform": translate([50.0, 0.0, 0.0]) });
        let pick = run(
            "face.pick",
            &json!({ "mesh": mesh, "triangle": 2, "at": [60.0, 10.0, 20.0] }),
        );
        let pre = run(
            "face.push.preview",
            &json!({ "frame": pick["frame"], "outline": pick["outline"], "distanceMm": 5.0 }),
        );
        assert_eq!(pre["operation"], "join");
        let out = run(
            "face.push",
            &json!({ "mesh": mesh, "triangle": 2, "at": [60.0, 10.0, 20.0], "distanceMm": 5.0 }),
        );
        assert_eq!(out["watertight"], true);
        assert!((out["volumeMm3"].as_f64().unwrap() - 10_000.0).abs() < 1e-6);
        assert!(out["bounds"]["min"][0].as_f64().unwrap().abs() < 1e-6);
        assert!((out["bounds"]["max"][2].as_f64().unwrap() - 25.0).abs() < 1e-6);
        assert!((out["moved"]["distanceMm"].as_f64().unwrap() - 5.0).abs() < 1e-12);
        let err = call(
            "face.push",
            &json!({ "mesh": mesh, "triangle": 2, "at": [60.0, 10.0, 20.0], "distanceMm": 0 }).to_string(),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("must not be zero"), "{err}");
    }

    #[test]
    fn sketch_check_extrude_revolve_offset_and_snaps() {
        let l = json!([
            { "start": [-10, -5], "segments": [
                { "type": "line", "lengthMm": 20, "angleDeg": 0 },
                { "type": "arc", "radiusMm": 5, "sweepDeg": 180 },
                { "type": "line", "lengthMm": 20, "angleDeg": 180 },
                { "type": "arc", "radiusMm": 5, "sweepDeg": 180 },
            ]},
            { "type": "circle", "center": [0, 0], "diameterMm": 4 },
        ]);
        let c = run("sketch.check", &json!({ "loops": l }));
        assert_eq!(c["ok"], true, "{c}");
        assert_eq!(c["loops"][1]["role"], "hole");
        let mesh = json!({ "mesh": cube([0.0; 3], 40.0), "transform": translate([0.0, 0.0, 0.0]) });
        let pick = run(
            "face.pick",
            &json!({ "mesh": mesh, "triangle": 2, "at": [20.0, 20.0, 40.0] }),
        );
        let out = run(
            "shape.extrude",
            &json!({
                "frame": pick["frame"], "shape": { "type": "sketch", "loops": l },
                "spec": { "distanceMm": 3.0, "operation": "cut", "taperDeg": 5.0 }, "target": mesh,
            }),
        );
        assert_eq!(out["watertight"], true);
        assert!(
            out["report"]["volumeChangeMm3"].as_f64().unwrap() < -100.0,
            "{}",
            out["report"]
        );
        let bad = json!([{ "points": [[0, 0], [10, 10], [10, 0], [0, 10]] }]);
        let err = call(
            "shape.extrude",
            &json!({ "shape": { "type": "sketch", "loops": bad }, "spec": { "distanceMm": 2.0 } })
                .to_string(),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("segment 3 crosses segment 1"), "{err}");
        let rect = json!([{ "points": [[5, 0], [10, 0], [10, 2], [5, 2]] }]);
        let rev = run(
            "sketch.revolve",
            &json!({ "loops": rect, "axis": { "point": [0, 0], "direction": [0, 1] } }),
        );
        assert_eq!(rev["watertight"], true);
        let v = std::f64::consts::PI * 75.0 * 2.0;
        assert!((rev["volumeMm3"].as_f64().unwrap() - v).abs() < 0.01 * v);
        let off = run(
            "sketch.offset",
            &json!({ "loops": rect, "distanceMm": 1.0, "join": "miter" }),
        );
        assert!((off["areaMm2"].as_f64().unwrap() - 28.0).abs() < 1e-3, "{off}");
        let snaps = run(
            "sketch.snaps",
            &json!({ "frame": pick["frame"], "outline": pick["outline"] }),
        );
        assert_eq!(
            snaps["points"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|p| p["kind"] == "vertex")
                .count(),
            4
        );
    }

    #[test]
    fn dimension_anchor_push_and_evaluate() {
        let mesh = json!({ "mesh": cube([0.0; 3], 20.0), "transform": translate([50.0, 0.0, 0.0]) });
        let top = run(
            "dimension.anchor",
            &json!({ "object": "c", "mesh": mesh, "pick": { "triangle": 2, "at": [60.0, 10.0, 20.0] } }),
        );
        let bottom = run(
            "dimension.anchor",
            &json!({ "object": "c", "mesh": mesh, "pick": { "triangle": 0, "at": [60.0, 10.0, 0.0] } }),
        );
        assert!((top["anchor"]["pick"]["at"][0].as_f64().unwrap() - 10.0).abs() < 1e-9);
        let dims = json!([{ "id": "h", "kind": "distance", "a": top["anchor"], "b": bottom["anchor"], "value": 20.0 }]);
        let pushed = run(
            "face.push",
            &json!({ "mesh": mesh, "triangle": 2, "at": [60.0, 10.0, 20.0], "distanceMm": -4.0 }),
        );
        let mut mv = pushed["moved"].clone();
        mv["object"] = json!("c");
        let objects = json!({ "c": { "mesh": pushed["mesh"], "transform": translate([50.0, 0.0, 0.0]) } });
        let r = run(
            "dimension.evaluate",
            &json!({ "dimensions": dims, "objects": objects, "moves": [mv] }),
        );
        let d = &r["dimensions"][0];
        assert_eq!(d["status"], "ok", "{d}");
        assert!((d["value"].as_f64().unwrap() - 16.0).abs() < 1e-6, "{d}");
        assert_eq!(d["changed"], true);
        assert!(d["measurement"]["from"].is_array());
    }

    #[test]
    fn interference_takes_two_placed_meshes() {
        let out = run(
            "interference",
            &json!({ "a": cube([0.0; 3], 10.0), "b": { "mesh": cube([0.0; 3], 10.0), "transform": translate([10.3, 0.0, 0.0]) } }),
        );
        assert_eq!(out["interferes"], false, "{out}");
        assert!((out["clearanceMm"].as_f64().unwrap() - 0.3).abs() < 1e-9, "{out}");
        let out = run(
            "interference",
            &json!({ "a": cube([0.0; 3], 10.0), "b": { "mesh": cube([0.0; 3], 10.0), "transform": translate([8.0, 0.0, 0.0]) } }),
        );
        assert!(
            (out["overlapMm3"].as_f64().unwrap() - 200.0).abs() < 1e-6,
            "{out}"
        );
    }

    #[test]
    fn fit_check_finds_a_tight_gap() {
        let out = run(
            "fit.check",
            &json!({
                "meshes": [cube([0.0; 3], 10.0), { "mesh": cube([0.0; 3], 10.0), "transform": translate([10.1, 0.0, 0.0]) }],
                "minGapMm": 0.2, "layerHeightMm": 0.2,
            }),
        );
        assert_eq!(out["gaps"].as_array().unwrap().len(), 1, "{out}");
        assert_eq!(out["gaps"][0]["kind"], "horizontal");
    }

    #[test]
    fn text_body_and_auto_import() {
        let t = run(
            "text.mesh",
            &json!({ "text": "Hi", "heightMm": 2.0, "options": { "sizeMm": 10.0 } }),
        );
        assert_eq!(t["watertight"], true);
        assert!(t["volumeMm3"].as_f64().unwrap() > 0.0);
        let mut m = build::box_mesh([0.0; 3], [10.0, 10.0, 10.0]);
        m.triangles.pop();
        m.append(&build::box_mesh([40.0, 0.0, 0.0], [50.0, 10.0, 10.0]));
        let data = base64_encode(&m.to_stl("test"));
        let out = run(
            "import.auto",
            &json!({ "data": { "base64": data }, "name": "two.stl" }),
        );
        assert_eq!(out["objects"].as_array().unwrap().len(), 2, "{}", out["summary"]);
        assert!(
            out["objects"]
                .as_array()
                .unwrap()
                .iter()
                .all(|o| o["parts"][0]["watertight"] == true)
        );
        assert_eq!(out["unit"]["unit"], "millimeter");
    }

    #[test]
    fn edge_pick_fillet_and_preview_on_a_moved_part() {
        let mesh = json!({ "mesh": cube([0.0; 3], 20.0), "transform": translate([50.0, 0.0, 0.0]) });
        let pick = run(
            "edge.pick",
            &json!({ "mesh": mesh, "triangle": 2, "at": [60.0, 0.5, 20.0] }),
        );
        assert_eq!(pick["supported"], true, "{pick}");
        assert_eq!(pick["convex"], true);
        assert_eq!(pick["loop"].as_array().unwrap().len(), 4);
        let edges = json!([pick["edge"]]);
        let prev = run(
            "edge.fillet.preview",
            &json!({ "mesh": mesh, "edges": edges, "radiusMm": 2 }),
        );
        assert!(prev["join"]["indices"].as_array().unwrap().is_empty());
        assert!(!prev["cut"]["indices"].as_array().unwrap().is_empty());
        let out = run(
            "edge.fillet",
            &json!({ "mesh": mesh, "edges": edges, "radiusMm": 2 }),
        );
        assert_eq!(out["watertight"], true);
        assert_eq!(out["edges"][0]["convex"], true);
        assert!(out["bounds"]["min"][0].as_f64().unwrap().abs() < 1e-9);
        let out = run(
            "edge.chamfer",
            &json!({ "mesh": mesh, "edges": edges, "distanceMm": 2, "distance2Mm": 1 }),
        );
        assert!((out["volumeMm3"].as_f64().unwrap() - 7980.0).abs() < 1e-6);
        let err = call(
            "edge.fillet",
            &json!({ "mesh": mesh, "edges": edges, "radiusMm": 30 }).to_string(),
        )
        .unwrap_err()
        .to_string();
        assert_eq!(
            err,
            "radiusMm: 30 mm does not fit on this face; at most 20.000 mm"
        );
    }

    /// `T * Rz(z) * Rx(x) * S`, column-major, as three.js composes a position, a rotation and a scale
    fn compose(t: [f64; 3], z_deg: f64, x_deg: f64, s: [f64; 3]) -> [f64; 16] {
        use crate::fm::Fm;
        let (sz, cz) = z_deg.to_radians().m_sin_cos();
        let (sx, cx) = x_deg.to_radians().m_sin_cos();
        let c0 = [cz, sz, 0.0];
        let c1 = [-sz * cx, cz * cx, sx];
        let c2 = [sz * sx, -cz * sx, cx];
        [
            c0[0] * s[0],
            c0[1] * s[0],
            c0[2] * s[0],
            0.0,
            c1[0] * s[1],
            c1[1] * s[1],
            c1[2] * s[1],
            0.0,
            c2[0] * s[2],
            c2[1] * s[2],
            c2[2] * s[2],
            0.0,
            t[0],
            t[1],
            t[2],
            1.0,
        ]
    }

    #[test]
    fn edge_refs_survive_the_json_round_trip_at_any_placement() {
        // a 20 mm box as the app holds it: f32 positions, local frame
        #[allow(clippy::cast_possible_truncation, reason = "the app holds f32 positions")]
        let f = |v: f64| f64::from(v as f32);
        let lo = [f(-13.333_333), f(-6.666_667), 0.0];
        let local = build::box_mesh(lo, [lo[0] + 20.0, lo[1] + 20.0, 20.0]);
        let mesh = MeshOut::Flat.mesh(&local);
        let moves = [
            [37.433_333_3, 12.766_666_7, 0.0],
            [27.43, 2.77, 0.0],
            [37.43, 16.1, 0.0],
            [100.0, 100.0, 0.0],
            [37.433_333_3, 12.766_666_666_666_666, 0.0],
            [1.0 / 3.0, -2.0 / 3.0, 0.1],
            [155.55, 211.17, 7.7],
            [-0.1, 0.3, 0.2],
        ];
        let turns = [
            (0.0, 0.0),
            (45.0, 0.0),
            (17.3, 0.0),
            (45.0, 30.0),
            (-123.456, 71.7),
        ];
        let scales = [[1.0, 1.0, 1.0], [0.7, 0.7, 0.7], [2.54, 1.3, 0.6]];
        let mut checked = 0;
        for t in moves {
            for (z, x) in turns {
                for s in scales {
                    let m = compose(t, z, x, s);
                    let item = json!({ "mesh": mesh, "transform": m });
                    let world = crate::xform::transformed(&local, &m);
                    for (i, tri) in world.triangles.iter().enumerate() {
                        let c = tri.map(|v| world.positions[v as usize]);
                        let at: Vec<f64> = (0..3).map(|k| f64::midpoint(c[0][k], c[1][k])).collect();
                        let pick = run("edge.pick", &json!({ "mesh": item, "triangle": i, "at": at }));
                        assert_eq!(pick["supported"], true, "{t:?} {z} {x} {s:?} {i}: {pick}");
                        let req = json!({ "mesh": item, "edges": [pick["edge"]], "radiusMm": 2 });
                        let r = call("edge.fillet.preview", &req.to_string());
                        assert!(r.is_ok(), "{t:?} {z} {x} {s:?} tri {i}: {}", r.unwrap_err());
                        checked += 1;
                        if i == 2 {
                            let out = run("edge.fillet", &req);
                            assert_eq!(out["watertight"], true, "{t:?} {z} {x} {s:?}");
                            let req = json!({ "mesh": item, "edges": pick["loop"].as_array().unwrap().iter().map(|l| l["edge"].clone()).collect::<Vec<_>>(), "distanceMm": 1 });
                            let r = call("edge.chamfer.preview", &req.to_string());
                            assert!(r.is_ok(), "{t:?} {z} {x} {s:?} loop: {}", r.unwrap_err());
                        }
                    }
                }
            }
        }
        assert_eq!(checked, 8 * 5 * 3 * 12);
    }

    #[test]
    fn stale_edge_refs_fail_in_words() {
        let m = compose([37.433_333_3, 12.766_666_7, 0.0], 45.0, 0.0, [1.0; 3]);
        let item = json!({ "mesh": cube([0.0; 3], 20.0), "transform": m });
        let pick = run(
            "edge.pick",
            &json!({ "mesh": item, "triangle": 2, "at": crate::xform::apply(&m, [10.0, 0.5, 20.0]) }),
        );
        let e: crate::edge::EdgeRef = serde_json::from_value(pick["edge"].clone()).unwrap();
        let fail = |edge: crate::edge::EdgeRef| {
            call(
                "edge.fillet.preview",
                &json!({ "mesh": item, "edges": [edge], "radiusMm": 2 }).to_string(),
            )
            .unwrap_err()
            .to_string()
        };
        let gone = "edges: edge 1: no sharp edge between two flat faces there";
        let off = crate::vec3::add(e.a, [0.0, 0.0, -0.01]);
        assert_eq!(fail(crate::edge::EdgeRef { a: off, ..e }), gone);
        let mid = crate::vec3::lerp(e.a, e.b, 0.5);
        assert_eq!(fail(crate::edge::EdgeRef { b: mid, ..e }), gone);
        let past = crate::vec3::lerp(e.a, e.b, 1.1);
        assert_eq!(fail(crate::edge::EdgeRef { b: past, ..e }), gone);
        let near = crate::vec3::add(e.b, [0.0, 0.0, 0.000_5]);
        let ok = call(
            "edge.fillet.preview",
            &json!({ "mesh": item, "edges": [crate::edge::EdgeRef { b: near, ..e }], "radiusMm": 2 })
                .to_string(),
        );
        assert!(ok.is_ok(), "{}", ok.unwrap_err());
    }

    #[test]
    fn sketch_corner_ops() {
        let sq = json!([{ "points": [[0, 0], [10, 0], [10, 10], [0, 10]] }]);
        let out = run(
            "sketch.fillet",
            &json!({ "loops": sq, "corners": [{ "loop": 0, "vertex": 1 }], "radiusMm": 2 }),
        );
        assert_eq!(out["added"][0], json!({ "loop": 0, "segment": 1 }));
        assert_eq!(out["loops"][0]["segments"][1]["type"], "arc");
        let c = run("sketch.check", &json!({ "loops": out["loops"] }));
        assert_eq!(c["ok"], true);
        let out = run(
            "sketch.chamfer",
            &json!({ "loops": sq, "corners": [{ "loop": 0, "vertex": 0 }], "distanceMm": 1 }),
        );
        let c = run("sketch.check", &json!({ "loops": out["loops"] }));
        assert!((c["areaMm2"].as_f64().unwrap() - 99.5).abs() < 1e-9);
    }

    #[test]
    fn sketch_solve_op() {
        let req = json!({
            "points": [[0, 0], [9, 1]],
            "entities": [{ "type": "line", "a": 0, "b": 1 }],
            "constraints": [
                { "type": "fix", "point": 0 },
                { "type": "horizontal", "line": 0 },
                { "type": "length", "line": 0, "value": 12 }
            ],
        });
        let out = run("sketch.solve", &req);
        assert_eq!(out["status"], "ok");
        assert_eq!(out["dof"], 0);
        assert_eq!(out["freePoints"], json!([false, false]));
        assert!((out["points"][1][0].as_f64().unwrap() - 12.0).abs() < 1e-9);
        let mut drag = req.clone();
        drag["constraints"] = json!([{ "type": "fix", "point": 0 }]);
        drag["drag"] = json!({ "point": 1, "to": [3, 4] });
        let out = run("sketch.solve", &drag);
        assert_eq!(out["points"][1], json!([3.0, 4.0]));
        assert_eq!(out["dof"], 2);
        let err = call(
            "sketch.solve",
            &json!({ "points": [[0, 0]], "constraints": [{ "type": "fix", "point": 4 }] }).to_string(),
        );
        assert!(err.unwrap_err().to_string().contains("point 4"));
    }

    #[test]
    fn sketch_edit_ops() {
        let cross = json!([
            { "start": [0, 0], "segments": [{ "type": "line", "to": [10, 0] }] },
            { "start": [5, -5], "segments": [{ "type": "line", "to": [5, 5] }] }
        ]);
        let hits = run("sketch.intersect", &json!({ "loops": cross }));
        assert_eq!(hits["hits"].as_array().unwrap().len(), 2);
        let out = run(
            "sketch.trim",
            &json!({ "loops": cross, "loop": 0, "segment": 0, "at": [8, 0] }),
        );
        assert_eq!(out["from"], json!([[0], [1]]));
        assert_eq!(out["loops"][0]["segments"][0]["to"], json!([5.0, 0.0]));
        assert_eq!(out["removed"]["start"], json!([5.0, 0.0]));
        let ext = json!([
            { "start": [0, 0], "segments": [{ "type": "line", "to": [2, 0] }] },
            { "start": [5, -5], "segments": [{ "type": "line", "to": [5, 5] }] }
        ]);
        let out = run("sketch.extend", &json!({ "loops": ext, "loop": 0, "end": "end" }));
        assert_eq!(out["loops"][0]["segments"][0]["to"], json!([5.0, 0.0]));
        let out = run(
            "sketch.mirror",
            &json!({ "loops": ext, "pick": [0], "axis": { "point": [0, 0], "direction": [0, 1] } }),
        );
        assert_eq!(out["loops"][2]["segments"][0]["to"], json!([-2.0, 0.0]));
        let out = run(
            "sketch.pattern",
            &json!({ "loops": ext, "pick": [1], "kind": "line", "count": 3, "step": [1, 0] }),
        );
        assert_eq!(out["from"], json!([[0], [1], [1], [1]]));
        let err = call(
            "sketch.extend",
            &json!({ "loops": ext, "loop": 1, "end": "start" }).to_string(),
        );
        assert!(err.unwrap_err().to_string().contains("nothing to extend to"));
    }

    #[test]
    fn sketch_loft_op() {
        assert!(crate::json::operations().contains(&"sketch.loft"));
        let square = json!({ "points": [[-10, -10], [10, -10], [10, 10], [-10, 10]] });
        let circle = json!({ "type": "circle", "center": [0, 0], "diameterMm": 10 });
        let up = |z: f64| json!({ "origin": [0, 0, z], "normal": [0, 0, 1], "u": [1, 0, 0], "v": [0, 1, 0] });
        let profiles = json!([{ "loops": [square] }, { "frame": up(30.0), "loops": [circle] }]);
        let out = run("sketch.loft", &json!({ "profiles": profiles }));
        assert_eq!(out["watertight"], true);
        assert_eq!(out["shells"], 1);
        let v = out["volumeMm3"].as_f64().unwrap();
        assert!(v > 30.0 * 78.5 && v < 30.0 * 400.0, "{v}");
        assert_eq!(out["bounds"]["max"][2], 30.0);
        // joined to a box under it and cut from a block around it
        let base =
            json!({ "mesh": MeshOut::Flat.mesh(&build::box_mesh([-15.0, -15.0, -5.0], [15.0, 15.0, 0.0])) });
        let joined = run(
            "sketch.loft",
            &json!({ "profiles": profiles, "operation": "join", "target": base }),
        );
        assert_eq!(joined["shells"], 1);
        assert!((joined["volumeMm3"].as_f64().unwrap() - (v + 4500.0)).abs() < 1e-3);
        let block =
            json!({ "mesh": MeshOut::Flat.mesh(&build::box_mesh([-20.0, -20.0, 0.0], [20.0, 20.0, 40.0])) });
        let cut = run(
            "sketch.loft",
            &json!({ "profiles": profiles, "operation": "cut", "target": block }),
        );
        assert!((cut["volumeMm3"].as_f64().unwrap() - (64_000.0 - v)).abs() < 1e-3);
        assert!(cut["report"]["touches"].as_bool().unwrap());
        let err = call(
            "sketch.loft",
            &json!({ "profiles": [{ "loops": [square] }, { "loops": [circle] }] }).to_string(),
        )
        .unwrap_err()
        .to_string();
        assert_eq!(
            err,
            "loft: profiles 1 and 2 touch or cross; space them apart along the loft"
        );
        let one = call(
            "sketch.loft",
            &json!({ "profiles": [{ "loops": [square] }] }).to_string(),
        );
        assert_eq!(
            one.unwrap_err().to_string(),
            "profiles: a loft needs 2 or more profiles"
        );
    }

    #[test]
    fn sketch_sweep_op() {
        assert!(crate::json::operations().contains(&"sketch.sweep"));
        let square = json!({ "points": [[-5, -5], [5, -5], [5, 5], [-5, 5]] });
        let profile = json!({ "loops": [square] });
        let path = json!({ "points": [[0, 0, 0], [0, 0, 20]] });
        let out = run("sketch.sweep", &json!({ "profile": profile, "path": path }));
        assert_eq!(out["watertight"], true);
        assert_eq!(out["shells"], 1);
        assert!((out["volumeMm3"].as_f64().unwrap() - 2000.0).abs() < 1e-6);
        // joined to a plate under it, and cut from a block around it
        let base =
            json!({ "mesh": MeshOut::Flat.mesh(&build::box_mesh([-15.0, -15.0, -5.0], [15.0, 15.0, 0.0])) });
        let joined = run(
            "sketch.sweep",
            &json!({ "profile": profile, "path": path, "operation": "join", "target": base }),
        );
        assert_eq!(joined["shells"], 1);
        assert!((joined["volumeMm3"].as_f64().unwrap() - (2000.0 + 4500.0)).abs() < 1e-3);
        let block =
            json!({ "mesh": MeshOut::Flat.mesh(&build::box_mesh([-20.0, -20.0, 5.0], [20.0, 20.0, 15.0])) });
        let cut = run(
            "sketch.sweep",
            &json!({ "profile": profile, "path": path, "operation": "cut", "target": block }),
        );
        assert!((cut["volumeMm3"].as_f64().unwrap() - (16_000.0 - 1000.0)).abs() < 1e-3);
        assert!(cut["report"]["touches"].as_bool().unwrap());
        // a path drawn on its own plane: a quarter arc on the bed
        let ring = json!({ "type": "circle", "center": [0, 0], "diameterMm": 4 });
        let side = json!({ "origin": [20, 0, 0], "normal": [0, 1, 0], "u": [-1, 0, 0], "v": [0, 0, 1] });
        let arc = json!({ "loops": [{ "start": [20, 0], "segments": [{ "type": "arc", "center": [0, 0], "sweepDeg": 90 }] }] });
        let bent = run(
            "sketch.sweep",
            &json!({ "profile": { "frame": side, "loops": [ring] }, "path": arc }),
        );
        assert_eq!(bent["watertight"], true);
        let torus = std::f64::consts::PI * 4.0 * 20.0 * std::f64::consts::PI / 2.0;
        assert!((bent["volumeMm3"].as_f64().unwrap() / torus - 1.0).abs() < 5e-3);
        let err = |req: Value| call("sketch.sweep", &req.to_string()).unwrap_err().to_string();
        assert_eq!(
            err(json!({ "profile": profile, "path": { "points": [[0, 0, 0], [10, 0, 0]] } })),
            "profile: the profile's plane is parallel to the path where the path starts (within 1 degree); turn the profile to face along the path"
        );
        assert_eq!(
            err(
                json!({ "profile": profile, "path": { "loops": [{ "start": [0, 0], "segments": [{ "type": "line", "to": [10, 0] }, { "type": "line", "to": [10, 10] }, { "type": "line", "to": [0, 0] }] }] } })
            ),
            "path: the path ends where it starts; a sweep path is open, with two ends"
        );
        assert_eq!(err(json!({ "path": path })), "request: missing \"profile\"");
    }

    #[test]
    fn a_merged_array_that_would_not_store_is_refused() {
        // a pin standing in the bore: the bore is not empty, so the array falls back to the plain join
        let v: Value = serde_json::from_str(include_str!("../tests/fixtures/array-hub-tooth.json")).unwrap();
        let nums = |k: &str| {
            v[k].as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_f64().unwrap())
                .collect::<Vec<_>>()
        };
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "fixture indices"
        )]
        let idx: Vec<u32> = nums("indices").iter().map(|&i| i as u32).collect();
        let hub = crate::mesh::TriMesh::from_flat(&nums("positions"), &idx).unwrap();
        let cyl =
            |r: f64, h0: f64, h1: f64, n: usize| build::cylinder(&crate::vec3::Frame::WORLD, r, h0, h1, n);
        let o = crate::boolean::BooleanOptions::default();
        let bored = crate::boolean::boolean(
            &[hub],
            &[cyl(2.5, 2.0, 11.0, 40)],
            crate::boolean::BoolOp::Difference,
            &o,
        )
        .unwrap()
        .0;
        let pinned = crate::boolean::boolean(
            &[bored, cyl(1.0, 1.0, 8.0, 24)],
            &[],
            crate::boolean::BoolOp::Union,
            &o,
        )
        .unwrap()
        .0;
        let req = json!({
            "mesh": { "mesh": MeshOut::Flat.mesh(&pinned), "transform": translate([0.0, 0.0, 0.0]) },
            "spec": { "kind": "circular", "count": 12, "center": [0, 0, 0] },
            "merge": true,
        });
        let e = call("array", &req.to_string()).unwrap_err().to_string();
        assert!(
            e.starts_with("array: the merged copies are unsafe at mesh storage precision"),
            "{e}"
        );
    }

    #[test]
    fn a_join_whose_filled_mesh_stores_keeps_the_filled_mesh() {
        // a 20 mm box raised by a join over its whole top: the fill tidies the join's own triangles, and the tidied
        // mesh is the one stored, with the 12 triangles it had before the join kept its own for a refused fill
        let top = json!({ "origin": [0, 0, 0], "normal": [0, 0, 1], "u": [1, 0, 0], "v": [0, 1, 0] });
        let req = json!({ "frame": top, "shape": { "type": "rectangle", "widthMm": 20, "heightMm": 20 }, "placement": { "center": [10, 10] }, "spec": { "distanceMm": 10, "operation": "new" } });
        let made: Value = serde_json::from_str(&call("shape.extrude", &req.to_string()).unwrap()).unwrap();
        let frame = json!({ "origin": [0, 0, 10], "normal": [0, 0, 1], "u": [1, 0, 0], "v": [0, 1, 0] });
        let identity = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
        let req = json!({ "frame": frame, "shape": { "type": "rectangle", "widthMm": 20, "heightMm": 20 }, "placement": { "center": [10, 10] }, "spec": { "distanceMm": 5, "operation": "join" }, "target": { "mesh": made["mesh"], "transform": identity } });
        let out: Value = serde_json::from_str(&call("shape.extrude", &req.to_string()).unwrap()).unwrap();
        assert_eq!(out["triangles"], 12);
        assert_eq!(out["watertight"], true);
        assert!((out["volumeMm3"].as_f64().unwrap() - 6000.0).abs() < 1e-6);
        // the same join in the engine: the fill changed it, so there was an unfilled mesh to fall back on
        let body = crate::mesh::TriMesh::from_flat(
            &made["mesh"]["positions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_f64().unwrap())
                .collect::<Vec<_>>(),
            &made["mesh"]["indices"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| u32::try_from(x.as_u64().unwrap()).unwrap())
                .collect::<Vec<_>>(),
        )
        .unwrap();
        let r = crate::face::extrude_stored(
            &serde_json::from_value(frame).unwrap(),
            &serde_json::from_value(req["shape"].clone()).unwrap(),
            &serde_json::from_value(req["placement"].clone()).unwrap(),
            None,
            &serde_json::from_value(req["spec"].clone()).unwrap(),
            Some(crate::face::Stored {
                world: &body,
                placed: &crate::xform::IDENTITY,
                own: None,
            }),
            None,
        )
        .unwrap();
        let unfilled = r.unfilled.expect("the fill changed the join");
        assert_eq!(r.mesh.triangles.len(), 12);
        assert!(unfilled.triangles.len() > 12, "{}", unfilled.triangles.len());
    }

    #[test]
    fn a_union_whose_flat_fill_would_fold_a_lofted_tip_stores() {
        // a lofted spout whose tip ring runs through points 5e-5 mm apart, and a handle beside it, both as stored:
        // filling the tip's flat face again folded it into the spout's sides, and the union was refused as crossing
        let spout =
            crate::mesh::TriMesh::from_stl(include_bytes!("../tests/fixtures/lofted-tip-spout.stl"), "spout")
                .unwrap();
        let handle = [
            [30, 10],
            [44, 12],
            [53, 20],
            [57, 34],
            [57, 52],
            [53, 68],
            [46, 79],
            [36, 85],
            [30, 86],
            [30, 76],
            [37, 74],
            [43, 66],
            [46, 52],
            [46, 34],
            [43, 25],
            [37, 22],
            [30, 20],
        ];
        let frame = json!({ "origin": [0, 0, 0], "normal": [0, 1, 0], "u": [-1, 0, 0], "v": [0, 0, 1] });
        let spec = json!({ "distanceMm": 4, "extent": "symmetric", "operation": "new" });
        let req = json!({ "frame": frame, "shape": { "type": "sketch", "loops": [{ "points": handle }] }, "spec": spec });
        let made: Value = serde_json::from_str(&call("shape.extrude", &req.to_string()).unwrap()).unwrap();
        // kept as f32, as the design stores it
        #[allow(clippy::cast_possible_truncation, reason = "the f32 a part is stored as")]
        let stored = |m: &Value| json!({ "positions": m["positions"].as_array().unwrap().iter().map(|x| f64::from(x.as_f64().unwrap() as f32)).collect::<Vec<_>>(), "indices": m["indices"] });
        let identity = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
        let req = json!({ "op": "union", "a": [{ "mesh": MeshOut::Flat.mesh(&spout), "transform": identity }, { "mesh": stored(&made["mesh"]), "transform": identity }], "keySalt": 2_969_473_041_187_661_u64, "withFaces": true });
        let out: Value = serde_json::from_str(&call("boolean", &req.to_string()).unwrap()).unwrap();
        assert_eq!(out["watertight"], true);
        let sum = spout.volume() + made["volumeMm3"].as_f64().unwrap();
        let got = out["volumeMm3"].as_f64().unwrap();
        assert!((got - sum).abs() < 1e-3, "{got} {sum}");
    }

    #[test]
    fn a_loft_refused_at_storage_precision_says_what_to_change() {
        // a box with a sliver that lies flat once rounded to the f32 positions clients store
        let mut m = build::box_mesh([0.0; 3], [10.0; 3]);
        m.faces = None;
        let n = u32::try_from(m.positions.len()).unwrap();
        m.positions
            .extend([[0.0, 0.0, 20.0], [1.0, 1.0, 20.0], [2.0, 2.0 + 1e-9, 20.0]]);
        m.triangles.push([n, n + 1, n + 2]);
        let words = |r: crate::error::Result<crate::mesh::TriMesh>| r.unwrap_err().to_string();
        assert_eq!(
            words(super::loft_stored(&m)),
            "loft: the result is unsafe at mesh storage precision (collapsed triangles); change the loft's profiles or the spacing between them"
        );
        // a cut or a join keeps its words
        assert_eq!(
            words(crate::boolean::storage_mesh(&m)),
            "boolean: the result is unsafe at mesh storage precision (collapsed triangles); change the cut or placement"
        );
    }

    #[test]
    fn a_moved_merged_array_stores() {
        // a tube placed away from the origin, arrayed about its own axis
        let cyl = |r: f64, h0: f64, h1: f64| build::cylinder(&crate::vec3::Frame::WORLD, r, h0, h1, 100);
        let tube = crate::boolean::boolean(
            &[cyl(9.5, 0.0, 10.0)],
            &[cyl(7.5, -1.0, 11.0)],
            crate::boolean::BoolOp::Difference,
            &crate::boolean::BooleanOptions::default(),
        )
        .unwrap()
        .0;
        let req = json!({
            "mesh": { "mesh": MeshOut::Flat.mesh(&tube), "transform": translate([30.0, 5.0, 2.0]) },
            "spec": { "kind": "circular", "count": 12, "center": [30, 5, 0] },
            "merge": true,
        });
        let out = run("array", &req);
        assert_eq!(out["watertight"], true, "{}", out["report"]);
        assert_eq!(out["shells"], 1);
        // the annulus between a 108 sided wrap and a 108 sided bore, as the geometry test has it
        let ngon = |r: f64| 0.5 * 108.0 * r * r * (std::f64::consts::TAU / 108.0).m_sin() * 10.0;
        let wrap = 9.5 / (std::f64::consts::PI / 108.0).m_cos();
        let want = ngon(wrap) - ngon(7.5);
        let got = out["volumeMm3"].as_f64().unwrap();
        // stored in f32 at (30, 5, 2), so a few millionths
        assert!((got - want).abs() < 1e-5 * want, "{got} vs {want}");
    }
}
