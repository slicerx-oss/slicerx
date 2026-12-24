// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! 3MF loading: the core specification plus what Bambu Studio and `OrcaSlicer`
//! write (objects split into component files through the production
//! extension, and per-part filament slots in `Metadata/model_settings.config`).
//!
//! The container is read with a small ZIP reader (stored and deflate entries,
//! through `miniz_oxide`) and the XML with a tag scanner that reads element
//! names and attributes, which is all the 3MF model format needs. Every build
//! item becomes one or more parts with its transform applied, so positions are
//! in the file's build space. Painted multi-material (per-triangle colors) is
//! not read yet.

use crate::error::{Error, Result};
use crate::mesh::{Mesh, MeshPart, MeshVolume};
use crate::plate::VolumeRole;
use std::collections::HashMap;

/// Largest uncompressed entry accepted (a guard against ZIP bombs).
const MAX_ENTRY: usize = 1 << 30;
/// Deepest component nesting followed.
const MAX_DEPTH: u32 = 16;
/// Work one file may ask of the component resolver: one unit per object visited, plus its vertices and
/// triangles for every copy placed. Components can repeat a mesh at every level, so a few lines of XML can
/// otherwise ask for billions of copies. The 1.2 million triangle benchmark mesh costs about 1.8 million.
const MAX_WORK: u64 = 40_000_000;

/// Loads the first plate of a Bambu or Orca project, or every build item of
/// a plain 3MF.
pub(crate) fn load(bytes: &[u8], name: &str) -> Result<Mesh> {
    load_plates(bytes, name)?
        .into_iter()
        .next()
        .map(|(_, m)| m)
        .ok_or_else(|| Error::mesh(name, "the 3MF file has no printable objects"))
}

/// Every plate as its own mesh, `(plate number, mesh)` in plate order. A
/// plain 3MF (no plate metadata) is one plate numbered 1.
pub(crate) fn load_plates(bytes: &[u8], name: &str) -> Result<Vec<(u32, Mesh)>> {
    Ok(load_plate_objects(bytes, name)?
        .into_iter()
        .map(|(plate, objects)| {
            (plate, {
                let mut mesh = Mesh {
                    name: crate::mesh::file_label(name).to_owned(),
                    ..Mesh::default()
                };
                // One mesh holds one object's settings: they stay when every object has the same, and are
                // noted otherwise (each object's printed parts still take its region settings).
                let first = objects.first().map(|o| o.settings.clone()).unwrap_or_default();
                if objects.iter().all(|o| o.settings == first) {
                    mesh.settings = first;
                } else {
                    mesh.notes.push(
                        "objects on this plate have different object settings; settings beyond walls, infill and speeds apply only when each object is sliced as its own (a request without a transform does that)"
                            .to_owned(),
                    );
                }
                // Settings by height too: one mesh is one object, so they stay when every object has the same.
                let ranges = objects.first().map(|o| o.height_ranges.clone()).unwrap_or_default();
                if objects.iter().all(|o| o.height_ranges == ranges) {
                    mesh.height_ranges = ranges;
                } else {
                    mesh.notes.push(
                        "objects on this plate have different height ranges; they apply only when each object is sliced as its own (a request without a transform does that)"
                            .to_owned(),
                    );
                }
                // Layers are plate-wide: a range's layer height plans them when every object has the same.
                let heights = objects.first().map(|o| o.layer_heights.clone()).unwrap_or_default();
                if objects.iter().all(|o| o.layer_heights == heights) {
                    mesh.layer_heights = heights;
                } else {
                    mesh.notes.push(crate::layers::LAYER_HEIGHTS_DIFFER.to_owned());
                }
                for mut o in objects {
                    own_part_names(&mesh, &mut o);
                    // Each item's parts where it puts them, since one mesh has no place of its own.
                    let o = o.placed();
                    mesh.parts.extend(o.parts);
                    mesh.volumes.extend(o.volumes);
                    mesh.part_settings.extend(o.part_settings);
                    // Each object's painted ears are in the build space its parts load in, as the plate's are.
                    mesh.brim_points.extend(o.brim_points);
                    for n in o.notes {
                        if !mesh.notes.contains(&n) {
                            mesh.notes.push(n);
                        }
                    }
                }
                mesh
            })
        })
        .collect())
}

/// Names the parts of `o` apart from the parts already in `mesh` that have the same name and other settings: settings go
/// by part name, so on one mesh the first part's would apply to both. Such a part is named after its object's id as well.
fn own_part_names(mesh: &Mesh, o: &mut Mesh) {
    fn settings_of<'m>(m: &'m Mesh, name: &str) -> Option<&'m serde_json::Value> {
        m.part_settings.iter().find(|(n, _)| n == name).map(|(_, s)| s)
    }
    let id = o.placement.as_ref().map_or(0, |p| p.object);
    let mut names: Vec<String> = o.parts.iter().map(|p| p.name.clone()).collect();
    names.sort_unstable();
    names.dedup();
    for name in names {
        let own = settings_of(o, &name);
        let taken = |n: &str| mesh.parts.iter().any(|p| p.name == n) && settings_of(mesh, n) != own;
        let mut free = name.clone();
        while taken(&free) {
            free = format!("{free} #{id}");
        }
        if free == name {
            continue;
        }
        for p in o.parts.iter_mut().filter(|p| p.name == name) {
            p.name.clone_from(&free);
        }
        for (n, _) in o.part_settings.iter_mut().filter(|(n, _)| *n == name) {
            n.clone_from(&free);
        }
    }
}

/// Every plate with each build item as a mesh of its own, named after its object, in plate order.
/// Positions are in the item's object space, with the item's transform as the mesh's placement
/// ([`crate::mesh::Mesh::placement`]); [`load_plates`] puts them in the file's build space. The file is read by `sx-geom`'s 3MF reader;
/// a build without it (the WebAssembly engine) reads it with [`load_plate_objects_legacy`].
pub(crate) fn load_plate_objects(bytes: &[u8], name: &str) -> Result<Vec<(u32, Vec<Mesh>)>> {
    #[cfg(feature = "import")]
    return from_geom(bytes, name, Plates::All).map(|(plates, _)| plates);
    #[cfg(not(feature = "import"))]
    return load_plate_objects_legacy(bytes, name);
}

/// The build items of plate `plate` as [`load_plate_objects`] gives them (`None`: the first plate), `None` when the file
/// has no such plate. Only that plate's meshes are made: placing and decoding the paint of the others' was most of the
/// work of opening one plate of a large project.
pub(crate) fn load_plate_items(
    bytes: &[u8],
    name: &str,
    plate: Option<u32>,
) -> Result<Option<(u32, Vec<Mesh>)>> {
    Ok(load_plate_items_counted(bytes, name, plate)?.0)
}

/// [`load_plate_items`], and how many plates of the file have something printed, read in the same pass.
pub(crate) fn load_plate_items_counted(
    bytes: &[u8],
    name: &str,
    plate: Option<u32>,
) -> Result<(Option<crate::api::PlateItems>, usize)> {
    #[cfg(feature = "import")]
    let (plates, count) = from_geom(bytes, name, Plates::One(plate))?;
    #[cfg(not(feature = "import"))]
    let (plates, count) = {
        let plates = load_plate_objects_legacy(bytes, name)?;
        let count = plates.len();
        (plates, count)
    };
    let items = match plate {
        Some(n) => plates.into_iter().find(|(p, _)| *p == n),
        None => plates.into_iter().next(),
    };
    Ok((items, count))
}

/// Which plates [`from_geom`] makes the meshes of: every one, or one plate (`None`: the first).
#[cfg(feature = "import")]
#[derive(Clone, Copy)]
enum Plates {
    All,
    One(Option<u32>),
}

/// The engine's own 3MF reader, kept until the one in `sx-geom` has replaced it everywhere: the format corpus
/// (`scripts/format-corpus`) holds the two to the same meshes and the same G-code, except on `PrusaSlicer` projects,
/// whose volumes this one reads as a single printed mesh.
pub(crate) fn load_plate_objects_legacy(bytes: &[u8], name: &str) -> Result<Vec<(u32, Vec<Mesh>)>> {
    let zip = Zip::open(bytes).map_err(|e| Error::mesh(name, e))?;
    let root = zip
        .read("_rels/.rels")
        .ok()
        .and_then(|rels| {
            tags(&rels)
                .filter(|t| t.name == "Relationship")
                .find(|t| t.attr("Type").is_some_and(|ty| ty.ends_with("/3dmodel")))
                .and_then(|t| t.attr("Target").map(|s| s.trim_start_matches('/').to_owned()))
        })
        .unwrap_or_else(|| "3D/3dmodel.model".to_owned());
    let mut models: HashMap<String, Model> = HashMap::new();
    let main = parse_model(&zip.read(&root).map_err(|e| Error::mesh(name, e))?)
        .map_err(|e| Error::mesh(name, refused(&root, e)))?;
    let settings = zip.read("Metadata/model_settings.config").unwrap_or_default();
    let slots = slot_map(&settings);
    let meta = project_parts(&settings);
    let plate_of = plate_map(&settings);
    let names = object_names(&settings);
    let scale = main.unit_scale;
    let mut plates: std::collections::BTreeMap<u32, Vec<Mesh>> = std::collections::BTreeMap::new();
    let mut work = MAX_WORK;
    let mut costs = HashMap::new();
    let ears_text = zip
        .read("Metadata/brim_ear_points.txt")
        .ok()
        .and_then(|b| String::from_utf8(b).ok());
    let mut ears_note = ears_text.as_deref().and_then(brim_ears_note);
    let ears = ears_text.as_deref().map(parse_brim_ears).unwrap_or_default();
    let ranges = zip
        .read("Metadata/layer_config_ranges.xml")
        .map(|x| parse_layer_ranges(&x))
        .unwrap_or_default();
    let numbers = object_numbers(main.build.iter().map(|i| i.object));
    let ones = std::cell::LazyCell::new(|| saved_ones(bytes));
    for (item_no, item) in main.build.iter().enumerate() {
        let plate = plate_of
            .get(&(item.object, Some(item.instance)))
            .or_else(|| plate_of.get(&(item.object, None)))
            .copied()
            .unwrap_or(1);
        let mut parts = Vec::new();
        let mut volumes = Vec::new();
        let mut filaments = Vec::new();
        let mut with_settings = Vec::new();
        // the file's note on ears it could not read goes with the first object
        let mut notes: Vec<String> = ears_note.take().into_iter().collect();
        let mut ctx = Resolve {
            zip: &zip,
            models: &mut models,
            parts: &mut parts,
            volumes: &mut volumes,
            filaments: &mut filaments,
            with_settings: &mut with_settings,
            notes: &mut notes,
            meta: &meta,
            slots: &slots,
            name,
            work: &mut work,
        };
        // the whole item is costed from its object tree first, so a repeating file is refused before any copy
        let cost = ctx.cost(&main, &root, item.object, 0, &mut costs)?;
        *ctx.work = ctx
            .work
            .checked_sub(cost)
            .ok_or_else(|| Error::mesh(name, "3MF components repeat their meshes too many times to load"))?;
        // The parts load in the item's object space; the plate object takes the item's transform (`placement`).
        ctx.object(&main, &root, item.object, IDENTITY, item.object, 0)?;
        if parts.is_empty() {
            continue;
        }
        modifier_filaments(&parts, &mut volumes, filaments, &ones);
        if (scale - 1.0).abs() > f32::EPSILON {
            // Positions and the painted pieces decoded on them move to millimeters together.
            for p in parts.iter_mut().chain(volumes.iter_mut().map(|v| &mut v.part)) {
                let facets = p
                    .paint
                    .iter_mut()
                    .chain(p.support_paint.iter_mut())
                    .chain(p.seam_paint.iter_mut())
                    .chain(p.fuzzy_paint.iter_mut())
                    .flat_map(|f| f.v.iter_mut());
                for v in p.positions.iter_mut().chain(facets) {
                    for c in v.iter_mut() {
                        *c *= scale;
                    }
                }
            }
        }
        let own = names
            .get(&item.object)
            .cloned()
            .or_else(|| main.objects.get(&item.object).map(|o| o.name.clone()))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| unnamed(item_no));
        // Settings go by part name; a part sharing its name with another is named after its id as well.
        let mut part_settings = Vec::with_capacity(with_settings.len());
        for (k, id, settings) in with_settings {
            let shared = parts
                .get(k)
                .is_some_and(|p| parts.iter().filter(|q| q.name == p.name).count() > 1);
            if let Some(p) = parts.get_mut(k) {
                if shared {
                    p.name = format!("{} #{id}", p.name);
                }
                part_settings.push((p.name.clone(), settings));
            }
        }
        for k in &meta.dropped {
            notes.push(format!(
                "{k} in the project's object or part settings is not used (custom G-code and scripts come from the printer settings)"
            ));
        }
        let settings = meta
            .object(item.object)
            .filter(|m| !m.is_empty())
            .map_or(serde_json::Value::Null, |m| serde_json::Value::Object(m.clone()));
        let (height_ranges, layer_heights) = numbers
            .get(&item.object)
            .map(|&n| height_ranges_of(&ranges, n, &mut notes))
            .unwrap_or_default();
        plates.entry(plate).or_default().push(Mesh {
            name: own,
            parts,
            volumes,
            part_settings,
            notes,
            settings,
            brim_points: ears_of(&ears, numbers.get(&item.object).copied(), &IDENTITY, scale),
            height_ranges,
            layer_heights,
            placement: Some(placement(item.object, &item.transform, scale)),
        });
    }
    if plates.is_empty() {
        return Err(Error::mesh(name, "the 3MF file has no printable objects"));
    }
    Ok(plates.into_iter().collect())
}

/// A project read by `sx-geom` (`format::read_3mf`) as the meshes the engine slices: printable build items with a
/// printed part, each part placed on the plate with its paint decoded, the volumes that do not print, the part and
/// object settings, and the notes the legacy reader gives, worded the same.
#[cfg(feature = "import")]
/// Also returns how many plates have a printed part, whichever plates were made.
fn from_geom(bytes: &[u8], name: &str, which: Plates) -> Result<(Vec<crate::api::PlateItems>, usize)> {
    use sx_geom::format::{Layout, PartKind};
    let project = sx_geom::format::read_3mf(bytes).map_err(|e| match e {
        sx_geom::Error::Invalid { why, .. } => Error::mesh(name, why),
        other => Error::mesh(name, other.to_string()),
    })?;
    // PrusaSlicer writes its own keys; they are read in Orca's, as the rest of a project's settings
    let prusa = project.layout == Layout::Prusa;
    let scale = project.unit_scale;
    // custom G-code and keys a file may never set stay out of object and part settings, named once each
    let never = |k: &str| k.contains("gcode") || crate::preflight::is_never_imported(k);
    let mut dropped: Vec<String> = Vec::new();
    for o in &project.objects {
        for (k, _) in o
            .settings
            .iter()
            .chain(o.parts.iter().flat_map(|p| p.settings.iter()))
        {
            if never(k) && !dropped.contains(k) {
                dropped.push(k.clone());
            }
        }
    }
    // Object and part settings as the file gives them; a Prusa project's are read in our keys
    // ([`crate::prusa::object_overrides`] and [`crate::prusa::part_overrides`]).
    let to_map = |list: &[(String, String)]| -> serde_json::Map<String, serde_json::Value> {
        list.iter()
            .filter(|(k, _)| !never(k))
            .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
            .collect()
    };
    let mut plates: std::collections::BTreeMap<u32, Vec<Mesh>> = std::collections::BTreeMap::new();
    let mut ears_note = project.files.brim_ears.as_deref().and_then(brim_ears_note);
    let ears = project
        .files
        .brim_ears
        .as_deref()
        .map(parse_brim_ears)
        .unwrap_or_default();
    let ranges = project
        .files
        .layer_ranges
        .as_deref()
        .map(|x| parse_layer_ranges(x.as_bytes()))
        .unwrap_or_default();
    let prusa_config = project.files.prusa_config.clone();
    let numbers = object_numbers(project.objects.iter().map(|o| o.id));
    // The plates with a printed part. One plate: the first is the lowest of them, as the plates made below are ordered.
    let printed: std::collections::BTreeSet<u32> = project
        .objects
        .iter()
        .filter(|o| o.printable && o.parts.iter().any(|p| matches!(p.kind, PartKind::Normal)))
        .map(|o| o.plate.unwrap_or(1))
        .collect();
    let only = match which {
        Plates::All => None,
        Plates::One(want) => {
            let first = printed
                .first()
                .copied()
                .ok_or_else(|| Error::mesh(name, "the 3MF file has no printable objects"))?;
            Some(want.unwrap_or(first))
        }
    };
    let ones = std::cell::LazyCell::new(|| saved_ones(bytes));
    for (item_no, o) in project.objects.into_iter().enumerate() {
        if !o.printable || only.is_some_and(|n| o.plate.unwrap_or(1) != n) {
            continue;
        }
        // In the object's space, as its parts load.
        let brim_points = ears_of(&ears, numbers.get(&o.id).copied(), &IDENTITY, scale);
        let placed_by = placement(o.id, &o.transform, scale);
        let object = if prusa {
            let mut out = crate::prusa::object_overrides(&o.settings, prusa_config.as_deref());
            out.retain(|k, _| !never(k));
            out
        } else {
            to_map(&o.settings)
        };
        let mut parts: Vec<MeshPart> = Vec::new();
        let mut volumes: Vec<MeshVolume> = Vec::new();
        let mut filaments = Vec::new();
        let mut with_settings = Vec::new();
        // the file's note on ears it could not read goes with the first object
        let mut notes: Vec<String> = ears_note.take().into_iter().collect();
        // the name a part without one gets, numbered as the legacy reader numbers it: once per mesh placed
        let mut fallback = String::new();
        let mut leaf: Option<(u32, Vec<[f32; 12]>)> = None;
        for p in o.parts {
            let same_leaf = p.range.is_some()
                && leaf
                    .as_ref()
                    .is_some_and(|(id, chain)| *id == p.id && *chain == p.chain);
            if !same_leaf {
                fallback = if p.mesh_name.is_empty() {
                    format!("part {}", parts.len() + volumes.len() + 1)
                } else {
                    p.mesh_name.clone()
                };
                leaf = Some((p.id, p.chain.clone()));
            }
            let slot = p.slot.or(o.slot).unwrap_or(1).max(1);
            let info_name = (p.name != p.mesh_name || p.range.is_some())
                .then(|| p.name.clone())
                .filter(|n| !n.is_empty());
            let shown = info_name.clone().unwrap_or_else(|| fallback.clone());
            let part_name = if p.range.is_some() {
                shown.clone()
            } else {
                fallback.clone()
            };
            let role = match p.kind {
                PartKind::Normal => None,
                PartKind::Negative => Some(VolumeRole::Negative),
                PartKind::Modifier => Some(VolumeRole::Modifier),
                PartKind::SupportBlocker => Some(VolumeRole::SupportBlocker),
                PartKind::SupportEnforcer => Some(VolumeRole::SupportEnforcer),
            };
            if let Some(other) = &p.kind_text {
                notes.push(format!(
                    "{shown}: part type {other} is not one this engine knows; it prints as a normal part"
                ));
            }
            let own = if prusa {
                // A part's widths in percent are of its object's layer height; the object decides its layers.
                let (mut out, ignored) =
                    crate::prusa::part_overrides(&p.settings, &o.settings, prusa_config.as_deref());
                out.retain(|k, _| !never(k));
                for k in ignored {
                    let line = format!("{shown}: {k} on a part is not used (the object's applies)");
                    if !notes.contains(&line) {
                        notes.push(line);
                    }
                }
                out
            } else {
                to_map(&p.settings)
            };
            for k in object.keys().chain(own.keys()) {
                if crate::config::is_object_key(k) {
                    continue;
                }
                let line = format!("{k} is not applied by this engine (project part or object setting)");
                if !notes.contains(&line) {
                    notes.push(line);
                }
            }
            let part = geom_part(&p, slot, part_name);
            match role {
                None => {
                    let mut settings = object.clone();
                    settings.extend(own);
                    if !settings.is_empty() {
                        with_settings.push((parts.len(), p.id, serde_json::Value::Object(settings)));
                    }
                    parts.push(part);
                }
                Some(role) => {
                    let settings = if role == VolumeRole::Modifier {
                        if let Some(slot) = p.slot.filter(|s| takes_filament(*s)) {
                            filaments.push((volumes.len(), slot, on_filament(&object, &own, slot)));
                        }
                        let mut s = object.clone();
                        s.extend(own);
                        serde_json::Value::Object(s)
                    } else {
                        if !own.is_empty() {
                            notes.push(format!(
                                "{shown}: settings on a {} are not used ({})",
                                role_name(role),
                                own.keys().cloned().collect::<Vec<_>>().join(", ")
                            ));
                        }
                        serde_json::Value::Null
                    };
                    volumes.push(MeshVolume {
                        role,
                        part: MeshPart { name: shown, ..part },
                        settings,
                    });
                }
            }
        }
        if parts.is_empty() {
            continue;
        }
        modifier_filaments(&parts, &mut volumes, filaments, &ones);
        if (scale - 1.0).abs() > f32::EPSILON {
            for p in parts.iter_mut().chain(volumes.iter_mut().map(|v| &mut v.part)) {
                let facets = p
                    .paint
                    .iter_mut()
                    .chain(p.support_paint.iter_mut())
                    .chain(p.seam_paint.iter_mut())
                    .chain(p.fuzzy_paint.iter_mut())
                    .flat_map(|f| f.v.iter_mut());
                for v in p.positions.iter_mut().chain(facets) {
                    for c in v.iter_mut() {
                        *c *= scale;
                    }
                }
            }
        }
        let mut part_settings = Vec::with_capacity(with_settings.len());
        for (k, id, settings) in with_settings {
            let shared = parts
                .get(k)
                .is_some_and(|p| parts.iter().filter(|q| q.name == p.name).count() > 1);
            if let Some(p) = parts.get_mut(k) {
                if shared {
                    p.name = format!("{} #{id}", p.name);
                }
                part_settings.push((p.name.clone(), settings));
            }
        }
        for k in &dropped {
            notes.push(format!(
                "{k} in the project's object or part settings is not used (custom G-code and scripts come from the printer settings)"
            ));
        }
        // the object's own settings travel with its mesh, for a slice of it alone or of objects that all share them (`with_plate_settings`)
        let settings = if object.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::Value::Object(object)
        };
        let (height_ranges, layer_heights) = numbers
            .get(&o.id)
            .map(|&n| height_ranges_of(&ranges, n, &mut notes))
            .unwrap_or_default();
        let own = if o.name.is_empty() {
            unnamed(item_no)
        } else {
            o.name
        };
        plates.entry(o.plate.unwrap_or(1)).or_default().push(Mesh {
            name: own,
            parts,
            volumes,
            part_settings,
            notes,
            settings,
            brim_points,
            height_ranges,
            layer_heights,
            placement: Some(placed_by),
        });
    }
    // a plate asked for that has nothing printed is no plate; a file with nothing printed was refused above
    if plates.is_empty() && only.is_none() {
        return Err(Error::mesh(name, "the 3MF file has no printable objects"));
    }
    Ok((plates.into_iter().collect(), printed.len()))
}

/// True for a filament a modifier's region can move to: a loaded one, as the per-feature filaments are, not a number
/// mixed filaments take.
fn takes_filament(slot: u8) -> bool {
    (1..crate::mixed::LOWEST_ID).contains(&slot)
}

/// The settings of a modifier the file puts on filament `slot`: every feature inside it prints with that filament, over
/// the per-feature filaments of its `object` and under the modifier's `own`, as Bambu Studio and Orca read it.
fn on_filament(
    object: &serde_json::Map<String, serde_json::Value>,
    own: &serde_json::Map<String, serde_json::Value>,
    slot: u8,
) -> serde_json::Value {
    use crate::session::{FEATURE_KEYS, feature_id_of};
    let mut out = object.clone();
    out.retain(|k, _| {
        !FEATURE_KEYS.contains(&k.as_str())
            && !crate::legacy::targets(k)
                .iter()
                .any(|t| FEATURE_KEYS.contains(&t.as_str()))
    });
    out.extend(crate::legacy::with_current_names(own).unwrap_or_else(|| own.clone()));
    let [walls_and_fill @ .., top, bottom] = FEATURE_KEYS;
    for key in walls_and_fill {
        if feature_id_of(|k| out.get(k), key) == 0 {
            out.insert(key.to_owned(), slot.into());
        }
    }
    // 0 is the filament of the solid infill under them.
    for key in [top, bottom] {
        out.entry(key).or_insert_with(|| 0.into());
    }
    serde_json::Value::Object(out)
}

/// True for a file of our own app, which until October 2026 saved filament 1 on every modifier, whatever its object
/// printed with. The app saves a modifier's own filaments as per-feature settings, so that number says nothing.
fn saved_ones(bytes: &[u8]) -> bool {
    application(bytes).is_some_and(|a| a == crate::api::app_name())
}

/// Gives the modifiers in `volumes` that the file puts on a filament of their own the settings that print their region
/// with it, `(index, filament, settings)` each. A modifier on the filament all of its object's `parts` have changes
/// nothing, nor does filament 1 in a file whose modifiers all say it (`ones`, [`saved_ones`]).
fn modifier_filaments(
    parts: &[MeshPart],
    volumes: &mut [MeshVolume],
    filaments: Vec<(usize, u8, serde_json::Value)>,
    ones: &impl std::ops::Deref<Target = bool>,
) {
    for (k, slot, settings) in filaments {
        if let Some(v) = volumes.get_mut(k)
            && parts.iter().any(|p| p.slot != slot)
            && !(slot == 1 && **ones)
        {
            v.settings = settings;
        }
    }
}

/// The name of build item `item_no` (0-based, in build order) whose object has none: `Object_1` on, as the desktop
/// slicers name such an object, and not the file's name, which would label every object of the file the same.
fn unnamed(item_no: usize) -> String {
    format!("Object_{}", item_no + 1)
}

/// The build item's place for the mesh it loads as ([`crate::mesh::Placement`]): the object it places and its
/// transform for parts in millimeters (the move in millimeters, the turn and scale as the file has them).
fn placement(object: u32, transform: &[f64; 12], scale: f32) -> crate::mesh::Placement {
    let mut t = *transform;
    for c in t.iter_mut().skip(9) {
        *c *= f64::from(scale);
    }
    crate::mesh::Placement { object, transform: t }
}

/// One part in its object's space (its components placed), with its paint decoded in place, as [`make_part`]
/// places a mesh object; the build item's transform goes to the plate object ([`crate::mesh::Placement`]).
#[cfg(feature = "import")]
fn geom_part(p: &sx_geom::format::Part, slot: u8, name: String) -> MeshPart {
    let positions = p.in_object(1.0);
    let decode_all = |list: &[(u32, String)]| -> Vec<crate::paint::PaintFacet> {
        list.iter()
            .filter_map(|(k, code)| {
                let tri = p.triangles.get(*k as usize)?;
                let corners = [
                    *positions.get(tri[0] as usize)?,
                    *positions.get(tri[1] as usize)?,
                    *positions.get(tri[2] as usize)?,
                ];
                Some(crate::paint::decode(code, corners))
            })
            .flatten()
            .collect()
    };
    let paint: Vec<crate::paint::PaintFacet> = decode_all(&p.paint.color)
        .into_iter()
        .filter(|f| f.state != slot)
        .collect();
    let seam_paint = decode_all(&p.paint.seam);
    let fuzzy_paint = decode_all(&p.paint.fuzzy);
    let support_paint = decode_all(&p.paint.support);
    let mut paint_texts = Vec::new();
    for (layer, list) in [
        (0u8, &p.paint.color),
        (1, &p.paint.seam),
        (2, &p.paint.support),
        (3, &p.paint.fuzzy),
    ] {
        for (k, code) in list {
            paint_texts.push((layer, *k, code.clone()));
        }
    }
    // decoded paint is collected through a flatten, which leaves room it never uses; a big painted part keeps none
    let mut paint = paint;
    let (mut seam_paint, mut fuzzy_paint, mut support_paint) = (seam_paint, fuzzy_paint, support_paint);
    for v in [&mut paint, &mut seam_paint, &mut fuzzy_paint, &mut support_paint] {
        v.shrink_to_fit();
    }
    paint_texts.shrink_to_fit();
    MeshPart {
        name,
        slot,
        color: None,
        positions,
        triangles: p.triangles.clone(),
        paint,
        support_paint,
        seam_paint,
        fuzzy_paint,
        paint_texts,
    }
}

/// Object names from Bambu and Orca project metadata (`<object id>` with a `name` entry).
fn object_names(xml: &[u8]) -> HashMap<u32, String> {
    let mut map = HashMap::new();
    let mut object: Option<u32> = None;
    let mut part = false;
    for t in tags(xml) {
        match (t.name, t.closing) {
            ("object", false) => object = t.attr("id").and_then(|v| v.parse().ok()),
            ("object", true) => object = None,
            ("part", c) => part = !c,
            ("metadata", false) if !part && t.attr("key") == Some("name") => {
                if let (Some(o), Some(v)) = (object, t.attr("value")) {
                    map.entry(o).or_insert_with(|| v.to_owned());
                }
            }
            _ => {}
        }
    }
    map
}

/// The settings a Bambu Studio, Orca or `PrusaSlicer` project carries next to its geometry.
/// The field names match the request of `sx-settings`' `import_project_json`.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectMetadata {
    /// `Metadata/project_settings.config`, parsed (a JSON object of Orca keys). A `PrusaSlicer` project, which has
    /// `Metadata/Slic3r_PE.config` instead, gets what that config may set as Orca keys ([`crate::prusa::project_settings`]),
    /// the same values the app and the MCP server open it with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_settings: Option<serde_json::Value>,
    /// The app whose settings `project_settings` holds when they are not an Orca or Bambu Studio project's own:
    /// `prusaslicer` for a `PrusaSlicer` project.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings_from: Option<String>,
    /// Why `Metadata/project_settings.config` was left out, when the file has one that is not a JSON object of
    /// settings (INI style lines, a damaged file). The project then opens and slices as one without settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings_skipped: Option<String>,
    /// Text of `Metadata/model_settings.config` (per-object settings, plates).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_settings: Option<String>,
    /// Text of `Metadata/layer_config_ranges.xml` (per-height overrides).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer_ranges: Option<String>,
    /// Keys removed from `project_settings` because a file may not carry them
    /// (`post_process` runs programs, host passwords and API keys are secrets).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dropped_keys: Vec<String>,
    /// Painted brim ears (`Metadata/brim_ear_points.txt`) per object, 1-based in the file's order: x, y, z in
    /// the space the mesh loads in (the build transform applied), and the radius of the ear head, mm.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub brim_ear_points: Vec<BrimEars>,
}

/// The painted brim ears of one object of a project.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct BrimEars {
    pub object: u32,
    pub points: Vec<[f32; 4]>,
}

/// Parses `brim_ear_points.txt`: an optional `brim_points_format_version=` line, then one
/// `object_id=N|...` line per object. Format 0 (or no header) writes four numbers per ear, `x y z r`; format 1
/// writes five, `x y z r` and one more this reader does not use. An ear with a number that does not read, or a
/// radius that is not positive, is dropped on its own, so the ears after it keep their place. A format this reader
/// does not know gives no ears ([`brim_ears_note`] says so) rather than ears read in the wrong shape.
fn parse_brim_ears(text: &str) -> Vec<(u32, Vec<[f32; 4]>)> {
    let Some(stride) = brim_ears_stride(text) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| {
            let (head, body) = line.split_once('|')?;
            let id: u32 = head.strip_prefix("object_id=")?.trim().parse().ok()?;
            let nums: Vec<Option<f32>> = body
                .split_ascii_whitespace()
                .map(|v| v.parse::<f32>().ok().filter(|f| f.is_finite()))
                .collect();
            let points: Vec<[f32; 4]> = nums
                .chunks_exact(stride)
                .filter_map(|c| match c {
                    [Some(x), Some(y), Some(z), Some(r), ..] if *r > 0.0 => Some([*x, *y, *z, *r]),
                    _ => None,
                })
                .collect();
            (id > 0 && !points.is_empty()).then_some((id, points))
        })
        .collect()
}

/// The numbers per ear of a `brim_ear_points.txt` by its format line: 4 for format 0 or none, 5 for format 1, and
/// `None` for any other.
fn brim_ears_stride(text: &str) -> Option<usize> {
    let version = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("brim_points_format_version="))
        .map(str::trim);
    match version {
        None | Some("0") => Some(4),
        Some("1") => Some(5),
        Some(_) => None,
    }
}

/// The note for a `brim_ear_points.txt` in a format this reader does not know, whose ears are left out.
fn brim_ears_note(text: &str) -> Option<String> {
    brim_ears_stride(text).is_none().then(|| {
        "The project's painted brim ears are in a format this version does not read, so they are left out.".to_owned()
    })
}

/// The painted brim ears of the object the file numbers `number` ([`object_numbers`]), placed by its item's transform and
/// the file's unit, as the geometry loads.
fn ears_of(ears: &[(u32, Vec<[f32; 4]>)], number: Option<u32>, t: &Transform, scale: f32) -> Vec<[f32; 4]> {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let Some(number) = number else {
        return Vec::new();
    };
    ears.iter()
        .filter(|(object, _)| *object == number)
        .flat_map(|(_, points)| points.iter())
        .map(|p| {
            let q = apply(t, [p[0], p[1], p[2]]);
            [q[0] * scale, q[1] * scale, q[2] * scale, p[3]]
        })
        .collect()
}

/// One range of `Metadata/layer_config_ranges.xml`: the number of its object (the file numbers objects from 1 in the
/// order the build first places them, not by their ids), from and to z in mm, and its options as written.
type FileRange = (u32, f64, f64, Vec<(String, String)>);

/// Parses `Metadata/layer_config_ranges.xml`, Bambu Studio's and Orca's settings by height: `<object id>` elements of
/// `<range min_z max_z>` elements of `<option opt_key>value</option>`. A damaged file gives what could be read.
fn parse_layer_ranges(xml: &[u8]) -> Vec<FileRange> {
    let text = std::str::from_utf8(xml).unwrap_or("");
    let mut out: Vec<FileRange> = Vec::new();
    let (mut object, mut in_range) = (None::<u32>, false);
    let mut pos = 0usize;
    while let Some(start) = text.get(pos..).and_then(|r| r.find('<')) {
        let open = pos + start + 1;
        let Some(end) = text.get(open..).and_then(|r| r.find('>')) else {
            break;
        };
        let inner = text.get(open..open + end).unwrap_or("");
        pos = open + end + 1;
        if inner.starts_with('?') || inner.starts_with('!') {
            continue;
        }
        let (closing, inner) = inner.strip_prefix('/').map_or((false, inner), |r| (true, r));
        let (inner, self_closing) = inner.strip_suffix('/').map_or((inner, false), |r| (r, true));
        let name_end = inner
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(inner.len());
        let tag = Tag {
            name: inner.get(..name_end).unwrap_or(""),
            attrs: inner.get(name_end..).unwrap_or(""),
            closing,
        };
        let number = |key: &str| {
            tag.attr(key)
                .and_then(|v| v.trim().parse::<f64>().ok())
                .filter(|v| v.is_finite())
        };
        match (tag.name, closing) {
            ("object", false) => object = tag.attr("id").and_then(|v| v.trim().parse().ok()),
            ("object", true) => object = None,
            ("range", false) => {
                in_range = false;
                if let (Some(o), Some(lo), Some(hi)) = (object, number("min_z"), number("max_z"))
                    && lo < hi
                {
                    out.push((o, lo, hi, Vec::new()));
                    in_range = !self_closing;
                }
            }
            ("range", true) => in_range = false,
            ("option", false) if in_range && !self_closing => {
                let value = text
                    .get(pos..)
                    .and_then(|r| r.get(..r.find('<').unwrap_or(r.len())))
                    .unwrap_or("");
                if let (Some(k), Some(last)) = (tag.attr("opt_key").filter(|k| !k.is_empty()), out.last_mut())
                {
                    last.3.push((k.to_owned(), unescape(value.trim())));
                }
            }
            _ => {}
        }
    }
    out
}

/// The height ranges of the object numbered `number` in `ranges` ([`FileRange`]) that the engine applies, with the
/// keys a height range can change ([`crate::config::RANGE_KEYS`], under our names or the older ones
/// `crate::legacy` reads as ours), and the ranges' own layer heights, which plan the plate's layers
/// ([`crate::range_layer_tops`]). Every other key, and a layer height that is not a positive number, is named in
/// `notes` once.
fn height_ranges_of(
    ranges: &[FileRange],
    number: u32,
    notes: &mut Vec<String>,
) -> (Vec<crate::HeightRange>, Vec<crate::RangeLayerHeight>) {
    use crate::config::RANGE_KEYS;
    let can_change = |k: &str| {
        let targets = crate::legacy::targets(k);
        RANGE_KEYS.contains(&k)
            || (!targets.is_empty() && targets.iter().all(|t| RANGE_KEYS.contains(&t.as_str())))
    };
    let (mut out, mut heights) = (Vec::new(), Vec::new());
    for (_, lo, hi, options) in ranges.iter().filter(|r| r.0 == number) {
        let mut settings = serde_json::Map::new();
        for (k, v) in options {
            if can_change(k) {
                settings.insert(k.clone(), serde_json::Value::String(v.clone()));
                continue;
            }
            if k == "layer_height"
                && let Some(h) = v.trim().parse::<f64>().ok().filter(|h| h.is_finite() && *h > 0.0)
            {
                heights.push(crate::RangeLayerHeight {
                    z_from_mm: *lo,
                    z_to_mm: *hi,
                    height_mm: h,
                });
                continue;
            }
            let line = format!("{k} is not applied by this engine (height range)");
            if !notes.contains(&line) {
                notes.push(line);
            }
        }
        if !settings.is_empty() {
            out.push(crate::HeightRange {
                z_from_mm: *lo,
                z_to_mm: *hi,
                settings: serde_json::Value::Object(settings),
                objects: Vec::new(),
            });
        }
    }
    (out, heights)
}

/// The number the project's files give each object id: its place among the objects the build places, from 1.
fn object_numbers(build_objects: impl Iterator<Item = u32>) -> HashMap<u32, u32> {
    let mut out = HashMap::new();
    for id in build_objects {
        let next = u32::try_from(out.len() + 1).unwrap_or(u32::MAX);
        out.entry(id).or_insert(next);
    }
    out
}

/// The pause, color change and custom G-code marks a project sets on one plate's layers
/// (`Metadata/custom_gcode_per_layer.xml`), by height. Types follow Orca's slider: 0 color change, 1 pause, 4 custom;
/// others are left out, as are marks with no usable height. At most 200. A damaged file gives none.
pub(crate) fn project_layer_marks(bytes: &[u8], plate: u32) -> Vec<crate::api::LayerGcodeSpec> {
    project_marks(bytes, plate).gcode
}

/// What `Metadata/custom_gcode_per_layer.xml` sets on one plate's layers: the pause, color change and custom G-code
/// marks ([`project_layer_marks`]) and the tool changes (type 2, to the 1-based filament in `extruder`). A tool change
/// counts only where the plate's stored slider mode is `MultiAsSingle` (a plate printed in one filament); under another
/// mode each one is left out with a note saying so.
pub(crate) fn project_marks(bytes: &[u8], plate: u32) -> crate::api::ProjectMarks {
    let mut out = crate::api::ProjectMarks::default();
    let Ok(zip) = Zip::open(bytes) else {
        return out;
    };
    let Ok(xml) = zip.read("Metadata/custom_gcode_per_layer.xml") else {
        return out;
    };
    let mut current: Option<u32> = None;
    let mut mode: Option<&str> = None;
    let mut changes: Vec<crate::api::ToolChangeSpec> = Vec::new();
    for t in tags(&xml) {
        if t.closing {
            continue;
        }
        match t.name {
            "plate_info" => current = t.attr("id").and_then(|v| v.trim().parse().ok()),
            "mode" if current == Some(plate) => mode = t.attr("value").map(str::trim),
            "layer" if current == Some(plate) && out.gcode.len() + changes.len() < 200 => {
                let Some(z) = t
                    .attr("top_z")
                    .and_then(|v| v.trim().parse::<f64>().ok())
                    .filter(|z| z.is_finite() && *z > 0.0)
                else {
                    continue;
                };
                let kind = match t.attr("type").map(str::trim) {
                    Some("0") => "color_change",
                    Some("1") => "pause",
                    Some("4") => "custom",
                    Some("2") => {
                        if let Some(filament) = t
                            .attr("extruder")
                            .and_then(|v| v.trim().parse::<u32>().ok())
                            .filter(|f| (1..=64).contains(f))
                        {
                            changes.push(crate::api::ToolChangeSpec {
                                layer: None,
                                z_mm: Some(z),
                                filament,
                            });
                        }
                        continue;
                    }
                    _ => continue,
                };
                let gcode = (kind == "custom")
                    .then(|| unescape(t.attr("extra").or_else(|| t.attr("gcode")).unwrap_or_default()));
                out.gcode.push(crate::api::LayerGcodeSpec {
                    layer: None,
                    z_mm: Some(z),
                    kind: kind.to_owned(),
                    gcode,
                });
            }
            _ => {}
        }
    }
    if mode == Some("MultiAsSingle") {
        out.tool_changes = changes;
    } else {
        out.skipped = changes
            .iter()
            .map(|c| {
                crate::api::tool_change_skipped(
                    c,
                    "the project saved it for a plate that prints several filaments",
                )
            })
            .collect();
    }
    out
}

/// The app that wrote a 3MF (its main model's `Application` metadata, such as `BambuStudio-01.10.02.73`).
pub(crate) fn application(bytes: &[u8]) -> Option<String> {
    let zip = Zip::open(bytes).ok()?;
    let model = zip.read("3D/3dmodel.model").ok()?;
    let text = std::str::from_utf8(model.get(..model.len().min(64 * 1024))?).ok()?;
    let at = text.find("name=\"Application\"")?;
    let rest = text.get(at..)?;
    let start = rest.find('>')? + 1;
    let end = rest.get(start..)?.find('<')?;
    Some(rest.get(start..start + end)?.trim().to_owned()).filter(|a| !a.is_empty())
}

/// `Metadata/project_settings.config` as settings: `Ok(None)` when it is empty or only white space (as if the file had
/// none), the JSON object when it is one (a leading byte order mark is allowed), else why it cannot be used.
fn project_settings_of(bytes: &[u8]) -> std::result::Result<Option<serde_json::Value>, String> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    match serde_json::from_slice::<serde_json::Value>(bytes) {
        Ok(v @ serde_json::Value::Object(_)) => Ok(Some(v)),
        Ok(_) => Err("is JSON but not an object of settings".to_owned()),
        Err(_) if looks_like_ini(bytes) => {
            Err("holds INI style settings (key = value lines), not JSON".to_owned())
        }
        Err(e) => Err(format!("is not JSON ({e})")),
    }
}

/// Text made only of `key = value` lines, with `;` or `#` comments and `[section]` headers between them.
fn looks_like_ini(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let mut pairs = 0;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            continue;
        }
        let Some((key, _)) = line.split_once('=') else {
            return false;
        };
        let key = key.trim();
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return false;
        }
        pairs += 1;
    }
    pairs > 0
}

/// Reads the settings entries of a 3MF project without touching the geometry.
/// Entries the file does not have are `None`; a plain 3MF returns all `None`.
/// A `project_settings.config` that is not a JSON object of settings is left
/// out the same way, with the reason in `settings_skipped` (an empty one needs
/// no reason). Fails when the bytes are not a ZIP archive.
pub fn metadata(bytes: &[u8], name: &str) -> Result<ProjectMetadata> {
    let zip = Zip::open(bytes).map_err(|e| Error::mesh(name, e))?;
    let text = |entry: &str| {
        zip.read(entry)
            .ok()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    };
    let (mut project_settings, settings_skipped) = match zip
        .read("Metadata/project_settings.config")
        .ok()
        .map(|b| project_settings_of(&b))
    {
        None => (None, None),
        Some(Ok(v)) => (v, None),
        Some(Err(why)) => (
            None,
            Some(format!(
                "{name}: Metadata/project_settings.config {why}, so the project's print settings were left out"
            )),
        ),
    };
    // A PrusaSlicer project: no project_settings.config (or an empty one), its settings in Slic3r_PE.config.
    #[cfg(feature = "import")]
    let settings_from = if project_settings.is_none()
        && settings_skipped.is_none()
        && let Some(config) = text("Metadata/Slic3r_PE.config")
    {
        project_settings = Some(serde_json::Value::Object(
            crate::prusa::project_settings(&config).0,
        ));
        Some("prusaslicer".to_owned())
    } else {
        None
    };
    #[cfg(not(feature = "import"))]
    let settings_from: Option<String> = None;
    let mut dropped_keys = Vec::new();
    if let Some(serde_json::Value::Object(map)) = project_settings.as_mut() {
        map.retain(|k, _| {
            let keep = !crate::preflight::is_never_imported(k);
            if !keep {
                dropped_keys.push(k.clone());
            }
            keep
        });
    }
    // The ears sit in object space; the build item's transform puts them where the geometry loads.
    let brim_ear_points = text("Metadata/brim_ear_points.txt")
        .map(|t| parse_brim_ears(&t))
        .filter(|v| !v.is_empty())
        .map(|ears| {
            let root = zip
                .read("_rels/.rels")
                .ok()
                .and_then(|rels| {
                    tags(&rels)
                        .filter(|t| t.name == "Relationship")
                        .find(|t| t.attr("Type").is_some_and(|ty| ty.ends_with("/3dmodel")))
                        .and_then(|t| t.attr("Target").map(|s| s.trim_start_matches('/').to_owned()))
                })
                .unwrap_or_else(|| "3D/3dmodel.model".to_owned());
            let main = zip
                .read(&root)
                .ok()
                .and_then(|b| parse_model(&b).ok())
                .unwrap_or_default();
            let numbers = object_numbers(main.build.iter().map(|i| i.object));
            ears.into_iter()
                .map(|(object, pts)| {
                    // the object's first instance
                    let item = main
                        .build
                        .iter()
                        .find(|i| numbers.get(&i.object) == Some(&object));
                    #[allow(
                        clippy::cast_possible_truncation,
                        reason = "ears are placed in single precision"
                    )]
                    let t = item.map_or(IDENTITY, |i| i.transform.map(|c| c as f32));
                    let scale = if main.unit_scale > 0.0 {
                        main.unit_scale
                    } else {
                        1.0
                    };
                    BrimEars {
                        object,
                        points: pts
                            .into_iter()
                            .map(|p| {
                                let q = apply(&t, [p[0], p[1], p[2]]);
                                [q[0] * scale, q[1] * scale, q[2] * scale, p[3]]
                            })
                            .collect(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(ProjectMetadata {
        project_settings,
        settings_from,
        settings_skipped,
        model_settings: text("Metadata/model_settings.config"),
        layer_ranges: text("Metadata/layer_config_ranges.xml"),
        dropped_keys,
        brim_ear_points,
    })
}

/// Where plate `plate` of a 3MF goes on a bed: kept where the file puts it when the file is a slicer's project (it has
/// `Metadata/project_settings.config` that is not empty, or a `PrusaSlicer` config), else centered. A project's plates
/// after the first sit to the side of it in the file, by its printable area's size (`layout`, the bed's width and depth,
/// when it names none) and a fifth of it between them, in rows of as many plates as the square root of their count
/// rounded up, as the app lays them out; the plate's place and the area's front left corner are taken off.
pub(crate) fn plate_placement(
    bytes: &[u8],
    name: &str,
    plate: u32,
    layout: [f32; 2],
) -> Result<crate::plate::ItemsPlacement> {
    use crate::plate::ItemsPlacement;
    let zip = Zip::open(bytes).map_err(|e| Error::mesh(name, e))?;
    let area = match zip
        .read("Metadata/project_settings.config")
        .ok()
        .map(|b| project_settings_of(&b))
    {
        Some(Ok(Some(settings))) => settings
            .get("printable_area")
            .and_then(crate::config::area_points)
            .filter(|pts| pts.len() >= 3),
        Some(Err(_)) => None,
        _ if zip.read("Metadata/Slic3r_PE.config").is_ok() => None,
        _ => return Ok(ItemsPlacement::Centered),
    };
    let [ax, ay] = area
        .as_deref()
        .and_then(crate::plate::corner)
        .unwrap_or([0.0, 0.0]);
    #[allow(clippy::cast_possible_truncation, reason = "bed sizes in mm fit f32")]
    let [w, d] = area
        .as_deref()
        .map(|pts| {
            let span = |of: fn([f64; 2]) -> f64| {
                let (lo, hi) = pts
                    .iter()
                    .map(|&p| of(p))
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
                        (lo.min(v), hi.max(v))
                    });
                (hi - lo) as f32
            };
            [span(|[x, _]| x), span(|[_, y]| y)]
        })
        .filter(|[w, d]| *w > 0.0 && *d > 0.0)
        .unwrap_or(layout);
    let ids = zip
        .read("Metadata/model_settings.config")
        .map(|xml| plate_ids(&xml))
        .unwrap_or_default();
    let index = ids.iter().position(|&p| p == plate).unwrap_or(0);
    let count = ids.len().max(1);
    let cols = count.isqrt() + usize::from(count.isqrt().pow(2) < count);
    #[allow(clippy::cast_precision_loss, reason = "plate counts are small")]
    let (col, row) = ((index % cols) as f32, (index / cols) as f32);
    let (ox, oy) = (col * w * 1.2, -row * d * 1.2);
    Ok(ItemsPlacement::Kept([-ox - ax, -oy - ay]))
}

/// Which entry of a project's per-plate lists (`wipe_tower_x`, `wipe_tower_y`) belongs to plate `plate`: the plate's
/// place in the file's plate order, from 0. Only said when that place and the plate's number agree, so the list reads
/// the same either way: the plates are numbered 1, 2, 3 and so on in the file's order, or the file names no plates and
/// `plate` is its only one, 1. `None` when the file's numbering leaves it open (a gap, or plates out of order), so the
/// caller does not guess.
pub(crate) fn plate_list_index(bytes: &[u8], name: &str, plate: u32) -> Result<Option<usize>> {
    let zip = Zip::open(bytes).map_err(|e| Error::mesh(name, e))?;
    let ids = zip
        .read("Metadata/model_settings.config")
        .map(|xml| plate_ids(&xml))
        .unwrap_or_default();
    if ids.is_empty() {
        return Ok((plate == 1).then_some(0));
    }
    let in_order = ids
        .iter()
        .enumerate()
        .all(|(i, &id)| usize::try_from(id).is_ok_and(|id| id == i + 1));
    Ok(in_order.then(|| ids.iter().position(|&id| id == plate)).flatten())
}

/// The plate type plate `plate` of a 3MF project names for itself, as the file writes it: `bed_type` in the
/// plate's entry of `Metadata/model_settings.config`, else `curr_bed_type` there (as our own project files write it).
/// `None` when the plate names none, or the file has no such plate.
pub(crate) fn plate_bed_type(bytes: &[u8], name: &str, plate: u32) -> Result<Option<String>> {
    let zip = Zip::open(bytes).map_err(|e| Error::mesh(name, e))?;
    let Ok(xml) = zip.read("Metadata/model_settings.config") else {
        return Ok(None);
    };
    let (mut id, mut bed, mut curr) = (None, None, None);
    let mut in_instance = false;
    for t in tags(&xml) {
        match (t.name, t.closing) {
            ("plate", false) => (id, bed, curr) = (None, None, None),
            ("plate", true) if id == Some(plate) => return Ok(bed.or(curr)),
            ("model_instance", c) => in_instance = !c,
            ("metadata", false) if !in_instance => {
                let value = t.attr("value").map(|v| v.trim().to_owned());
                match t.attr("key") {
                    Some("plater_id") => id = value.and_then(|v| v.parse::<u32>().ok()),
                    Some("bed_type") => bed = value,
                    Some("curr_bed_type") => curr = value,
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Ok(None)
}

/// The plate numbers (`plater_id`) of Bambu and Orca project metadata, in the file's order.
fn plate_ids(xml: &[u8]) -> Vec<u32> {
    let mut ids = Vec::new();
    let mut in_instance = false;
    for t in tags(xml) {
        match (t.name, t.closing) {
            ("model_instance", c) => in_instance = !c,
            ("metadata", false) if !in_instance && t.attr("key") == Some("plater_id") => {
                if let Some(id) = t.attr("value").and_then(|v| v.parse::<u32>().ok())
                    && !ids.contains(&id)
                {
                    ids.push(id);
                }
            }
            _ => {}
        }
    }
    ids
}

/// Plate number per instance of a build object from Bambu and Orca project metadata (`<plate>` with `plater_id` and
/// `model_instance` / `object_id` and `instance_id`, the instance's place among the object's build items, from 0).
/// Without an instance (`None`) it is the first plate that lists the object.
fn plate_map(xml: &[u8]) -> HashMap<(u32, Option<u32>), u32> {
    let mut map = HashMap::new();
    let mut plate: Option<u32> = None;
    let mut in_instance = false;
    let (mut object, mut instance) = (None::<u32>, None::<u32>);
    for t in tags(xml) {
        match (t.name, t.closing) {
            ("plate", _) => plate = None,
            ("model_instance", closing) => {
                in_instance = !closing;
                if closing && let (Some(p), Some(o)) = (plate, object) {
                    map.entry((o, None)).or_insert(p);
                    if instance.is_some() {
                        map.entry((o, instance)).or_insert(p);
                    }
                }
                (object, instance) = (None, None);
            }
            ("metadata", false) => {
                let value = t.attr("value").and_then(|v| v.parse::<u32>().ok());
                match (t.attr("key"), in_instance) {
                    (Some("plater_id"), false) => plate = value,
                    (Some("object_id"), true) => object = value,
                    (Some("instance_id"), true) => instance = value,
                    _ => {}
                }
            }
            _ => {}
        }
    }
    map
}

/// 3MF transform: rows of a 4x3 matrix applied to row vectors.
type Transform = [f32; 12];

const IDENTITY: Transform = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];

/// A build item's transform, rows as [`Transform`], read in full precision: every item of one object is then placed
/// where the file says, each move as written.
type ItemTransform = [f64; 12];

/// A `transform` attribute: twelve finite numbers, or none at all (the identity). Anything else is refused as
/// `transform` for object `owner` (0 for a build item) and element `at`, not read as the identity.
fn parse_transform(s: Option<&str>, owner: u32, at: usize) -> Parsed<Transform> {
    let Some(s) = s else { return Ok(IDENTITY) };
    let v: Vec<f32> = s
        .split_ascii_whitespace()
        .filter_map(|x| x.parse::<f32>().ok().filter(|f| f.is_finite()))
        .collect();
    match v.as_slice().try_into() {
        Ok(t) if s.split_ascii_whitespace().count() == 12 => Ok(t),
        _ => Err(Refused("transform", owner, at, s.to_owned())),
    }
}

/// [`parse_transform`] for a build item, in full precision.
fn parse_item_transform(s: Option<&str>, owner: u32, at: usize) -> Parsed<ItemTransform> {
    let Some(s) = s else {
        return Ok(IDENTITY.map(f64::from));
    };
    let v: Vec<f64> = s
        .split_ascii_whitespace()
        .filter_map(|x| x.parse::<f64>().ok().filter(|f| f.is_finite()))
        .collect();
    match v.as_slice().try_into() {
        Ok(t) if s.split_ascii_whitespace().count() == 12 => Ok(t),
        _ => Err(Refused("transform", owner, at, s.to_owned())),
    }
}

/// Why a model file is refused: a code, the object (0 for the file itself), the element's place in it and the
/// value read. The engine keeps it this short; the app words it (`engine-errors.ts` in the app package):
/// `unit`, `extension`, `id`, `vertex`, `triangle` (not a vertex number), `index` (past the object's vertex count,
/// which is the value) and `transform`.
struct Refused(&'static str, u32, usize, String);

type Parsed<T> = std::result::Result<T, Refused>;

/// `<path>: refused <code> <object> <element> <value>`, the text the app reads.
fn refused(path: &str, r: Refused) -> String {
    let Refused(code, object, at, value) = r;
    [
        path,
        ": refused ",
        code,
        " ",
        &object.to_string(),
        " ",
        &at.to_string(),
        " ",
        &value,
    ]
    .concat()
}

/// 3MF extensions whose content this loader reads or may leave out without changing the geometry: production
/// (components in other model files), materials and properties (colors), and the slicers' own namespaces.
const READ_EXTENSIONS: &[&str] = &[
    "http://schemas.microsoft.com/3dmanufacturing/production/2015/06",
    "http://schemas.microsoft.com/3dmanufacturing/material/2015/02",
    "http://schemas.bambulab.com/package/2021",
    "http://schemas.slic3r.org/3mf/2017/06",
];

/// `a` then `b`.
fn compose(a: &Transform, b: &Transform) -> Transform {
    let m = |t: &Transform, r: usize, c: usize| t.get(r * 3 + c).copied().unwrap_or(0.0);
    let mut out = [0f32; 12];
    for r in 0..4 {
        for c in 0..3 {
            let mut acc = if r == 3 { m(b, 3, c) } else { 0.0 };
            for k in 0..3 {
                acc += m(a, r, k) * m(b, k, c);
            }
            if let Some(o) = out.get_mut(r * 3 + c) {
                *o = acc;
            }
        }
    }
    out
}

fn apply(t: &Transform, p: [f32; 3]) -> [f32; 3] {
    let [a, b, c, d, e, f, g, h, i, j, k, l] = *t;
    let [x, y, z] = p;
    [
        x * a + y * d + z * g + j,
        x * b + y * e + z * h + k,
        x * c + y * f + z * i + l,
    ]
}

#[derive(Debug, Default)]
struct Object {
    positions: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
    /// `(triangle index, paint text)` of the painted triangles.
    paint: Vec<(usize, String)>,
    /// The same for painted supports (`paint_supports`).
    support_paint: Vec<(usize, String)>,
    /// The same for painted seams (`paint_seam`).
    seam_paint: Vec<(usize, String)>,
    /// The same for painted fuzzy skin (`paint_fuzzy_skin`).
    fuzzy_paint: Vec<(usize, String)>,
    /// `(object id, model path, transform)`; an empty path means this model.
    components: Vec<(u32, String, Transform)>,
    name: String,
}

#[derive(Debug, Default)]
struct Model {
    objects: HashMap<u32, Object>,
    build: Vec<BuildItem>,
    unit_scale: f32,
}

#[derive(Debug, Clone, Copy)]
struct BuildItem {
    object: u32,
    /// Its place among its object's items, from 0, counting the ones that do not print.
    instance: u32,
    transform: ItemTransform,
}

/// One model file. Refuses, with what and where, what the loader would otherwise have to guess: an unknown unit,
/// an extension the file requires that is not read here, a vertex coordinate or transform that is not a number,
/// a triangle whose corner is not one of its object's vertices, an object or item without a usable id.
fn parse_model(xml: &[u8]) -> Parsed<Model> {
    let mut model = Model {
        unit_scale: 1.0,
        ..Model::default()
    };
    let mut current: Option<(u32, Object)> = None;
    let mut instances: HashMap<u32, u32> = HashMap::new();
    let id_of = |t: &Tag<'_>, key: &str, owner: u32| -> Parsed<u32> {
        let v = t.attr(key).unwrap_or("");
        v.trim()
            .parse()
            .map_err(|_| Refused("id", owner, 0, v.to_owned()))
    };
    for t in tags(xml) {
        match (t.name, t.closing) {
            ("model", false) => {
                model.unit_scale = match t.attr("unit").unwrap_or("millimeter") {
                    "micron" => 0.001,
                    "millimeter" => 1.0,
                    "centimeter" => 10.0,
                    "inch" => 25.4,
                    "foot" => 304.8,
                    "meter" => 1000.0,
                    other => return Err(Refused("unit", 0, 0, other.to_owned())),
                };
                for prefix in t
                    .attr("requiredextensions")
                    .unwrap_or("")
                    .split_ascii_whitespace()
                {
                    let ns = t.attr(&["xmlns:", prefix].concat()).unwrap_or(prefix);
                    if !READ_EXTENSIONS.contains(&ns) {
                        return Err(Refused("extension", 0, 0, ns.to_owned()));
                    }
                }
            }
            ("object", false) => {
                let id = id_of(&t, "id", 0)?;
                let name = t.attr("name").unwrap_or("").to_owned();
                current = Some((
                    id,
                    Object {
                        name,
                        ..Object::default()
                    },
                ));
            }
            ("object", true) => {
                if let Some((id, o)) = current.take() {
                    let n = o.positions.len();
                    if let Some(k) = o
                        .triangles
                        .iter()
                        .position(|tri| tri.iter().any(|&i| i as usize >= n))
                    {
                        return Err(Refused("index", id, k, n.to_string()));
                    }
                    model.objects.insert(id, o);
                }
            }
            ("vertex", false) => {
                if let Some((id, o)) = current.as_mut() {
                    let k = o.positions.len();
                    let f = |c: &str| {
                        let v = t.attr(c).unwrap_or("");
                        v.trim()
                            .parse::<f32>()
                            .ok()
                            .filter(|f| f.is_finite())
                            .ok_or_else(|| Refused("vertex", *id, k, v.to_owned()))
                    };
                    o.positions.push([f("x")?, f("y")?, f("z")?]);
                }
            }
            ("triangle", false) => {
                if let Some((id, o)) = current.as_mut() {
                    let k = o.triangles.len();
                    let f = |c: &str| {
                        let v = t.attr(c).unwrap_or("");
                        v.trim()
                            .parse::<u32>()
                            .map_err(|_| Refused("triangle", *id, k, v.to_owned()))
                    };
                    let (a, b, c) = (f("v1")?, f("v2")?, f("v3")?);
                    // A paint_* text as written, else the slic3rpe:* one, which writes filaments 17 and up
                    // its own way, rewritten.
                    let paint = |own: &str, other: &str| {
                        t.attr(own)
                            .filter(|c| !c.is_empty())
                            .map(str::to_owned)
                            .or_else(|| {
                                t.attr(other)
                                    .filter(|c| !c.is_empty())
                                    .and_then(crate::paint::escape_to_run)
                            })
                    };
                    if let Some(code) = paint("paint_color", "slic3rpe:mmu_segmentation") {
                        o.paint.push((o.triangles.len(), code));
                    }
                    if let Some(code) = paint("paint_supports", "slic3rpe:custom_supports") {
                        o.support_paint.push((o.triangles.len(), code));
                    }
                    if let Some(code) = paint("paint_seam", "slic3rpe:custom_seam") {
                        o.seam_paint.push((o.triangles.len(), code));
                    }
                    if let Some(code) = t.attr("paint_fuzzy_skin").filter(|c| !c.is_empty()) {
                        o.fuzzy_paint.push((o.triangles.len(), code.to_owned()));
                    }
                    o.triangles.push([a, b, c]);
                }
            }
            ("component", false) => {
                if let Some((owner, o)) = current.as_mut() {
                    let id = id_of(&t, "objectid", *owner)?;
                    let path = t.attr("p:path").unwrap_or("").trim_start_matches('/').to_owned();
                    let transform = parse_transform(t.attr("transform"), *owner, o.components.len())?;
                    o.components.push((id, path, transform));
                }
            }
            ("item", false) => {
                let object = id_of(&t, "objectid", 0)?;
                let printable = t.attr("printable").is_none_or(|v| v != "0");
                let count = instances.entry(object).or_default();
                let instance = *count;
                *count += 1;
                if printable {
                    model.build.push(BuildItem {
                        object,
                        instance,
                        transform: parse_item_transform(t.attr("transform"), 0, model.build.len())?,
                    });
                }
            }
            _ => {}
        }
    }
    Ok(model)
}

/// Filament slot per object or part id from Bambu and Orca project metadata.
fn slot_map(xml: &[u8]) -> HashMap<u32, u8> {
    let mut map = HashMap::new();
    let mut object: Option<u32> = None;
    let mut part: Option<u32> = None;
    for t in tags(xml) {
        match (t.name, t.closing) {
            ("object", false) => object = t.attr("id").and_then(|v| v.parse().ok()),
            ("object", true) => object = None,
            ("part", false) => part = t.attr("id").and_then(|v| v.parse().ok()),
            ("part", true) => part = None,
            ("metadata", false) if t.attr("key") == Some("extruder") => {
                if let Some(slot) = t.attr("value").and_then(|v| v.parse::<u8>().ok()) {
                    match (part, object) {
                        (Some(p), _) => {
                            map.insert(p, slot);
                        }
                        (None, Some(o)) => {
                            map.entry(o).or_insert(slot);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    map
}

struct Resolve<'a> {
    zip: &'a Zip<'a>,
    models: &'a mut HashMap<String, Model>,
    parts: &'a mut Vec<MeshPart>,
    /// The item's parts that do not print (cuts, modifiers, support volumes).
    volumes: &'a mut Vec<MeshVolume>,
    /// The modifiers the project puts on a filament of their own ([`modifier_filaments`]).
    filaments: &'a mut Vec<(usize, u8, serde_json::Value)>,
    /// `(index in parts, part id, settings)` of the printed parts the project gives settings.
    with_settings: &'a mut Vec<(usize, u32, serde_json::Value)>,
    notes: &'a mut Vec<String>,
    meta: &'a ProjectParts,
    slots: &'a HashMap<u32, u8>,
    name: &'a str,
    /// What is left of [`MAX_WORK`] for the whole file, charged per build item before it is placed.
    work: &'a mut u64,
}

impl Resolve<'_> {
    /// The work placing object `id` asks for: one unit per object visited plus its vertices and triangles,
    /// summed over every copy its components place. Each object is costed once, so this is quick however
    /// many copies the file asks for.
    fn cost(
        &mut self,
        model: &Model,
        path: &str,
        id: u32,
        depth: u32,
        memo: &mut HashMap<(String, u32), u64>,
    ) -> Result<u64> {
        if depth > MAX_DEPTH {
            return Err(Error::mesh(self.name, "3MF components nest too deep"));
        }
        if let Some(&c) = memo.get(&(path.to_owned(), id)) {
            return Ok(c);
        }
        let Some(obj) = model.objects.get(&id) else {
            return Err(Error::mesh(
                self.name,
                format!("3MF object {id} is missing in {path}"),
            ));
        };
        let mut total = 1 + (obj.positions.len() + obj.triangles.len()) as u64;
        for (child, child_path, _) in &obj.components {
            let c = if child_path.is_empty() || child_path == path {
                self.cost(model, path, *child, depth + 1, memo)?
            } else {
                if !self.models.contains_key(child_path) {
                    let bytes = self.zip.read(child_path).map_err(|e| Error::mesh(self.name, e))?;
                    let m =
                        parse_model(&bytes).map_err(|e| Error::mesh(self.name, refused(child_path, e)))?;
                    self.models.insert(child_path.clone(), m);
                }
                let sub = self.models.remove(child_path).unwrap_or_default();
                let r = self.cost(&sub, child_path, *child, depth + 1, memo);
                self.models.insert(child_path.clone(), sub);
                r?
            };
            total = total.saturating_add(c);
        }
        memo.insert((path.to_owned(), id), total);
        Ok(total)
    }

    fn object(
        &mut self,
        model: &Model,
        path: &str,
        id: u32,
        t: Transform,
        top: u32,
        depth: u32,
    ) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err(Error::mesh(self.name, "3MF components nest too deep"));
        }
        let Some(obj) = model.objects.get(&id) else {
            return Err(Error::mesh(
                self.name,
                format!("3MF object {id} is missing in {path}"),
            ));
        };
        if !obj.triangles.is_empty() {
            let slot = self
                .slots
                .get(&id)
                .or_else(|| self.slots.get(&top))
                .copied()
                .unwrap_or(1)
                .max(1);
            let name = if obj.name.is_empty() {
                format!("part {}", self.parts.len() + self.volumes.len() + 1)
            } else {
                obj.name.clone()
            };
            // The project's part list lives as long as the file; read it apart from `self`, which `place` changes.
            let meta = self.meta;
            // An older project keeps every part of an object in one mesh, each a range of its triangles.
            if let Some(ranges) = meta.range_parts(id) {
                for info in ranges {
                    let Some((first, last)) = info.range else {
                        continue;
                    };
                    let sub = obj.triangle_range(first, last);
                    if sub.triangles.is_empty() {
                        continue;
                    }
                    let part_slot = info.slot.unwrap_or(slot).max(1);
                    let part_name = info.name.clone().unwrap_or_else(|| name.clone());
                    let part = make_part(&sub, &t, part_slot, part_name);
                    self.place(part, info, top, id);
                }
            } else {
                let part = make_part(obj, &t, slot, name);
                let info = meta.part(top, id).cloned().unwrap_or_default();
                self.place(part, &info, top, id);
            }
        }
        for (child, child_path, ct) in &obj.components {
            let t2 = compose(ct, &t);
            if child_path.is_empty() || child_path == path {
                self.object(model, path, *child, t2, top, depth + 1)?;
            } else {
                if !self.models.contains_key(child_path) {
                    let bytes = self.zip.read(child_path).map_err(|e| Error::mesh(self.name, e))?;
                    let m =
                        parse_model(&bytes).map_err(|e| Error::mesh(self.name, refused(child_path, e)))?;
                    self.models.insert(child_path.clone(), m);
                }
                let sub = self.models.remove(child_path).unwrap_or_default();
                let r = self.object(&sub, child_path, *child, t2, top, depth + 1);
                self.models.insert(child_path.clone(), sub);
                r?;
            }
        }
        Ok(())
    }

    /// Puts a loaded part where its type says: printed parts with their settings, the rest as volumes.
    fn place(&mut self, part: MeshPart, info: &PartInfo, top: u32, id: u32) {
        let shown = info.name.clone().unwrap_or_else(|| part.name.clone());
        if let Some(other) = &info.unknown_type {
            self.notes.push(format!(
                "{shown}: part type {other} is not one this engine knows; it prints as a normal part"
            ));
        }
        let meta = self.meta;
        let object = meta.object(top);
        // Keys the engine does not read are named once each, as a request's own object settings are.
        let unread: Vec<&String> = object
            .into_iter()
            .flat_map(|o| o.keys())
            .chain(info.settings.keys())
            .filter(|k| !crate::config::is_object_key(k))
            .collect();
        for k in unread {
            let line = format!("{k} is not applied by this engine (project part or object setting)");
            if !self.notes.contains(&line) {
                self.notes.push(line);
            }
        }
        match info.role {
            None => {
                // The object's settings, then the part's own on top.
                let mut settings = object.cloned().unwrap_or_default();
                settings.extend(info.settings.iter().map(|(k, v)| (k.clone(), v.clone())));
                if !settings.is_empty() {
                    self.with_settings
                        .push((self.parts.len(), id, serde_json::Value::Object(settings)));
                }
                self.parts.push(part);
            }
            Some(role) => {
                let settings = if role == VolumeRole::Modifier {
                    // A modifier's region keeps the object's settings under the modifier's own.
                    let mut s = object.cloned().unwrap_or_default();
                    if let Some(slot) = info.slot.filter(|s| takes_filament(*s)) {
                        self.filaments.push((
                            self.volumes.len(),
                            slot,
                            on_filament(&s, &info.settings, slot),
                        ));
                    }
                    s.extend(info.settings.iter().map(|(k, v)| (k.clone(), v.clone())));
                    serde_json::Value::Object(s)
                } else {
                    if !info.settings.is_empty() {
                        self.notes.push(format!(
                            "{shown}: settings on a {} are not used ({})",
                            role_name(role),
                            info.settings.keys().cloned().collect::<Vec<_>>().join(", ")
                        ));
                    }
                    serde_json::Value::Null
                };
                self.volumes.push(MeshVolume {
                    role,
                    part: MeshPart { name: shown, ..part },
                    settings,
                });
            }
        }
    }
}

/// One mesh object as a part placed by `t`, with its paint decoded in place.
fn make_part(obj: &Object, t: &Transform, slot: u8, name: String) -> MeshPart {
    let positions: Vec<[f32; 3]> = obj.positions.iter().map(|p| apply(t, *p)).collect();
    let n = obj.positions.len();
    let decode_all = |list: &[(usize, String)]| -> Vec<crate::paint::PaintFacet> {
        list.iter()
            .filter_map(|(k, code)| {
                let tri = obj.triangles.get(*k)?;
                let corners = [
                    *positions.get(tri[0] as usize)?,
                    *positions.get(tri[1] as usize)?,
                    *positions.get(tri[2] as usize)?,
                ];
                Some(crate::paint::decode(code, corners))
            })
            .flatten()
            .collect()
    };
    // Painted pieces in place (the part's own paint is skipped when it is the part's filament).
    let paint: Vec<crate::paint::PaintFacet> = decode_all(&obj.paint)
        .into_iter()
        .filter(|f| f.state != slot)
        .collect();
    let seam_paint = decode_all(&obj.seam_paint);
    let fuzzy_paint = decode_all(&obj.fuzzy_paint);
    let support_paint = decode_all(&obj.support_paint);
    let triangles: Vec<[u32; 3]> = obj
        .triangles
        .iter()
        .filter(|tri| tri.iter().all(|&i| (i as usize) < n))
        .copied()
        .collect();
    // The texts by the index each painted triangle keeps once triangles outside the vertices are dropped.
    let mut kept = Vec::with_capacity(obj.triangles.len());
    let mut next = 0u32;
    for tri in &obj.triangles {
        kept.push(tri.iter().all(|&i| (i as usize) < n).then_some(next));
        next += u32::from(kept.last().copied().flatten().is_some());
    }
    let mut paint_texts = Vec::new();
    for (layer, list) in [
        (0u8, &obj.paint),
        (1, &obj.seam_paint),
        (2, &obj.support_paint),
        (3, &obj.fuzzy_paint),
    ] {
        for (k, code) in list {
            if let Some(Some(t)) = kept.get(*k) {
                paint_texts.push((layer, *t, code.clone()));
            }
        }
    }
    let mut part = MeshPart {
        name,
        slot,
        color: None,
        positions,
        triangles,
        paint,
        support_paint,
        seam_paint,
        fuzzy_paint,
        paint_texts,
    };
    part.shrink_to_fit();
    part
}

impl Object {
    /// Triangles `first..=last` of this object as an object of their own (an older project's part), with the
    /// paint of those triangles.
    fn triangle_range(&self, first: u32, last: u32) -> Self {
        let (first, last) = (first as usize, last as usize);
        let take = |list: &[(usize, String)]| -> Vec<(usize, String)> {
            list.iter()
                .filter(|(k, _)| (first..=last).contains(k))
                .map(|(k, s)| (k - first, s.clone()))
                .collect()
        };
        // Only the vertices these triangles use, so the part's size is its own.
        let picked = self
            .triangles
            .get(first..=last.min(self.triangles.len().saturating_sub(1)))
            .unwrap_or_default();
        let mut index: HashMap<u32, u32> = HashMap::new();
        let mut positions = Vec::new();
        let mut triangles = Vec::with_capacity(picked.len());
        for tri in picked {
            let mut out = [0u32; 3];
            for (o, &i) in out.iter_mut().zip(tri) {
                *o = *index.entry(i).or_insert_with(|| {
                    positions.push(self.positions.get(i as usize).copied().unwrap_or_default());
                    u32::try_from(positions.len() - 1).unwrap_or(u32::MAX)
                });
            }
            triangles.push(out);
        }
        Self {
            positions,
            triangles,
            paint: take(&self.paint),
            support_paint: take(&self.support_paint),
            seam_paint: take(&self.seam_paint),
            fuzzy_paint: take(&self.fuzzy_paint),
            components: Vec::new(),
            name: self.name.clone(),
        }
    }
}

/// What a project's `Metadata/model_settings.config` says about one part.
#[derive(Debug, Clone, Default)]
struct PartInfo {
    /// `None` for a part that prints.
    role: Option<VolumeRole>,
    /// The type text when it is not one of the known ones (the part then prints).
    unknown_type: Option<String>,
    name: Option<String>,
    /// The part's own setting overrides.
    settings: serde_json::Map<String, serde_json::Value>,
    /// An older project's part: triangles `first..=last` of its object's mesh, and its filament.
    range: Option<(u32, u32)>,
    slot: Option<u8>,
}

/// The parts, part ranges and object settings of a project.
#[derive(Debug, Default)]
struct ProjectParts {
    /// `(object id, part id, part)`: the build object and the mesh object a component places. A project has tens
    /// of parts, so lists do (and keep the engine's WebAssembly build small).
    parts: Vec<(u32, u32, PartInfo)>,
    /// Older projects: per object id, the parts as triangle ranges of the object's own mesh, in file order.
    ranges: Vec<(u32, Vec<PartInfo>)>,
    /// Each object's own setting overrides.
    objects: Vec<(u32, serde_json::Map<String, serde_json::Value>)>,
    /// Setting keys left out of object and part settings: custom G-code and keys a file may never set.
    dropped: Vec<String>,
}

impl ProjectParts {
    /// An older project's parts of object `id`, as triangle ranges of its mesh.
    fn range_parts(&self, id: u32) -> Option<&Vec<PartInfo>> {
        self.ranges
            .iter()
            .find(|(k, l)| *k == id && !l.is_empty())
            .map(|(_, l)| l)
    }

    fn part(&self, object: u32, id: u32) -> Option<&PartInfo> {
        self.parts
            .iter()
            .find(|(o, p, _)| (*o, *p) == (object, id))
            .map(|(_, _, info)| info)
    }

    fn object(&self, id: u32) -> Option<&serde_json::Map<String, serde_json::Value>> {
        self.objects.iter().find(|(k, _)| *k == id).map(|(_, m)| m)
    }
}

/// Part metadata that describes the part rather than setting how it prints.
const PART_KEYS: &[&str] = &[
    "name",
    "matrix",
    "mesh_shared",
    "extruder",
    "volume_type",
    "part_type",
    "source_file",
    "source_object_id",
    "source_volume_id",
    "source_offset_x",
    "source_offset_y",
    "source_offset_z",
    "source_in_inches",
    "source_in_meters",
];

/// Object metadata that describes the object rather than setting how it prints.
const OBJECT_KEYS: &[&str] = &["name", "extruder", "module"];

/// The type a part's `subtype` text names: `None` prints, `Err` is a text this engine does not know.
fn part_role(text: &str) -> std::result::Result<Option<VolumeRole>, ()> {
    match text {
        "" | "normal_part" => Ok(None),
        "negative_part" => Ok(Some(VolumeRole::Negative)),
        "modifier_part" => Ok(Some(VolumeRole::Modifier)),
        "support_blocker" => Ok(Some(VolumeRole::SupportBlocker)),
        "support_enforcer" => Ok(Some(VolumeRole::SupportEnforcer)),
        _ => Err(()),
    }
}

/// A role as people read it, for warnings.
fn role_name(role: VolumeRole) -> &'static str {
    match role {
        VolumeRole::Negative => "negative part",
        VolumeRole::Modifier => "modifier",
        VolumeRole::SupportBlocker => "support blocker",
        VolumeRole::SupportEnforcer => "support enforcer",
    }
}

impl PartInfo {
    fn set_type(&mut self, text: &str) {
        if let Ok(role) = part_role(text) {
            self.role = role;
            self.unknown_type = None;
        } else {
            self.role = None;
            self.unknown_type = Some(text.to_owned());
        }
    }
}

/// Reads part types, part settings and object settings from Bambu Studio and `OrcaSlicer` project metadata:
/// `<object id>` with `<metadata>` and `<part id subtype>` (or an older project's `<volume firstid lastid>`)
/// entries. A part type given as `volume_type` or `part_type` metadata replaces the `subtype` attribute.
fn project_parts(xml: &[u8]) -> ProjectParts {
    let mut out = ProjectParts::default();
    let mut object: Option<u32> = None;
    // The part being read: its id (for `<part>`) and what is known so far.
    let mut part: Option<(Option<u32>, PartInfo)> = None;
    for t in tags(xml) {
        match (t.name, t.closing) {
            ("object", false) => object = t.attr("id").and_then(|v| v.trim().parse().ok()),
            ("object", true) => object = None,
            ("part" | "volume", false) if object.is_some() => {
                let mut info = PartInfo::default();
                info.set_type(t.attr("subtype").unwrap_or(""));
                let last = t.attr("lastid").and_then(|v| v.trim().parse::<u32>().ok());
                let first = t.attr("firstid").and_then(|v| v.trim().parse::<u32>().ok());
                let id = t.attr("id").and_then(|v| v.trim().parse::<u32>().ok());
                if t.name == "volume"
                    && let (Some(f), Some(l)) = (first, last)
                    && l > 0
                {
                    info.range = Some((f, l));
                }
                part = Some((id, info));
            }
            ("part" | "volume", true) => finish_part(&mut out, object, part.take()),
            ("metadata", false) => {
                let (Some(k), Some(v)) = (t.attr("key"), t.attr("value")) else {
                    continue;
                };
                let v = unescape(v);
                // A file's object and part settings never carry custom G-code or scripts and secrets: those go
                // through the printer's own checks, which per-object settings would get round.
                if (part.is_some() || object.is_some())
                    && !PART_KEYS.contains(&k)
                    && !OBJECT_KEYS.contains(&k)
                    && (k.contains("gcode") || crate::preflight::is_never_imported(k))
                {
                    if !out.dropped.iter().any(|d| d == k) {
                        out.dropped.push(k.to_owned());
                    }
                    continue;
                }
                match (&mut part, object) {
                    (Some((_, info)), _) => match k {
                        "name" => info.name = Some(v),
                        "volume_type" | "part_type" => info.set_type(&v),
                        "extruder" => info.slot = v.trim().parse().ok(),
                        k if PART_KEYS.contains(&k) => {}
                        k => {
                            info.settings.insert(k.to_owned(), serde_json::Value::String(v));
                        }
                    },
                    (None, Some(o)) if !OBJECT_KEYS.contains(&k) => {
                        let at = out.objects.iter().position(|(k, _)| *k == o).unwrap_or_else(|| {
                            out.objects.push((o, serde_json::Map::new()));
                            out.objects.len() - 1
                        });
                        if let Some((_, map)) = out.objects.get_mut(at) {
                            map.insert(k.to_owned(), serde_json::Value::String(v));
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    out
}

fn finish_part(out: &mut ProjectParts, object: Option<u32>, part: Option<(Option<u32>, PartInfo)>) {
    let (Some(o), Some((id, info))) = (object, part) else {
        return;
    };
    if info.range.is_some() {
        match out.ranges.iter_mut().find(|(k, _)| *k == o) {
            Some((_, list)) => list.push(info),
            None => out.ranges.push((o, vec![info])),
        }
    } else if let Some(id) = id {
        out.parts.retain(|(a, b, _)| (*a, *b) != (o, id));
        out.parts.push((o, id, info));
    }
}

/// XML's five named entities and numeric references, as metadata values may carry them.
fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(end) = tail.find(';') else {
            out.push_str(tail);
            return out;
        };
        let ent = &tail[1..end];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => ent
                .strip_prefix("#x")
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match ch {
            Some(c) => out.push(c),
            None => out.push_str(&tail[..=end]),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

/// One XML tag: name, attributes and whether it closes an element.
struct Tag<'a> {
    name: &'a str,
    attrs: &'a str,
    closing: bool,
}

impl<'a> Tag<'a> {
    fn attr(&self, key: &str) -> Option<&'a str> {
        let mut rest = self.attrs;
        loop {
            let eq = rest.find('=')?;
            let k = rest.get(..eq)?.trim();
            let after = rest.get(eq + 1..)?.trim_start();
            let quote = after.chars().next()?;
            if quote != '"' && quote != '\'' {
                return None;
            }
            let body = after.get(1..)?;
            let end = body.find(quote)?;
            if k == key {
                return body.get(..end);
            }
            rest = body.get(end + 1..)?;
        }
    }
}

/// Tags in document order. A self-closing tag is reported as an opening
/// tag followed by a closing one. Comments, declarations and text are skipped;
/// entities in attribute values are left as they are (3MF numbers and ids do
/// not use them).
fn tags(xml: &[u8]) -> impl Iterator<Item = Tag<'_>> {
    let text = std::str::from_utf8(xml).unwrap_or("");
    let mut pos = 0usize;
    let mut pending_close: Option<&str> = None;
    std::iter::from_fn(move || {
        if let Some(name) = pending_close.take() {
            return Some(Tag {
                name,
                attrs: "",
                closing: true,
            });
        }
        loop {
            let rest = text.get(pos..)?;
            let start = rest.find('<')?;
            let body = rest.get(start + 1..)?;
            let end = body.find('>')?;
            pos += start + 1 + end + 1;
            let inner = body.get(..end)?;
            if inner.starts_with('?') || inner.starts_with('!') {
                continue;
            }
            let (closing, inner) = match inner.strip_prefix('/') {
                Some(r) => (true, r),
                None => (false, inner),
            };
            let (inner, self_closing) = match inner.strip_suffix('/') {
                Some(r) => (r, true),
                None => (inner, false),
            };
            let name_end = inner
                .find(|c: char| c.is_ascii_whitespace())
                .unwrap_or(inner.len());
            let full = inner.get(..name_end)?;
            // Drop a namespace prefix (`m:vertex`), keeping `p:path` style attributes intact.
            let name = full.rsplit(':').next().unwrap_or(full);
            let attrs = inner.get(name_end..).unwrap_or("");
            if self_closing {
                pending_close = Some(name);
            }
            return Some(Tag { name, attrs, closing });
        }
    })
}

/// A read-only view of a ZIP archive.
struct Zip<'a> {
    data: &'a [u8],
    entries: Vec<Entry>,
}

struct Entry {
    name: String,
    method: u16,
    compressed: usize,
    size: usize,
    offset: usize,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2)
        .and_then(|s| s.try_into().ok())
        .map(u16::from_le_bytes)
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    b.get(at..at + 8)
        .and_then(|s| s.try_into().ok())
        .map(u64::from_le_bytes)
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4)
        .and_then(|s| s.try_into().ok())
        .map(u32::from_le_bytes)
}

impl<'a> Zip<'a> {
    fn open(data: &'a [u8]) -> std::result::Result<Self, String> {
        let bad = || "not a ZIP archive (3MF files are ZIP)".to_owned();
        let min = data.len().checked_sub(22).ok_or_else(bad)?;
        let low = min.saturating_sub(65_535);
        let eocd = (low..=min)
            .rev()
            .find(|&i| u32_at(data, i) == Some(0x0605_4b50))
            .ok_or_else(bad)?;
        let mut count = usize::from(u16_at(data, eocd + 10).ok_or_else(bad)?);
        let mut at = u32_at(data, eocd + 16).ok_or_else(bad)? as usize;
        if at == 0xFFFF_FFFF || count == 0xFFFF {
            // ZIP64: the locator just before the end record points at a
            // 64-bit end record with the real count and offset.
            let loc = eocd.checked_sub(20).ok_or_else(bad)?;
            if u32_at(data, loc) != Some(0x0706_4b50) {
                return Err("broken ZIP64 locator".to_owned());
            }
            let rec = u64_at(data, loc + 8)
                .and_then(|v| usize::try_from(v).ok())
                .ok_or_else(bad)?;
            if u32_at(data, rec) != Some(0x0606_4b50) {
                return Err("broken ZIP64 end record".to_owned());
            }
            count = u64_at(data, rec + 32)
                .and_then(|v| usize::try_from(v).ok())
                .ok_or_else(bad)?;
            at = u64_at(data, rec + 48)
                .and_then(|v| usize::try_from(v).ok())
                .ok_or_else(bad)?;
        }
        let mut entries = Vec::with_capacity(count.min(1 << 16));
        for _ in 0..count {
            if u32_at(data, at) != Some(0x0201_4b50) {
                return Err("broken ZIP central directory".to_owned());
            }
            let method = u16_at(data, at + 10).ok_or_else(bad)?;
            let mut compressed = u32_at(data, at + 20).ok_or_else(bad)? as usize;
            let mut size = u32_at(data, at + 24).ok_or_else(bad)? as usize;
            let name_len = usize::from(u16_at(data, at + 28).ok_or_else(bad)?);
            let extra_len = usize::from(u16_at(data, at + 30).ok_or_else(bad)?);
            let comment_len = usize::from(u16_at(data, at + 32).ok_or_else(bad)?);
            let mut offset = u32_at(data, at + 42).ok_or_else(bad)? as usize;
            let name =
                String::from_utf8_lossy(data.get(at + 46..at + 46 + name_len).ok_or_else(bad)?).into_owned();
            // ZIP64 extra field: 64-bit values for the fields set to all ones, in this order.
            let extra = data
                .get(at + 46 + name_len..at + 46 + name_len + extra_len)
                .unwrap_or(&[]);
            let mut e = 0;
            while let (Some(id), Some(len)) = (u16_at(extra, e), u16_at(extra, e + 2)) {
                if id == 1 {
                    let body = extra.get(e + 4..e + 4 + usize::from(len)).unwrap_or(&[]);
                    let mut f = 0;
                    for v in [&mut size, &mut compressed, &mut offset] {
                        if *v == 0xFFFF_FFFF
                            && let Some(x) = u64_at(body, f).and_then(|x| usize::try_from(x).ok())
                        {
                            *v = x;
                            f += 8;
                        }
                    }
                }
                e += 4 + usize::from(len);
            }
            entries.push(Entry {
                name,
                method,
                compressed,
                size,
                offset,
            });
            at += 46 + name_len + extra_len + comment_len;
        }
        Ok(Self { data, entries })
    }

    fn read(&self, name: &str) -> std::result::Result<Vec<u8>, String> {
        let e = self
            .entries
            .iter()
            .find(|e| e.name == name || e.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("{name} is missing from the archive"))?;
        if e.size > MAX_ENTRY {
            return Err(format!("{name} is too large"));
        }
        let h = e.offset;
        if u32_at(self.data, h) != Some(0x0403_4b50) {
            return Err(format!("{name}: broken local header"));
        }
        let name_len = usize::from(u16_at(self.data, h + 26).unwrap_or(0));
        let extra_len = usize::from(u16_at(self.data, h + 28).unwrap_or(0));
        let start = h + 30 + name_len + extra_len;
        let raw = self
            .data
            .get(start..start + e.compressed)
            .ok_or_else(|| format!("{name}: truncated"))?;
        match e.method {
            0 => Ok(raw.to_vec()),
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(raw, e.size.max(1))
                .map_err(|err| format!("{name}: deflate error {:?}", err.status)),
            m => Err(format!("{name}: compression method {m} is not supported")),
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    clippy::float_cmp,
    reason = "test archives are tiny; coordinates are exact small integers"
)]
mod tests {
    use super::*;

    #[test]
    fn brim_ear_points_parse_per_object() {
        let text = "brim_points_format_version=0\nobject_id=1|1.5 2.5 -0.1 6 3 4 0 5.5\nobject_id=2|bad\n";
        let ears = parse_brim_ears(text);
        assert_eq!(ears.len(), 1);
        assert_eq!(ears[0].0, 1);
        assert_eq!(ears[0].1, vec![[1.5, 2.5, -0.1, 6.0], [3.0, 4.0, 0.0, 5.5]]);
    }

    /// Format 1 writes five numbers per ear (x, y, z, radius and a trailing -1); no header and format 0 write four.
    #[test]
    fn brim_ear_points_read_each_format() {
        let v1 = "brim_points_format_version=1\nobject_id=1|-13 -7 -10 4 -1 17 -7 -10 3 -1 2 -7 -8 2.5 -1\n";
        assert_eq!(
            parse_brim_ears(v1),
            vec![(
                1,
                vec![
                    [-13.0, -7.0, -10.0, 4.0],
                    [17.0, -7.0, -10.0, 3.0],
                    [2.0, -7.0, -8.0, 2.5]
                ]
            )]
        );
        let bare = "object_id=2|1 2 3 4 5 6 7 8\n";
        assert_eq!(
            parse_brim_ears(bare),
            vec![(2, vec![[1.0, 2.0, 3.0, 4.0], [5.0, 6.0, 7.0, 8.0]])]
        );
        let v0 = "brim_points_format_version=0\nobject_id=2|1 2 3 4 5 6 7 8\n";
        assert_eq!(parse_brim_ears(v0), parse_brim_ears(bare));
        // A format this reader does not know is left out rather than read in the wrong shape.
        assert!(parse_brim_ears("brim_points_format_version=7\nobject_id=1|1 2 3 4 -1\n").is_empty());
    }

    #[test]
    fn brim_ears_without_a_positive_radius_are_dropped() {
        let text = "object_id=1|1 2 3 0 4 5 6 -2 7 8 9 3 1 1 1 NaN\nobject_id=2|1 2 3 -1\n";
        assert_eq!(parse_brim_ears(text), vec![(1, vec![[7.0, 8.0, 9.0, 3.0]])]);
    }

    /// A project like the ones that showed the bug: flat meshes, an item turned on two axes that stands them up,
    /// components that only move them, a per part matrix in the settings that disagrees with the components (it must
    /// be ignored), and format 1 brim ears. Every part lands where item x component puts it and every ear keeps its
    /// place and size.
    #[test]
    fn turned_item_with_moved_parts_and_format_1_ears_loads_in_place() {
        let bytes = turned_project();
        let items = &load_plate_objects(&bytes, "turned.3mf").unwrap()[0].1;
        assert_eq!(items.len(), 1);
        // The item's parts load in its object's space; placed where the item puts them.
        let item = &items[0].clone().placed();
        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(p, q)| (p - q).abs() < 0.01);
        let bounds = |p: &MeshPart| {
            let mut lo = [f32::MAX; 3];
            let mut hi = [f32::MIN; 3];
            for v in &p.positions {
                for k in 0..3 {
                    lo[k] = lo[k].min(v[k]);
                    hi[k] = hi[k].max(v[k]);
                }
            }
            (lo, hi)
        };
        let (lo, hi) = bounds(&item.parts[0]);
        assert!(
            close(lo, [82.7417, 80.4282, 0.0]) && close(hi, [110.7224, 98.8923, 20.0]),
            "{lo:?} {hi:?}"
        );
        let (lo, hi) = bounds(&item.parts[1]);
        assert!(
            close(lo, [90.6519, 87.5933, 5.0]) && close(hi, [100.8122, 95.1913, 15.0]),
            "{lo:?} {hi:?}"
        );
        let legacy = &load_plate_objects_legacy(&bytes, "turned.3mf").unwrap()[0].1;
        let legacy = legacy[0].clone().placed();
        assert_eq!(legacy.brim_points.len(), item.brim_points.len());
        for (a, b) in legacy.brim_points.iter().zip(&item.brim_points) {
            assert!(a.iter().zip(b).all(|(p, q)| (p - q).abs() < 1e-3), "{a:?} {b:?}");
        }
        let ears = &item.brim_points;
        assert_eq!(ears.len(), 3, "{ears:?}");
        for (e, want) in ears.iter().zip([
            [83.7417, 82.1603, 0.0, 4.0],
            [109.7224, 97.1603, 0.0, 3.0],
            [97.7321, 87.9282, 0.0, 2.5],
        ]) {
            assert!(
                e.iter().zip(want).all(|(p, q)| (p - q).abs() < 0.01),
                "{e:?} {want:?}"
            );
        }
    }

    #[test]
    fn ears_in_an_unknown_format_are_left_out_with_a_note() {
        let ears = "brim_points_format_version=9\nobject_id=1|1 2 0 5 -1 3\n";
        let bytes = two_items_with(&[("Metadata/brim_ear_points.txt", ears)]);
        for items in [
            &load_plate_objects(&bytes, "p.3mf").unwrap()[0].1,
            &load_plate_objects_legacy(&bytes, "p.3mf").unwrap()[0].1,
        ] {
            assert!(items.iter().all(|m| m.brim_points.is_empty()));
            assert!(
                items[0].notes.iter().any(|n| n.contains("brim ears")),
                "{:?}",
                items[0].notes
            );
        }
    }

    /// The project of [`turned_item_with_moved_parts_and_format_1_ears_loads_in_place`].
    fn turned_project() -> Vec<u8> {
        let sub = format!(
            r#"<model unit="millimeter"><resources>{}{}</resources></model>"#,
            box_object(1, [-15.0, -10.0, -2.0], [15.0, 10.0, 2.0]),
            box_object(2, [-5.0, -5.0, -1.5], [5.0, 5.0, 1.5])
        );
        let main = r#"<model unit="millimeter" xmlns:p="http://schemas.microsoft.com/3dmanufacturing/production/2015/06"><resources><object id="10" type="model"><components><component p:path="/3D/Objects/object_1.model" objectid="1" transform="1 0 0 0 1 0 0 0 1 2 3 -10"/><component p:path="/3D/Objects/object_1.model" objectid="2" transform="1 0 0 0 1 0 0 0 1 2 3 -12"/></components></object></resources><build><item objectid="10" transform="0.866025404 0.5 0 0 0 1 0.5 -0.866025404 0 100 80 7"/></build></model>"#;
        let settings = r#"<config><object id="10"><metadata key="name" value="turned"/><metadata key="extruder" value="1"/>
<part id="1" subtype="normal_part"><metadata key="name" value="body"/><metadata key="matrix" value="1 0 0 6 0 1 0 9 0 0 1 -30 0 0 0 1"/><metadata key="extruder" value="1"/></part>
<part id="2" subtype="normal_part"><metadata key="name" value="inlay"/><metadata key="matrix" value="1 0 0 6 0 1 0 9 0 0 1 -36 0 0 0 1"/><metadata key="extruder" value="2"/></part>
</object></config>"#;
        let ears =
            "brim_points_format_version=1\nobject_id=1|-13 -7 -10 4 -1 17 -7 -10 3 -1 2 -7 -8 2.5 -1\n";
        zip(&[
            ("3D/3dmodel.model", main.as_bytes(), true),
            ("3D/Objects/object_1.model", sub.as_bytes(), true),
            ("Metadata/model_settings.config", settings.as_bytes(), false),
            ("Metadata/brim_ear_points.txt", ears.as_bytes(), false),
        ])
    }

    /// Builds a ZIP with the given entries, stored or deflated.
    fn zip(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data, deflate) in entries {
            let body = if *deflate {
                miniz_oxide::deflate::compress_to_vec(data, 6)
            } else {
                data.to_vec()
            };
            let offset = out.len() as u32;
            let method: u16 = if *deflate { 8 } else { 0 };
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&[20, 0, 0, 0]);
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&[0; 8]);
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&body);
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&[20, 0, 20, 0, 0, 0]);
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&[0; 8]);
            central.extend_from_slice(&(body.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]);
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let cd_at = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_at.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }

    /// A box as a 3MF mesh object with id `id`.
    fn box_object(id: u32, lo: [f32; 3], hi: [f32; 3]) -> String {
        use std::fmt::Write as _;
        let v: Vec<[f32; 3]> = (0..8)
            .map(|i| {
                [
                    if i & 1 == 0 { lo[0] } else { hi[0] },
                    if i & 2 == 0 { lo[1] } else { hi[1] },
                    if i & 4 == 0 { lo[2] } else { hi[2] },
                ]
            })
            .collect();
        let tris = [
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
        let vs = v.iter().fold(String::new(), |mut acc, p| {
            let _ = write!(acc, r#"<vertex x="{}" y="{}" z="{}"/>"#, p[0], p[1], p[2]);
            acc
        });
        let ts = tris.iter().fold(String::new(), |mut acc, t| {
            let _ = write!(acc, r#"<triangle v1="{}" v2="{}" v3="{}"/>"#, t[0], t[1], t[2]);
            acc
        });
        format!(
            r#"<object id="{id}" type="model"><mesh><vertices>{vs}</vertices><triangles>{ts}</triangles></mesh></object>"#
        )
    }

    /// A Bambu-layout project: build object 10 made of one component per box (mesh objects 1, 2, ...), and
    /// `settings` as `Metadata/model_settings.config`.
    fn project(boxes: &[([f32; 3], [f32; 3])], settings: &str) -> Vec<u8> {
        use std::fmt::Write as _;
        let objects: String = boxes
            .iter()
            .zip(1u32..)
            .map(|((lo, hi), id)| box_object(id, *lo, *hi))
            .collect();
        let sub = format!(r#"<model unit="millimeter"><resources>{objects}</resources></model>"#);
        let comps = (1..=boxes.len()).fold(String::new(), |mut acc, id| {
            let _ = write!(
                acc,
                r#"<component p:path="/3D/Objects/object_1.model" objectid="{id}" transform="1 0 0 0 1 0 0 0 1 0 0 0"/>"#
            );
            acc
        });
        let main = format!(
            r#"<model unit="millimeter" xmlns:p="http://schemas.microsoft.com/3dmanufacturing/production/2015/06"><resources><object id="10" type="model"><components>{comps}</components></object></resources><build><item objectid="10"/></build></model>"#
        );
        zip(&[
            ("3D/3dmodel.model", main.as_bytes(), true),
            ("3D/Objects/object_1.model", sub.as_bytes(), true),
            ("Metadata/model_settings.config", settings.as_bytes(), false),
        ])
    }

    const BODY: ([f32; 3], [f32; 3]) = ([0.0, 0.0, 0.0], [20.0, 20.0, 10.0]);

    #[test]
    fn part_types_load_as_volumes_and_only_printed_parts_count() {
        let settings = r#"<config><object id="10"><metadata key="name" value="subtypes"/>
<part id="1" subtype="normal_part"><metadata key="name" value="body"/></part>
<part id="2" subtype="negative_part"><metadata key="name" value="notch"/></part>
<part id="3" subtype="modifier_part"><metadata key="name" value="dense"/><metadata key="sparse_infill_density" value="80%"/></part>
<part id="4" subtype="support_blocker"><metadata key="name" value="no support"/></part>
<part id="5" subtype="support_enforcer"/>
</object></config>"#;
        let bytes = project(
            &[
                BODY,
                ([17.0, 17.0, 4.0], [23.0, 23.0, 10.0]),
                ([0.0, 0.0, 0.0], [10.0, 20.0, 30.0]),
                ([30.0, 10.0, 0.0], [36.0, 16.0, 4.0]),
                ([30.0, 20.0, -2.0], [36.0, 26.0, 4.0]),
            ],
            settings,
        );
        let mesh = Mesh::load(&bytes, "subtypes.3mf").unwrap();
        assert_eq!(mesh.parts.len(), 1, "only the normal part prints");
        let roles: Vec<(VolumeRole, &str)> = mesh
            .volumes
            .iter()
            .map(|v| (v.role, v.part.name.as_str()))
            .collect();
        assert_eq!(
            roles,
            [
                (VolumeRole::Negative, "notch"),
                (VolumeRole::Modifier, "dense"),
                (VolumeRole::SupportBlocker, "no support"),
                (VolumeRole::SupportEnforcer, "part 5"),
            ]
        );
        assert_eq!(
            mesh.volumes[1].settings,
            serde_json::json!({ "sparse_infill_density": "80%" })
        );
        assert!(mesh.volumes[0].settings.is_null());
        // A modifier above the top, a cut sticking out and a volume under the bed move nothing: the object is
        // its printed part.
        assert_eq!(mesh.bounds(), Some(([0.0, 0.0, 0.0], [20.0, 20.0, 10.0])));
        assert!(mesh.notes.is_empty(), "{:?}", mesh.notes);
        assert!(mesh.part_settings.is_empty());
        // On a plate they are the object's volumes, in the object's space.
        let plate = crate::plate::Plate::single(mesh);
        let o = &plate.objects[0];
        assert_eq!(o.volumes.len(), 4);
        assert!(o.volumes.iter().all(|v| v.transform.is_none()));
    }

    /// Our own app saved filament 1 on every modifier for a while. In its files that number changes nothing, so an
    /// object on filament 2 keeps it inside its modifier; another app's file means it.
    #[test]
    fn filament_1_on_a_modifier_counts_only_in_another_apps_file() {
        let settings = r#"<config><object id="10"><metadata key="extruder" value="2"/><part id="1" subtype="normal_part"/><part id="2" subtype="modifier_part"><metadata key="extruder" value="1"/><metadata key="wall_loops" value="5"/></part></object></config>"#;
        for (app, want) in [("SlicerX", None), ("BambuStudio-02.08.02.61", Some(1))] {
            let model = format!(
                r#"<model unit="millimeter"><metadata name="Application">{app}</metadata><resources>{}{}<object id="10" type="model"><components><component objectid="1"/><component objectid="2"/></components></object></resources><build><item objectid="10"/></build></model>"#,
                box_object(1, [0.0; 3], [10.0; 3]),
                box_object(2, [5.0, 0.0, 0.0], [10.0; 3]),
            );
            let bytes = zip(&[
                ("3D/3dmodel.model", model.as_bytes(), true),
                ("Metadata/model_settings.config", settings.as_bytes(), false),
            ]);
            for plates in [
                load_plate_objects(&bytes, "p.3mf").unwrap(),
                load_plate_objects_legacy(&bytes, "p.3mf").unwrap(),
            ] {
                let of = &plates[0].1[0].volumes[0].settings;
                assert_eq!(of["wall_loops"], "5", "{app}");
                let wall = of
                    .get("outer_wall_filament_id")
                    .and_then(serde_json::Value::as_u64);
                assert_eq!(wall, want, "{app}: {of}");
            }
        }
    }

    #[test]
    fn a_negative_part_listed_first_is_still_a_cut() {
        let settings = r#"<config><object id="10"><part id="1" subtype="negative_part"/><part id="2" subtype="normal_part"/></object></config>"#;
        let bytes = project(&[([5.0, 5.0, -1.0], [15.0, 15.0, 11.0]), BODY], settings);
        let mesh = Mesh::load(&bytes, "first.3mf").unwrap();
        assert_eq!(mesh.parts.len(), 1);
        assert_eq!(mesh.volumes.len(), 1);
        assert_eq!(mesh.volumes[0].role, VolumeRole::Negative);
    }

    #[test]
    fn unknown_part_types_print_and_are_named() {
        let settings = r#"<config><object id="10">
<part id="1" subtype="banana_part"><metadata key="name" value="odd"/><metadata key="not_a_real_key" value="1"/></part>
<part id="2" subtype=""/>
</object></config>"#;
        let bytes = project(&[BODY, ([30.0, 0.0, 0.0], [40.0, 10.0, 10.0])], settings);
        let mesh = Mesh::load(&bytes, "odd.3mf").unwrap();
        assert_eq!(mesh.parts.len(), 2, "an unknown or empty type prints");
        assert!(mesh.volumes.is_empty());
        assert!(
            mesh.notes
                .iter()
                .any(|n| n.contains("odd") && n.contains("banana_part")),
            "{:?}",
            mesh.notes
        );
        assert!(
            mesh.notes.iter().any(|n| n.contains("not_a_real_key")),
            "{:?}",
            mesh.notes
        );
    }

    #[test]
    fn part_type_metadata_replaces_the_subtype() {
        for key in ["volume_type", "part_type"] {
            let settings = format!(
                r#"<config><object id="10"><part id="1" subtype="normal_part"/><part id="2" subtype="normal_part"><metadata key="{key}" value="support_blocker"/></part></object></config>"#
            );
            let bytes = project(&[BODY, ([0.0, 0.0, 10.0], [20.0, 20.0, 12.0])], &settings);
            let mesh = Mesh::load(&bytes, "legacy.3mf").unwrap();
            assert_eq!(mesh.parts.len(), 1, "{key}");
            assert_eq!(mesh.volumes[0].role, VolumeRole::SupportBlocker, "{key}");
        }
    }

    #[test]
    fn object_settings_go_under_part_settings() {
        // Two printed parts with the same name: the one with settings of its own gets its id in its name.
        let settings = r#"<config><object id="10"><metadata key="name" value="obj"/><metadata key="extruder" value="1"/><metadata key="wall_loops" value="2"/><metadata key="sparse_infill_density" value="20%"/>
<part id="1" subtype="normal_part"><metadata key="wall_loops" value="3"/><metadata key="matrix" value="1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 1"/><metadata key="source_object_id" value="0"/></part>
<part id="2" subtype="normal_part"/>
<part id="3" subtype="modifier_part"><metadata key="wall_loops" value="6"/></part>
</object></config>"#;
        let bytes = project(
            &[
                BODY,
                ([30.0, 0.0, 0.0], [40.0, 10.0, 10.0]),
                ([0.0, 0.0, 5.0], [20.0, 20.0, 10.0]),
            ],
            settings,
        );
        let mesh = Mesh::load(&bytes, "ladder.3mf").unwrap();
        assert_eq!(mesh.parts.len(), 2);
        // Both printed parts carry the object's settings; the first its own wall count over them.
        assert_eq!(mesh.part_settings.len(), 2);
        let first = &mesh.part_settings[0];
        assert_eq!(first.0, mesh.parts[0].name);
        assert_ne!(
            mesh.parts[0].name, mesh.parts[1].name,
            "settings go by name, so the names differ"
        );
        assert_eq!(
            first.1,
            serde_json::json!({ "wall_loops": "3", "sparse_infill_density": "20%" })
        );
        assert_eq!(
            mesh.part_settings[1].1,
            serde_json::json!({ "wall_loops": "2", "sparse_infill_density": "20%" })
        );
        // The modifier keeps the object's settings under its own.
        assert_eq!(
            mesh.volumes[0].settings,
            serde_json::json!({ "wall_loops": "6", "sparse_infill_density": "20%" })
        );
    }

    /// Two objects whose meshes have no name both call their part "part 1". On a plate read as one mesh each still
    /// finds its own settings by name, or none.
    #[test]
    fn parts_of_two_objects_keep_their_own_settings_on_one_mesh() {
        let model = format!(
            r#"<model unit="millimeter"><resources>{}<object id="10" type="model"><components><component objectid="2"/></components></object><object id="20" type="model"><components><component objectid="2" transform="1 0 0 0 1 0 0 0 1 60 0 0"/></components></object></resources><build><item objectid="10"/><item objectid="20"/></build></model>"#,
            CUBE_OBJECT.replace(r#" name="cube""#, "")
        );
        let five = r#"<metadata key="wall_loops" value="5"/>"#;
        let two = r#"<metadata key="wall_loops" value="2"/>"#;
        for (a, b, want) in [
            (five, two, [Some("5"), Some("2")]),
            (five, "", [Some("5"), None]),
            ("", two, [None, Some("2")]),
            (five, five, [Some("5"), Some("5")]),
        ] {
            let settings =
                format!(r#"<config><object id="10">{a}</object><object id="20">{b}</object></config>"#);
            let bytes = zip(&[
                ("3D/3dmodel.model", model.as_bytes(), true),
                ("Metadata/model_settings.config", settings.as_bytes(), false),
            ]);
            let mesh = load_plates(&bytes, "p.3mf").unwrap().remove(0).1;
            // As the slice looks a part's settings up.
            let got: Vec<Option<&str>> = mesh
                .parts
                .iter()
                .map(|p| {
                    mesh.part_settings
                        .iter()
                        .find(|(n, _)| *n == p.name)
                        .and_then(|(_, s)| s["wall_loops"].as_str())
                })
                .collect();
            assert_eq!(got, want, "{:?}", mesh.part_settings);
        }
    }

    #[test]
    fn an_older_project_splits_its_mesh_by_triangle_ranges() {
        // One mesh object of two boxes (12 triangles each), the second a negative part.
        let a = box_object(1, [0.0, 0.0, 0.0], [20.0, 20.0, 10.0]);
        let b = box_object(1, [5.0, 5.0, -1.0], [15.0, 15.0, 11.0]);
        let verts =
            |s: &str| s[s.find("<vertices>").unwrap() + 10..s.find("</vertices>").unwrap()].to_owned();
        let tris = |s: &str, off: u32| -> String {
            use std::fmt::Write as _;
            let body = &s[s.find("<triangles>").unwrap() + 11..s.find("</triangles>").unwrap()];
            body.split("/>")
                .filter(|t| t.contains("v1"))
                .fold(String::new(), |mut acc, t| {
                    let n: Vec<u32> = t.split('"').filter_map(|x| x.parse().ok()).collect();
                    let _ = write!(
                        acc,
                        r#"<triangle v1="{}" v2="{}" v3="{}"/>"#,
                        n[0] + off,
                        n[1] + off,
                        n[2] + off
                    );
                    acc
                })
        };
        let model = format!(
            r#"<model unit="millimeter"><resources><object id="1" type="model"><mesh><vertices>{}{}</vertices><triangles>{}{}</triangles></mesh></object></resources><build><item objectid="1"/></build></model>"#,
            verts(&a),
            verts(&b),
            tris(&a, 0),
            tris(&b, 8)
        );
        let settings = r#"<config><object id="1"><metadata key="name" value="old"/>
<volume firstid="0" lastid="11"><metadata key="name" value="body"/><metadata key="extruder" value="2"/></volume>
<volume firstid="12" lastid="23"><metadata key="name" value="hole"/><metadata key="volume_type" value="negative_part"/></volume>
</object></config>"#;
        let bytes = zip(&[
            ("3D/3dmodel.model", model.as_bytes(), true),
            ("Metadata/model_settings.config", settings.as_bytes(), false),
        ]);
        let mesh = Mesh::load(&bytes, "old.3mf").unwrap();
        assert_eq!(mesh.parts.len(), 1);
        assert_eq!(mesh.parts[0].name, "body");
        assert_eq!(mesh.parts[0].slot, 2);
        assert_eq!(mesh.parts[0].triangles.len(), 12);
        assert_eq!(mesh.volumes.len(), 1);
        assert_eq!(mesh.volumes[0].role, VolumeRole::Negative);
        assert_eq!(mesh.volumes[0].part.triangles.len(), 12);
        assert_eq!(mesh.bounds(), Some(([0.0, 0.0, 0.0], [20.0, 20.0, 10.0])));
    }

    #[test]
    fn each_plate_keeps_its_own_part_types() {
        // Objects 10 and 20 on plates 1 and 2, each a body with a negative part; their part ids repeat.
        let sub = format!(
            r#"<model unit="millimeter"><resources>{}{}</resources></model>"#,
            box_object(1, [0.0, 0.0, 0.0], [20.0, 20.0, 10.0]),
            box_object(2, [5.0, 5.0, -1.0], [15.0, 15.0, 11.0])
        );
        let comp = |id: u32| {
            format!(
                r#"<component p:path="/3D/Objects/object_1.model" objectid="{id}" transform="1 0 0 0 1 0 0 0 1 0 0 0"/>"#
            )
        };
        let main = format!(
            r#"<model unit="millimeter" xmlns:p="http://schemas.microsoft.com/3dmanufacturing/production/2015/06"><resources>
<object id="10" type="model"><components>{a}{b}</components></object>
<object id="20" type="model"><components>{a}{b}</components></object>
</resources><build><item objectid="10"/><item objectid="20" transform="1 0 0 0 1 0 0 0 1 300 0 0"/></build></model>"#,
            a = comp(1),
            b = comp(2)
        );
        let settings = r#"<config>
<object id="10"><part id="1" subtype="normal_part"/><part id="2" subtype="negative_part"/></object>
<object id="20"><part id="1" subtype="normal_part"/><part id="2" subtype="modifier_part"><metadata key="wall_loops" value="5"/></part></object>
<plate><metadata key="plater_id" value="1"/><model_instance><metadata key="object_id" value="10"/></model_instance></plate>
<plate><metadata key="plater_id" value="2"/><model_instance><metadata key="object_id" value="20"/></model_instance></plate>
</config>"#;
        let bytes = zip(&[
            ("3D/3dmodel.model", main.as_bytes(), true),
            ("3D/Objects/object_1.model", sub.as_bytes(), true),
            ("Metadata/model_settings.config", settings.as_bytes(), false),
        ]);
        let plates = load_plates(&bytes, "two.3mf").unwrap();
        assert_eq!(plates.len(), 2);
        let (first_plate, first) = &plates[0];
        let (second_plate, second) = &plates[1];
        assert_eq!((*first_plate, *second_plate), (1, 2));
        assert_eq!(first.volumes.len(), 1);
        assert_eq!(first.volumes[0].role, VolumeRole::Negative);
        assert_eq!(second.volumes.len(), 1);
        assert_eq!(second.volumes[0].role, VolumeRole::Modifier);
        assert_eq!(
            second.volumes[0].settings,
            serde_json::json!({ "wall_loops": "5" })
        );
        // Plate 2's volume sits with its object, 300 mm along.
        let x0 = second.volumes[0]
            .part
            .positions
            .iter()
            .map(|p| p[0])
            .fold(f32::MAX, f32::min);
        assert!((x0 - 305.0).abs() < 1e-3, "{x0}");
        // One build item per mesh keeps its volumes too.
        let items = load_plate_objects(&bytes, "two.3mf").unwrap();
        assert_eq!(items[1].1[0].volumes.len(), 1);
        // One plate asked for: its meshes alone, the same as the whole file gives them; the first when none is named,
        // and none for a plate the file does not have.
        for (n, meshes) in &items {
            let (got_n, got) = load_plate_items(&bytes, "two.3mf", Some(*n)).unwrap().unwrap();
            assert_eq!((got_n, format!("{got:?}")), (*n, format!("{meshes:?}")));
        }
        assert_eq!(
            load_plate_items(&bytes, "two.3mf", None)
                .unwrap()
                .map(|(n, m)| (n, format!("{m:?}"))),
            Some((1, format!("{:?}", items[0].1)))
        );
        assert!(load_plate_items(&bytes, "two.3mf", Some(3)).unwrap().is_none());
        // The count is of every plate with a printed part, whichever one was made.
        assert_eq!(load_plate_items_counted(&bytes, "two.3mf", Some(2)).unwrap().1, 2);
        // A plate 1 with no printed part (its object only cuts): plate 2 is the first, as it is in the whole file.
        let cutting = settings.replace(
            r#"<object id="10"><part id="1" subtype="normal_part"/>"#,
            r#"<object id="10"><part id="1" subtype="negative_part"/>"#,
        );
        let bytes = zip(&[
            ("3D/3dmodel.model", main.as_bytes(), true),
            ("3D/Objects/object_1.model", sub.as_bytes(), true),
            ("Metadata/model_settings.config", cutting.as_bytes(), false),
        ]);
        let all = load_plate_objects(&bytes, "two.3mf").unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(
            load_plate_items(&bytes, "two.3mf", None)
                .unwrap()
                .map(|(n, m)| (n, format!("{m:?}"))),
            Some((2, format!("{:?}", all[0].1)))
        );
        assert!(load_plate_items(&bytes, "two.3mf", Some(1)).unwrap().is_none());
        assert_eq!(load_plate_items_counted(&bytes, "two.3mf", None).unwrap().1, 1);
    }

    #[test]
    fn volumes_and_part_settings_are_part_of_the_content_hash() {
        let plain = r#"<config><object id="10"><part id="1" subtype="normal_part"/><part id="2" subtype="normal_part"/></object></config>"#;
        let cut = r#"<config><object id="10"><part id="1" subtype="normal_part"/><part id="2" subtype="negative_part"/></object></config>"#;
        let boxes = [BODY, ([5.0, 5.0, -1.0], [15.0, 15.0, 11.0])];
        let a = Mesh::load(&project(&boxes, plain), "a.3mf").unwrap();
        let b = Mesh::load(&project(&boxes, cut), "b.3mf").unwrap();
        assert_ne!(a.content_hash(), b.content_hash());
        // Without volumes or settings the hash is the parts' alone, as before.
        let parts_only = Mesh {
            name: a.name.clone(),
            parts: a.parts.clone(),
            ..Mesh::default()
        };
        assert_eq!(a.content_hash(), parts_only.content_hash());
    }

    #[test]
    fn a_raw_copy_keeps_volumes_part_settings_and_notes() {
        // The web build hands later workers a raw copy of a loaded mesh; a copy without its volumes would print
        // the cut solid and drop the modifier in that worker's layers.
        let settings = r#"<config><object id="10"><metadata key="wall_loops" value="3"/>
<part id="1" subtype="normal_part"/>
<part id="2" subtype="negative_part"><metadata key="name" value="hole"/></part>
<part id="3" subtype="modifier_part"><metadata key="sparse_infill_density" value="80%"/></part>
<part id="4" subtype="banana_part"/>
</object></config>"#;
        let mesh = Mesh::load(
            &project(
                &[
                    BODY,
                    ([5.0, 5.0, -1.0], [15.0, 15.0, 11.0]),
                    ([0.0, 0.0, 0.0], [10.0, 20.0, 10.0]),
                    ([30.0, 0.0, 0.0], [40.0, 10.0, 10.0]),
                ],
                settings,
            ),
            "raw.3mf",
        )
        .unwrap();
        assert_eq!(mesh.volumes.len(), 2);
        assert!(!mesh.part_settings.is_empty() && !mesh.notes.is_empty());
        let copy = Mesh::load(&mesh.to_raw(), "raw.3mf").unwrap();
        assert_eq!(copy.content_hash(), mesh.content_hash());
        assert_eq!(copy.volumes.len(), 2);
        assert_eq!(copy.volumes[0].role, VolumeRole::Negative);
        assert_eq!(copy.volumes[0].part.name, "hole");
        assert_eq!(copy.volumes[0].part.positions, mesh.volumes[0].part.positions);
        assert_eq!(copy.volumes[1].settings, mesh.volumes[1].settings);
        assert_eq!(copy.part_settings, mesh.part_settings);
        assert_eq!(copy.notes, mesh.notes);
        assert_eq!(mesh.settings, serde_json::json!({ "wall_loops": "3" }));
        assert_eq!(copy.settings, mesh.settings);
        // A mesh with none of them writes no block.
        let bare = Mesh {
            name: mesh.name.clone(),
            parts: mesh.parts.clone(),
            ..Mesh::default()
        };
        assert!(!bare.to_raw().windows(4).any(|w| w == b"SXVL"));
    }

    #[test]
    fn metadata_values_are_unescaped() {
        assert_eq!(
            unescape("a &amp; b &lt;c&gt; &quot;d&quot; &#65;&#x42;"),
            "a & b <c> \"d\" AB"
        );
        assert_eq!(unescape("no entities"), "no entities");
        assert_eq!(unescape("broken &amp"), "broken &amp");
    }

    const CUBE_OBJECT: &str = r#"<object id="2" name="cube" type="model"><mesh><vertices>
<vertex x="0" y="0" z="0"/><vertex x="10" y="0" z="0"/><vertex x="10" y="10" z="0"/><vertex x="0" y="10" z="0"/>
<vertex x="0" y="0" z="10"/><vertex x="10" y="0" z="10"/><vertex x="10" y="10" z="10"/><vertex x="0" y="10" z="10"/>
</vertices><triangles>
<triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="3" v3="2"/><triangle v1="4" v2="5" v3="6"/><triangle v1="4" v2="6" v3="7"/>
<triangle v1="0" v2="1" v3="5"/><triangle v1="0" v2="5" v3="4"/><triangle v1="1" v2="2" v3="6"/><triangle v1="1" v2="6" v3="5"/>
<triangle v1="2" v2="3" v3="7"/><triangle v1="2" v2="7" v3="6"/><triangle v1="3" v2="0" v3="4"/><triangle v1="3" v2="4" v3="7"/>
</triangles></mesh></object>"#;

    /// The raw parts format with a paint block: one part, slot `slot`, the cube's corners and triangles, and
    /// `(layer, triangle, text)` paint.
    fn raw_painted_cube(slot: u8, paint: &[(u8, u32, &str)]) -> Vec<u8> {
        let corners: [[f32; 3]; 8] = [
            [0., 0., 0.],
            [10., 0., 0.],
            [10., 10., 0.],
            [0., 10., 0.],
            [0., 0., 10.],
            [10., 0., 10.],
            [10., 10., 10.],
            [0., 10., 10.],
        ];
        let tris: [[u32; 3]; 12] = [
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
        let mut b = b"SXMP".to_vec();
        b.extend_from_slice(&1u32.to_le_bytes());
        b.push(slot);
        b.extend_from_slice(&4u16.to_le_bytes());
        b.extend_from_slice(b"cube");
        b.extend_from_slice(&8u32.to_le_bytes());
        for c in corners.iter().flatten() {
            b.extend_from_slice(&c.to_le_bytes());
        }
        b.extend_from_slice(&12u32.to_le_bytes());
        for i in tris.iter().flatten() {
            b.extend_from_slice(&i.to_le_bytes());
        }
        let layers: Vec<u8> = (0..4).filter(|l| paint.iter().any(|p| p.0 == *l)).collect();
        b.extend_from_slice(b"SXPT");
        b.extend_from_slice(&(layers.len() as u32).to_le_bytes());
        for l in layers {
            let list: Vec<_> = paint.iter().filter(|p| p.0 == l).collect();
            b.extend_from_slice(&0u32.to_le_bytes());
            b.push(l);
            b.extend_from_slice(&(list.len() as u32).to_le_bytes());
            for (_, t, text) in list {
                b.extend_from_slice(&t.to_le_bytes());
                b.extend_from_slice(&(text.len() as u16).to_le_bytes());
                b.extend_from_slice(text.as_bytes());
            }
        }
        b
    }

    #[test]
    fn raw_paint_loads_as_the_same_3mf_paint() {
        use std::fmt::Write as _;
        // Real paint texts from a painted keychain, a whole triangle in each of two filaments, and seam, support and
        // fuzzy skin paint: the painted pieces must come out the same either way, the part's own filament left out.
        let paint: &[(u8, u32, &str)] = &[
            (0, 0, "4"),
            (0, 2, "8"),
            (0, 5, "004044244640446400AA603"),
            (0, 8, "0044244244434404424464340446400A6440446400A2044244A33"),
            (1, 3, "4"),
            (2, 4, "8"),
            (2, 9, "04044244640446400AA6044244244A2"),
            (3, 6, "4"),
        ];
        let attr =
            |l: u8| ["paint_color", "paint_seam", "paint_supports", "paint_fuzzy_skin"][usize::from(l)];
        // The cube with each triangle's paint attributes, as the app's project writer puts them.
        let mut pieces = CUBE_OBJECT.split("<triangle ");
        let mut obj = pieces.next().unwrap_or_default().to_owned();
        for (i, rest) in pieces.enumerate() {
            obj.push_str("<triangle ");
            for (l, t, text) in paint {
                if *t as usize == i {
                    let _ = write!(obj, r#"{}="{text}" "#, attr(*l));
                }
            }
            obj.push_str(rest);
        }
        let model = format!(
            r#"<model unit="millimeter"><resources>{obj}</resources><build><item objectid="2"/></build></model>"#
        );
        let settings = r#"<config><object id="2"><metadata key="extruder" value="2"/></object></config>"#;
        let three = Mesh::load(
            &zip(&[
                ("3D/3dmodel.model", model.as_bytes(), true),
                ("Metadata/model_settings.config", settings.as_bytes(), false),
            ]),
            "cube.3mf",
        )
        .unwrap();
        let raw = Mesh::load(&raw_painted_cube(2, paint), "cube").unwrap();
        let (a, b) = (&three.parts[0], &raw.parts[0]);
        assert_eq!(a.slot, 2);
        assert_eq!(b.slot, 2);
        assert_eq!(a.positions, b.positions);
        assert_eq!(a.triangles, b.triangles);
        assert!(
            !b.paint.is_empty()
                && !b.seam_paint.is_empty()
                && !b.support_paint.is_empty()
                && !b.fuzzy_paint.is_empty()
        );
        assert!(
            b.paint.iter().all(|f| f.state != 2),
            "the part's own filament is left out"
        );
        assert_eq!(a.paint, b.paint);
        assert_eq!(a.seam_paint, b.seam_paint);
        assert_eq!(a.support_paint, b.support_paint);
        assert_eq!(a.fuzzy_paint, b.fuzzy_paint);
        // A paint block cut short is refused, not read as garbage.
        let bytes = raw_painted_cube(2, paint);
        assert!(Mesh::from_raw(&bytes[..bytes.len() - 3], "cube").is_err());
    }

    #[test]
    fn plain_3mf_with_transform() {
        let model = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources>{CUBE_OBJECT}</resources><build><item objectid="2" transform="1 0 0 0 1 0 0 0 1 100 50 0"/></build></model>"#
        );
        let bytes = zip(&[("3D/3dmodel.model", model.as_bytes(), true)]);
        let mesh = Mesh::load(&bytes, "cube.3mf").unwrap();
        assert_eq!(mesh.parts.len(), 1);
        assert_eq!(mesh.triangle_count(), 12);
        let (lo, hi) = mesh.bounds().unwrap();
        assert_eq!(lo, [100.0, 50.0, 0.0]);
        assert_eq!(hi, [110.0, 60.0, 10.0]);
    }

    #[test]
    fn production_components_and_slots() {
        let sub = format!(r#"<model unit="millimeter"><resources>{CUBE_OBJECT}</resources></model>"#);
        let main = r#"<model unit="millimeter" xmlns:p="http://schemas.microsoft.com/3dmanufacturing/production/2015/06"><resources>
<object id="5" type="model"><components>
<component p:path="/3D/Objects/object_1.model" objectid="2" transform="1 0 0 0 1 0 0 0 1 0 0 0"/>
<component p:path="/3D/Objects/object_1.model" objectid="2" transform="1 0 0 0 1 0 0 0 1 20 0 0"/>
</components></object></resources><build><item objectid="5"/></build></model>"#;
        let rels = r#"<Relationships><Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>"#;
        let settings = r#"<config><object id="5"><metadata key="extruder" value="3"/><part id="2" subtype="normal_part"><metadata key="extruder" value="2"/></part></object></config>"#;
        let bytes = zip(&[
            ("_rels/.rels", rels.as_bytes(), false),
            ("3D/3dmodel.model", main.as_bytes(), true),
            ("3D/Objects/object_1.model", sub.as_bytes(), true),
            ("Metadata/model_settings.config", settings.as_bytes(), false),
        ]);
        let mesh = Mesh::load(&bytes, "plate.3mf").unwrap();
        assert_eq!(mesh.parts.len(), 2);
        assert_eq!(mesh.parts[0].slot, 2);
        let (lo, hi) = mesh.bounds().unwrap();
        assert_eq!(lo[0], 0.0);
        assert_eq!(hi[0], 30.0);
    }

    #[test]
    fn components_that_repeat_a_mesh_without_end_are_refused() {
        use std::fmt::Write as _;
        // Each level holds the level below four times: 4^15 cubes from a file under 2 KB.
        let mut objects = CUBE_OBJECT.to_owned();
        for id in 3..18 {
            let parts = format!(
                r#"<component objectid="{}" transform="1 0 0 0 1 0 0 0 1 0 0 0"/>"#,
                id - 1
            )
            .repeat(4);
            let _ = write!(
                objects,
                r#"<object id="{id}" type="model"><components>{parts}</components></object>"#
            );
        }
        let model = format!(
            r#"<model unit="millimeter"><resources>{objects}</resources><build><item objectid="17"/></build></model>"#
        );
        let bytes = zip(&[("3D/3dmodel.model", model.as_bytes(), true)]);
        let t = std::time::Instant::now();
        let err = Mesh::load(&bytes, "bomb.3mf").unwrap_err().to_string();
        assert!(err.contains("too many"), "{err}");
        assert!(t.elapsed().as_secs() < 2);
        // Empty objects repeated the same way cost time without memory, and are refused too.
        let empty = model.replace(
            CUBE_OBJECT,
            r#"<object id="2" type="model"><mesh><vertices/><triangles/></mesh></object>"#,
        );
        let bytes = zip(&[("3D/3dmodel.model", empty.as_bytes(), true)]);
        assert!(Mesh::load(&bytes, "bomb.3mf").is_err());
        assert!(t.elapsed().as_secs() < 10);
    }

    #[test]
    fn bambu_plates() {
        let model = format!(
            r#"<model unit="millimeter"><resources>{CUBE_OBJECT}<object id="3" type="model"><components><component objectid="2" transform="1 0 0 0 1 0 0 0 1 300 0 0"/></components></object></resources><build><item objectid="2"/><item objectid="3"/></build></model>"#
        );
        let settings = r#"<config><plate><metadata key="plater_id" value="1"/><model_instance><metadata key="object_id" value="2"/></model_instance></plate><plate><metadata key="plater_id" value="2"/><model_instance><metadata key="object_id" value="3"/></model_instance></plate></config>"#;
        let bytes = zip(&[
            ("3D/3dmodel.model", model.as_bytes(), true),
            ("Metadata/model_settings.config", settings.as_bytes(), false),
        ]);
        let plates = load_plates(&bytes, "p.3mf").unwrap();
        assert_eq!(plates.len(), 2);
        assert_eq!(plates[1].0, 2);
        assert_eq!(plates[1].1.bounds().unwrap().0[0], 300.0);
        assert_eq!(Mesh::load(&bytes, "p.3mf").unwrap().parts.len(), 1);
    }

    /// Each plate lists the instances it holds (`object_id` and `instance_id`, the instance's place among the build
    /// items of its object), so two instances of one object on two plates load one on each.
    #[test]
    fn instances_of_one_object_load_on_their_own_plates() {
        let model = format!(
            r#"<model unit="millimeter"><resources>{CUBE_OBJECT}</resources><build><item objectid="2"/><item objectid="2" transform="1 0 0 0 1 0 0 0 1 300 0 0"/></build></model>"#
        );
        let plate = |id: u32, instance: u32| {
            format!(
                r#"<plate><metadata key="plater_id" value="{id}"/><model_instance><metadata key="object_id" value="2"/><metadata key="instance_id" value="{instance}"/></model_instance></plate>"#
            )
        };
        // where the first and second plate's one object starts, in build order and the other way around
        for (first, second, want) in [(0, 1, [0.0, 300.0]), (1, 0, [300.0, 0.0])] {
            let settings = format!("<config>{}{}</config>", plate(1, first), plate(2, second));
            let bytes = zip(&[
                ("3D/3dmodel.model", model.as_bytes(), true),
                ("Metadata/model_settings.config", settings.as_bytes(), false),
            ]);
            for plates in [
                load_plate_objects(&bytes, "p.3mf").unwrap(),
                load_plate_objects_legacy(&bytes, "p.3mf").unwrap(),
            ] {
                let got: Vec<(u32, Vec<f32>)> = plates
                    .iter()
                    .map(|(n, items)| (*n, items.iter().map(|m| m.bounds().unwrap().0[0]).collect()))
                    .collect();
                assert_eq!(got, [(1, vec![want[0]]), (2, vec![want[1]])]);
            }
        }
    }

    /// Copies of one object are build items of the same id, counted by `instance_id`, a copy that does not print too.
    #[test]
    fn copies_of_an_object_load_on_their_own_plates() {
        let model = format!(
            r#"<model unit="millimeter"><resources>{CUBE_OBJECT}</resources><build><item objectid="2" printable="0"/><item objectid="2" transform="1 0 0 0 1 0 0 0 1 128 128 0"/><item objectid="2" transform="1 0 0 0 1 0 0 0 1 435.2 128 0"/></build></model>"#
        );
        let copy = |n: u32| {
            format!(
                r#"<model_instance><metadata key="object_id" value="2"/><metadata key="instance_id" value="{n}"/></model_instance>"#
            )
        };
        let settings = format!(
            r#"<config><plate><metadata key="plater_id" value="1"/>{}{}</plate><plate><metadata key="plater_id" value="2"/>{}</plate></config>"#,
            copy(0),
            copy(1),
            copy(2)
        );
        let bytes = zip(&[
            ("3D/3dmodel.model", model.as_bytes(), true),
            ("Metadata/model_settings.config", settings.as_bytes(), false),
        ]);
        for (reader, plates) in [
            ("geom", load_plate_objects(&bytes, "p.3mf").unwrap()),
            ("legacy", load_plate_objects_legacy(&bytes, "p.3mf").unwrap()),
        ] {
            let at: Vec<(u32, Vec<f32>)> = plates
                .into_iter()
                .map(|(n, items)| {
                    let xs = items
                        .into_iter()
                        .map(|m| m.placed().bounds().unwrap().0[0])
                        .collect();
                    (n, xs)
                })
                .collect();
            assert_eq!(at, [(1, vec![128.0]), (2, vec![435.2])], "{reader}");
        }
    }

    #[test]
    fn each_plate_names_its_own_plate_type() {
        // bed_type as project files write it, curr_bed_type as SlicerX saves it; an object's metadata is not
        // the plate's
        let settings = r#"<config><plate><metadata key="plater_id" value="1"/><metadata key="bed_type" value="Cool Plate"/><model_instance><metadata key="object_id" value="2"/><metadata key="bed_type" value="Engineering Plate"/></model_instance></plate><plate><metadata key="plater_id" value="2"/><metadata key="curr_bed_type" value=" textured cool plate "/></plate><plate><metadata key="plater_id" value="3"/></plate><plate><metadata key="plater_id" value="4"/><metadata key="bed_type" value="SuperTack Plate"/><metadata key="curr_bed_type" value="Cool Plate"/></plate><plate><metadata key="plater_id" value="5"/><metadata key="bed_type" value="Default Plate"/></plate></config>"#;
        let bytes = zip(&[("Metadata/model_settings.config", settings.as_bytes(), false)]);
        let own = |p| plate_bed_type(&bytes, "p.3mf", p).unwrap();
        assert_eq!(own(1).as_deref(), Some("Cool Plate"));
        assert_eq!(own(2).as_deref(), Some("textured cool plate"));
        assert_eq!(own(3), None);
        assert_eq!(own(4).as_deref(), Some("SuperTack Plate"));
        assert_eq!(own(9), None);
        let engine = |p| crate::api::load_3mf_plate_bed_type(&bytes, "p.3mf", p).unwrap();
        assert_eq!(engine(1).as_deref(), Some("Cool Plate"));
        assert_eq!(engine(2).as_deref(), Some("Textured Cool Plate"));
        assert_eq!(engine(3), None);
        assert_eq!(engine(4).as_deref(), Some("Supertack Plate"));
        assert_eq!(engine(5), None);
        // a plain 3MF names none
        let plain = zip(&[("3D/3dmodel.model", b"<model/>", true)]);
        assert_eq!(plate_bed_type(&plain, "p.3mf", 1).unwrap(), None);
    }

    #[test]
    fn a_project_without_plate_entries_is_plate_1() {
        // Object settings in model_settings.config but no <plate> there: one plate numbered 1, as a plain 3MF
        let model = format!(
            r#"<model unit="millimeter"><resources>{CUBE_OBJECT}</resources><build><item objectid="2"/></build></model>"#
        );
        let settings = r#"<config><object id="2"><metadata key="name" value="cube"/><metadata key="extruder" value="1"/></object></config>"#;
        let bytes = zip(&[
            ("3D/3dmodel.model", model.as_bytes(), true),
            ("Metadata/model_settings.config", settings.as_bytes(), false),
        ]);
        for plates in [
            load_plate_objects(&bytes, "p.3mf").unwrap(),
            load_plate_objects_legacy(&bytes, "p.3mf").unwrap(),
        ] {
            assert_eq!(plates.len(), 1);
            assert_eq!(plates[0].0, 1);
            assert_eq!(plates[0].1.len(), 1);
        }
        let plates = crate::api::load_3mf_plates(&bytes, "p.3mf").unwrap();
        assert_eq!(plates.iter().map(|(n, _)| *n).collect::<Vec<_>>(), [1]);
        assert_eq!(plates[0].1.parts.len(), 1);
    }

    /// A two-item model (build items 1 and 2, the second moved 60 mm along X) with the files a project adds.
    fn two_items_with(extra: &[(&str, &str)]) -> Vec<u8> {
        let model = format!(
            r#"<model unit="millimeter"><resources>{CUBE_OBJECT}<object id="3" type="model"><components><component objectid="2" transform="1 0 0 0 1 0 0 0 1 60 0 0"/></components></object></resources><build><item objectid="2"/><item objectid="3"/></build></model>"#
        );
        let mut files: Vec<(&str, &[u8], bool)> = vec![("3D/3dmodel.model", model.as_bytes(), true)];
        files.extend(extra.iter().map(|(n, t)| (*n, t.as_bytes(), false)));
        zip(&files)
    }

    #[test]
    fn painted_ears_go_to_the_build_item_they_name() {
        let ears = "brim_points_format_version=0\nobject_id=2|1 2 0 5\n";
        let bytes = two_items_with(&[("Metadata/brim_ear_points.txt", ears)]);
        let items = &load_plate_objects(&bytes, "p.3mf").unwrap()[0].1;
        assert!(items[0].brim_points.is_empty());
        assert_eq!(items[1].brim_points, vec![[1.0, 2.0, 0.0, 5.0]]);
        // The second item sits at the loader's own build position for the first object's ears.
        let first = "object_id=1|1 2 0 5\n";
        let bytes = two_items_with(&[("Metadata/brim_ear_points.txt", first)]);
        let items = &load_plate_objects(&bytes, "p.3mf").unwrap()[0].1;
        assert_eq!(items[0].brim_points, vec![[1.0, 2.0, 0.0, 5.0]]);
        assert!(items[1].brim_points.is_empty());
        // A plate read as one mesh keeps them.
        let merged = &load_plates(&bytes, "p.3mf").unwrap()[0].1;
        assert_eq!(merged.brim_points, vec![[1.0, 2.0, 0.0, 5.0]]);
    }

    /// The file numbers objects, each once however many copies the build places: the ears of object 2 are not the
    /// second copy of object 1's.
    #[test]
    fn painted_ears_count_an_object_with_copies_once() {
        let model = format!(
            r#"<model unit="millimeter"><resources>{CUBE_OBJECT}<object id="3" type="model"><components><component objectid="2"/></components></object></resources><build><item objectid="2"/><item objectid="2" transform="1 0 0 0 1 0 0 0 1 30 0 0"/><item objectid="3" transform="1 0 0 0 1 0 0 0 1 60 0 0"/></build></model>"#
        );
        for (line, want) in [
            ("object_id=2|1 2 0 5\n", [0, 0, 1]),
            ("object_id=1|1 2 0 5\n", [1, 1, 0]),
        ] {
            let bytes = zip(&[
                ("3D/3dmodel.model", model.as_bytes(), true),
                ("Metadata/brim_ear_points.txt", line.as_bytes(), false),
            ]);
            for items in [
                &load_plate_objects(&bytes, "p.3mf").unwrap()[0].1,
                &load_plate_objects_legacy(&bytes, "p.3mf").unwrap()[0].1,
            ] {
                let ears: Vec<usize> = items.iter().map(|m| m.brim_points.len()).collect();
                assert_eq!(ears, want, "{line}");
            }
        }
    }

    /// The file numbers the ears by object, as it does the height ranges, so an object's ears go to each of its
    /// instances and a second instance does not take the next object's.
    #[test]
    fn painted_ears_go_to_every_instance_of_their_object() {
        let model = format!(
            r#"<model unit="millimeter"><resources>{CUBE_OBJECT}<object id="3" type="model"><components><component objectid="2"/></components></object></resources><build><item objectid="2"/><item objectid="2" transform="1 0 0 0 1 0 0 0 1 30 0 0"/><item objectid="3" transform="1 0 0 0 1 0 0 0 1 60 0 0"/></build></model>"#
        );
        let ear = vec![[1.0, 2.0, 0.0, 5.0]];
        for (number, want) in [(1, [true, true, false]), (2, [false, false, true])] {
            let ears = format!("brim_points_format_version=0\nobject_id={number}|1 2 0 5\n");
            let bytes = zip(&[
                ("3D/3dmodel.model", model.as_bytes(), true),
                ("Metadata/brim_ear_points.txt", ears.as_bytes(), false),
            ]);
            for plates in [
                load_plate_objects(&bytes, "p.3mf").unwrap(),
                load_plate_objects_legacy(&bytes, "p.3mf").unwrap(),
            ] {
                let got: Vec<bool> = plates[0].1.iter().map(|o| o.brim_points == ear).collect();
                assert_eq!(got, want, "ears of object {number}");
            }
            // The metadata gives them where the object's first instance stands.
            let x = if number == 1 { 1.0 } else { 61.0 };
            let meta = metadata(&bytes, "p.3mf").unwrap();
            assert_eq!(meta.brim_ear_points[0].points, [[x, 2.0, 0.0, 5.0]]);
        }
    }

    /// A project's height ranges go to the object the file numbers them by (its place in the build, from 1), with the
    /// keys a range can change. The rest are named; a layer height equal to the project's is left out quietly.
    #[test]
    fn height_ranges_go_to_the_object_the_file_numbers() {
        let ranges = r#"<?xml version="1.0" encoding="utf-8"?>
<objects>
 <object id="2">
  <range min_z="8" max_z="14">
   <option opt_key="layer_height">0.2</option>
   <option opt_key="wall_filament">3</option>
   <option opt_key="extruder">2</option>
  </range>
  <range min_z="15" max_z="15"><option opt_key="wall_loops">4</option></range>
 </object>
</objects>"#;
        let with = |layer_height: &str| {
            let settings = format!(r#"{{"layer_height": "{layer_height}"}}"#);
            two_items_with(&[
                ("Metadata/layer_config_ranges.xml", ranges),
                ("Metadata/project_settings.config", &settings),
            ])
        };
        let bytes = with("0.2");
        let range = crate::HeightRange {
            z_from_mm: 8.0,
            z_to_mm: 14.0,
            settings: serde_json::json!({"wall_filament": "3"}),
            objects: Vec::new(),
        };
        let extruder = "extruder is not applied by this engine (height range)".to_owned();
        for plates in [
            load_plate_objects(&bytes, "p.3mf").unwrap(),
            load_plate_objects_legacy(&bytes, "p.3mf").unwrap(),
        ] {
            let items = &plates[0].1;
            assert!(items[0].height_ranges.is_empty());
            assert!(!items[0].notes.contains(&extruder), "{:?}", items[0].notes);
            // The empty range from 15 to 15 is left out.
            assert_eq!(items[1].height_ranges, std::slice::from_ref(&range));
            assert!(items[1].notes.contains(&extruder), "{:?}", items[1].notes);
            assert!(
                !items[1].notes.iter().any(|n| n.starts_with("layer_height")),
                "{:?}",
                items[1].notes
            );
        }
        // One mesh is one object: ranges that differ between its objects are left out and named.
        let merged = &load_plates(&bytes, "p.3mf").unwrap()[0].1;
        assert!(merged.height_ranges.is_empty());
        assert!(
            merged.notes.iter().any(|n| n.contains("different height ranges")),
            "{:?}",
            merged.notes
        );
        // A range's layer height is kept for the layer plan, whatever the project's, and without a note.
        let items = &load_plate_objects(&with("0.1"), "p.3mf").unwrap()[0].1;
        assert!(items[0].layer_heights.is_empty());
        assert_eq!(
            items[1].layer_heights,
            [crate::RangeLayerHeight {
                z_from_mm: 8.0,
                z_to_mm: 14.0,
                height_mm: 0.2,
            }]
        );
        assert!(
            !items[1].notes.iter().any(|n| n.starts_with("layer_height")),
            "{:?}",
            items[1].notes
        );
        // Objects with different layer heights are one layer height on a merged plate, with a note.
        let merged = &load_plates(&with("0.1"), "p.3mf").unwrap()[0].1;
        assert!(merged.layer_heights.is_empty());
        assert!(
            merged
                .notes
                .contains(&crate::layers::LAYER_HEIGHTS_DIFFER.to_owned()),
            "{:?}",
            merged.notes
        );
        // One that is not a positive number is named.
        let bad = ranges.replace(">0.2</option>", ">0</option>");
        let bytes = two_items_with(&[("Metadata/layer_config_ranges.xml", bad.as_str())]);
        let items = &load_plate_objects(&bytes, "p.3mf").unwrap()[0].1;
        assert!(items[1].layer_heights.is_empty());
        assert!(
            items[1]
                .notes
                .contains(&"layer_height is not applied by this engine (height range)".to_owned()),
            "{:?}",
            items[1].notes
        );
    }

    #[test]
    fn project_layer_marks_are_read_by_plate_and_type() {
        let xml = r##"<?xml version="1.0"?><custom_gcodes_per_layer>
<plate><plate_info id="1"/>
<layer top_z="2.24" type="4" extruder="1" color="" extra="M117 MARK&#10;M300" gcode="custom"/>
<layer top_z="4.48" type="1" extruder="1" color="" extra="" gcode="M601"/>
<layer top_z="6.0" type="0" extruder="2" color="#FF0000" extra="" gcode="M600"/>
<layer top_z="7.0" type="3" extruder="1" color="" extra="" gcode=""/>
<layer top_z="-1" type="1" extruder="1" color="" extra="" gcode=""/></plate>
<plate><plate_info id="2"/><layer top_z="9.0" type="1" extruder="1" color="" extra="" gcode="M601"/></plate>
</custom_gcodes_per_layer>"##;
        let bytes = two_items_with(&[("Metadata/custom_gcode_per_layer.xml", xml)]);
        let one = project_layer_marks(&bytes, 1);
        let kinds: Vec<(&str, f64)> = one.iter().map(|m| (m.kind.as_str(), m.z_mm.unwrap())).collect();
        assert_eq!(
            kinds,
            vec![("custom", 2.24), ("pause", 4.48), ("color_change", 6.0)]
        );
        assert_eq!(one[0].gcode.as_deref(), Some("M117 MARK\nM300"));
        assert_eq!(project_layer_marks(&bytes, 2).len(), 1);
        assert!(project_layer_marks(&bytes, 3).is_empty());
        assert!(project_layer_marks(&two_items_with(&[]), 1).is_empty());
    }

    #[test]
    fn project_tool_changes_are_read_under_the_one_filament_mode_only() {
        let xml = |mode: &str| {
            format!(
                r##"<?xml version="1.0"?><custom_gcodes_per_layer>
<plate><plate_info id="1"/>
<layer top_z="5.0" type="2" extruder="4" color="#202020" extra="" gcode="tool_change"/>
<layer top_z="6.0" type="1" extruder="1" color="" extra="" gcode="M601"/>
<layer top_z="7.0" type="2" extruder="0" color="" extra="" gcode="tool_change"/>
<layer top_z="8.0" type="2" extruder="1" color="" extra="" gcode="tool_change"/>
<mode value="{mode}"/></plate>
<plate><plate_info id="2"/><layer top_z="9.0" type="2" extruder="3" color="" extra="" gcode=""/><mode value="MultiAsSingle"/></plate>
</custom_gcodes_per_layer>"##
            )
        };
        let one = xml("MultiAsSingle");
        let bytes = two_items_with(&[("Metadata/custom_gcode_per_layer.xml", one.as_str())]);
        let m = project_marks(&bytes, 1);
        let got: Vec<(Option<f64>, u32)> = m.tool_changes.iter().map(|c| (c.z_mm, c.filament)).collect();
        // A tool change with no filament (0) is left out; the pause stays a mark of its own.
        assert_eq!(got, vec![(Some(5.0), 4), (Some(8.0), 1)]);
        assert!(m.skipped.is_empty());
        assert_eq!(m.gcode.len(), 1);
        assert_eq!(m.gcode[0].kind, "pause");
        assert_eq!(project_marks(&bytes, 2).tool_changes.len(), 1);
        for mode in ["MultiExtruder", "SingleExtruder"] {
            let several = xml(mode);
            let bytes = two_items_with(&[("Metadata/custom_gcode_per_layer.xml", several.as_str())]);
            let m = project_marks(&bytes, 1);
            assert!(m.tool_changes.is_empty(), "{mode}");
            let notes: Vec<&str> = m.skipped.iter().map(|w| w.message.as_str()).collect();
            assert_eq!(
                notes,
                vec![
                    "Tool change at 5 mm to filament 4 skipped: the project saved it for a plate that prints \
                     several filaments.",
                    "Tool change at 8 mm to filament 1 skipped: the project saved it for a plate that prints \
                     several filaments."
                ],
                "{mode}"
            );
            assert!(
                m.skipped
                    .iter()
                    .all(|w| w.code == crate::output::WarningCode::ToolChangeSkipped)
            );
        }
    }

    #[test]
    fn plate_objects_keep_each_build_item() {
        let model = format!(
            r#"<model unit="millimeter"><resources>{CUBE_OBJECT}<object id="3" type="model"><components><component objectid="2" transform="1 0 0 0 1 0 0 0 1 60 0 0"/></components></object></resources><build><item objectid="2"/><item objectid="3"/></build></model>"#
        );
        let settings = r#"<config><object id="3"><metadata key="name" value="right"/><part id="2"><metadata key="name" value="a part"/></part></object><plate><metadata key="plater_id" value="1"/><model_instance><metadata key="object_id" value="2"/></model_instance><model_instance><metadata key="object_id" value="3"/></model_instance></plate></config>"#;
        let bytes = zip(&[
            ("3D/3dmodel.model", model.as_bytes(), true),
            ("Metadata/model_settings.config", settings.as_bytes(), false),
        ]);
        let plates = load_plate_objects(&bytes, "p.3mf").unwrap();
        assert_eq!(plates.len(), 1);
        let items = &plates[0].1;
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, "cube");
        assert_eq!(items[1].name, "right");
        assert_eq!(items[1].bounds().unwrap().0[0], 60.0);
        // the merged plate is still one mesh with both
        assert_eq!(load_plates(&bytes, "p.3mf").unwrap()[0].1.parts.len(), 2);
    }

    #[test]
    fn project_metadata() {
        let model = format!(
            r#"<model unit="millimeter"><resources>{CUBE_OBJECT}</resources><build><item objectid="2"/></build></model>"#
        );
        let bytes = zip(&[
            ("3D/3dmodel.model", model.as_bytes(), true),
            (
                "Metadata/project_settings.config",
                br#"{"layer_height":"0.2","nozzle_diameter":["0.4"]}"#,
                true,
            ),
            ("Metadata/model_settings.config", b"<config/>", false),
        ]);
        let m = metadata(&bytes, "p.3mf").unwrap();
        assert_eq!(m.project_settings.as_ref().unwrap()["layer_height"], "0.2");
        assert_eq!(m.model_settings.as_deref(), Some("<config/>"));
        assert!(m.layer_ranges.is_none());
        let json = serde_json::to_value(&m).unwrap();
        assert!(json.get("projectSettings").is_some() && json.get("layerRanges").is_none());
        let plain = zip(&[("3D/3dmodel.model", model.as_bytes(), true)]);
        assert_eq!(metadata(&plain, "p.3mf").unwrap(), ProjectMetadata::default());
        assert!(metadata(b"not a zip at all, sorry", "p.3mf").is_err());
    }

    /// A project keeps its plates where the file lays them out, in rows of as many plates as the square root of their
    /// count rounded up, an area and a fifth apart, from its printable area's front left corner. An empty settings
    /// file, or none, is no project; a `PrusaSlicer` project keeps its one plate.
    #[test]
    fn plates_are_kept_where_the_project_lays_them_out() {
        use crate::plate::ItemsPlacement::{self, Centered, Kept};
        let model = format!(
            r#"<model unit="millimeter"><resources>{CUBE_OBJECT}</resources><build><item objectid="2"/></build></model>"#
        );
        let plates: String = (1..=5)
            .map(|p| {
                [
                    r#"<plate><metadata key="plater_id" value=""#,
                    &p.to_string(),
                    r#""/></plate>"#,
                ]
                .concat()
            })
            .collect();
        let config = format!("<config>{plates}</config>");
        let with = |extra: &[(&str, &[u8])]| {
            let mut all = vec![
                ("3D/3dmodel.model", model.as_bytes(), true),
                ("Metadata/model_settings.config", config.as_bytes(), true),
            ];
            all.extend(extra.iter().map(|(n, b)| (*n, *b, true)));
            zip(&all)
        };
        let at = |bytes: &[u8], plate| plate_placement(bytes, "p.3mf", plate, [256.0, 256.0]).unwrap();
        let near = |got: ItemsPlacement, want: [f32; 2]| match got {
            Kept([x, y]) => assert!(
                (x - want[0]).abs() < 1e-3 && (y - want[1]).abs() < 1e-3,
                "{got:?}, want {want:?}"
            ),
            Centered => panic!("centered, want {want:?}"),
        };
        // five plates in rows of three, on a 250 x 200 mm area from -5, -10
        let settings = br#"{"printable_area":["-5x-10","245x-10","245x190","-5x190"]}"#;
        let project = with(&[("Metadata/project_settings.config", &settings[..])]);
        near(at(&project, 1), [5.0, 10.0]);
        near(at(&project, 3), [-595.0, 10.0]);
        near(at(&project, 5), [-295.0, 250.0]);
        // without an area, the bed's size lays the plates out
        let bare = with(&[(
            "Metadata/project_settings.config",
            &br#"{"layer_height":"0.2"}"#[..],
        )]);
        near(at(&bare, 2), [-307.2, 0.0]);
        assert_eq!(at(&with(&[]), 2), Centered);
        assert_eq!(
            at(&with(&[("Metadata/project_settings.config", &b"   "[..])]), 1),
            Centered
        );
        let prusa = with(&[("Metadata/Slic3r_PE.config", &b"; generated by PrusaSlicer"[..])]);
        near(at(&prusa, 1), [0.0, 0.0]);
    }

    /// A plate's entry in a project's per-plate lists is its place in the file's plate order, said only when the file
    /// numbers its plates 1, 2, 3 in that order, so place and number agree. A file with a gap in its numbers (a plate
    /// taken out by hand) or its plates out of order leaves it open, and so does a plate the file does not have. A file
    /// that names no plates has one, plate 1.
    #[test]
    fn a_plates_list_entry_is_its_place_when_the_numbers_agree() {
        let model = format!(
            r#"<model unit="millimeter"><resources>{CUBE_OBJECT}</resources><build><item objectid="2"/></build></model>"#
        );
        let with = |ids: &[u32]| {
            let plates = ids.iter().fold(String::new(), |mut acc, p| {
                use std::fmt::Write as _;
                let _ = write!(acc, r#"<plate><metadata key="plater_id" value="{p}"/></plate>"#);
                acc
            });
            let config = format!("<config>{plates}</config>");
            zip(&[
                ("3D/3dmodel.model", model.as_bytes(), true),
                ("Metadata/model_settings.config", config.as_bytes(), true),
            ])
        };
        let at = |bytes: &[u8], plate| plate_list_index(bytes, "p.3mf", plate).unwrap();
        let three = with(&[1, 2, 3]);
        assert_eq!(
            [1, 2, 3, 4].map(|p| at(&three, p)),
            [Some(0), Some(1), Some(2), None]
        );
        // plate 2 taken out by hand, leaving 1 and 3
        let gap = with(&[1, 3]);
        assert_eq!([1, 3].map(|p| at(&gap, p)), [None, None]);
        // plates listed out of their order
        let moved = with(&[2, 1, 3]);
        assert_eq!([1, 2, 3].map(|p| at(&moved, p)), [None, None, None]);
        // no plates named: one plate
        let bare = zip(&[("3D/3dmodel.model", model.as_bytes(), true)]);
        assert_eq!([1, 2].map(|p| at(&bare, p)), [Some(0), None]);
    }

    /// An empty `project_settings.config` is as if the file had none, and JSON after a byte order mark is read.
    #[test]
    fn empty_project_settings_are_missing_ones() {
        let model = format!(
            r#"<model unit="millimeter"><resources>{CUBE_OBJECT}</resources><build><item objectid="2"/></build></model>"#
        );
        let with = |settings: &[u8]| {
            let bytes = zip(&[
                ("3D/3dmodel.model", model.as_bytes(), true),
                ("Metadata/project_settings.config", settings, true),
            ]);
            metadata(&bytes, "p.3mf").unwrap()
        };
        for blank in [&b""[..], b"  \r\n\t\n ", b"\xEF\xBB\xBF", b"\xEF\xBB\xBF \n"] {
            assert_eq!(with(blank), ProjectMetadata::default(), "{blank:?}");
        }
        let bom = with(b"\xEF\xBB\xBF{\"layer_height\": \"0.3\"}\n");
        assert_eq!(bom.project_settings.unwrap()["layer_height"], "0.3");
        assert!(bom.settings_skipped.is_none());
    }

    /// A `project_settings.config` that is not a JSON object of settings never stops the project from opening: it is
    /// left out, with the reason.
    #[test]
    fn project_settings_that_are_not_json_are_left_out() {
        let model = format!(
            r#"<model unit="millimeter"><resources>{CUBE_OBJECT}</resources><build><item objectid="2"/></build></model>"#
        );
        let with = |settings: &[u8]| {
            let bytes = zip(&[
                ("3D/3dmodel.model", model.as_bytes(), true),
                ("Metadata/project_settings.config", settings, true),
            ]);
            metadata(&bytes, "p.3mf").unwrap()
        };
        let skipped = |settings: &[u8]| {
            let m = with(settings);
            assert!(m.project_settings.is_none(), "{settings:?}");
            m.settings_skipped
                .unwrap_or_else(|| panic!("no reason for {settings:?}"))
        };
        assert_eq!(
            skipped(b"; an older export\n[print]\nlayer_height = 0.3\nnozzle_diameter = 0.4,0.4\n"),
            "p.3mf: Metadata/project_settings.config holds INI style settings (key = value lines), not JSON, so \
             the project's print settings were left out"
        );
        let cut = skipped(br#"{"layer_height": "0.3", "wall_lo"#);
        assert!(
            cut.starts_with("p.3mf: Metadata/project_settings.config is not JSON (EOF while parsing"),
            "{cut}"
        );
        assert!(skipped(b"garbage").contains("is not JSON (expected value"));
        assert!(skipped(b"\x00\x01 not settings \xFF").contains("is not JSON"));
        assert!(skipped(b"[1, 2]").contains("is JSON but not an object of settings"));
        assert!(skipped(b"null").contains("is JSON but not an object of settings"));
        // the rest of the project still reads, and the reason goes with the metadata
        let json = serde_json::to_value(with(b"layer_height = 0.3")).unwrap();
        assert!(
            json["settingsSkipped"]
                .as_str()
                .is_some_and(|s| s.contains("INI style")),
            "{json}"
        );
    }

    #[test]
    fn rejects_garbage() {
        assert!(Mesh::load(b"PK\x03\x04 not really", "x.3mf").is_err());
        assert!(Mesh::load(&zip(&[("3D/3dmodel.model", b"<model/>", false)]), "x.3mf").is_err());
    }

    /// A 1 inch cube in `unit`, its side `side` long in that unit, with the top painted for filament 2 and a side
    /// painted for support: the same cube as a file in millimeters with a side of 25.4.
    fn painted_cube(unit: &str, side: f32) -> Vec<u8> {
        let v = |x: u8, y: u8, z: u8| {
            format!(
                r#"<vertex x="{}" y="{}" z="{}"/>"#,
                f32::from(x) * side,
                f32::from(y) * side,
                f32::from(z) * side
            )
        };
        let verts = [
            v(0, 0, 0),
            v(1, 0, 0),
            v(1, 1, 0),
            v(0, 1, 0),
            v(0, 0, 1),
            v(1, 0, 1),
            v(1, 1, 1),
            v(0, 1, 1),
        ]
        .concat();
        let model = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><model unit="{unit}" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources><object id="2" name="cube" type="model"><mesh><vertices>{verts}</vertices><triangles>
<triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="3" v3="2"/><triangle v1="4" v2="5" v3="6" paint_color="8"/><triangle v1="4" v2="6" v3="7" paint_color="8"/>
<triangle v1="0" v2="1" v3="5" paint_supports="4"/><triangle v1="0" v2="5" v3="4"/><triangle v1="1" v2="2" v3="6"/><triangle v1="1" v2="6" v3="5"/>
<triangle v1="2" v2="3" v3="7"/><triangle v1="2" v2="7" v3="6"/><triangle v1="3" v2="0" v3="4"/><triangle v1="3" v2="4" v3="7"/>
</triangles></mesh></object></resources><build><item objectid="2"/></build></model>"#
        );
        zip(&[("3D/3dmodel.model", model.as_bytes(), true)])
    }

    #[test]
    fn an_inch_file_scales_its_paint_with_its_positions() {
        let inch = Mesh::load(&painted_cube("inch", 1.0), "inch.3mf").unwrap();
        let mm = Mesh::load(&painted_cube("millimeter", 25.4), "mm.3mf").unwrap();
        let (a, b) = (&inch.parts[0], &mm.parts[0]);
        let close = |p: &[f32; 3], q: &[f32; 3]| p.iter().zip(q).all(|(x, y)| (x - y).abs() < 1e-4);
        let moved = |p: &[f32; 3]| *p;
        assert_eq!(a.positions.len(), b.positions.len());
        assert!(
            a.positions
                .iter()
                .zip(&b.positions)
                .all(|(p, q)| close(&moved(p), q))
        );
        for (fa, fb) in [(&a.paint, &b.paint), (&a.support_paint, &b.support_paint)] {
            assert!(!fa.is_empty() && fa.len() == fb.len());
            for (x, y) in fa.iter().zip(fb.iter()) {
                assert_eq!(x.state, y.state);
                assert!(
                    x.v.iter().zip(&y.v).all(|(p, q)| close(&moved(p), q)),
                    "{:?} {:?}",
                    x.v,
                    y.v
                );
            }
        }
        // The top is painted at the cube's top, 25.4 mm up, not at 1.
        assert!(
            a.paint
                .iter()
                .all(|f| f.v.iter().all(|p| (p[2] - 25.4).abs() < 1e-4))
        );
    }

    #[test]
    fn an_inch_file_slices_as_its_millimeter_twin_in_one_shard_or_four() {
        // Two filaments: the painted top prints with filament 2.
        let slice = |bytes: Vec<u8>, shards: u32| {
            let mesh = std::sync::Arc::new(Mesh::load(&bytes, "cube.3mf").unwrap());
            let req: crate::api::SliceRequest = serde_json::from_value(serde_json::json!({
                "plate": {"objects": [{"mesh": "c"}]},
                "config": {"nozzle_temperature": [220, 220], "filament_diameter": [1.75, 1.75], "brim_type": "no_brim"},
                "options": {"shards": shards},
            }))
            .unwrap();
            let run = crate::api::run_request(&req, &move |_: &str| Ok(mesh.clone())).unwrap();
            String::from_utf8(run.gcode).unwrap()
        };
        let mm = slice(painted_cube("millimeter", 25.4), 1);
        assert!(
            mm.contains(
                "
T1
"
            ),
            "the painted top prints with filament 2"
        );
        assert_eq!(slice(painted_cube("inch", 1.0), 1), mm);
        assert_eq!(slice(painted_cube("inch", 1.0), 4), mm);
    }

    /// The cube file with `head` as the model tag and `edit` applied to the rest.
    fn cube_file(head: &str, edit: &dyn Fn(String) -> String) -> std::result::Result<Mesh, String> {
        let body = edit(format!(
            r#"<resources>{CUBE_OBJECT}</resources><build><item objectid="2" transform="1 0 0 0 1 0 0 0 1 100 50 0"/></build></model>"#
        ));
        let model = format!(r#"<?xml version="1.0" encoding="UTF-8"?>{head}{body}"#);
        Mesh::load(&zip(&[("3D/3dmodel.model", model.as_bytes(), true)]), "cube.3mf")
            .map_err(|e| e.to_string())
    }

    const CORE: &str =
        r#"<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">"#;

    #[test]
    fn a_malformed_3mf_is_refused_with_what_and_where() {
        let same = |s: String| s;
        assert_eq!(cube_file(CORE, &same).unwrap().triangle_count(), 12);
        let refused = |head: &str, edit: &dyn Fn(String) -> String, says: &str| {
            let e = cube_file(head, edit).unwrap_err();
            assert!(e.contains(says), "{e}");
        };
        refused(
            r#"<model unit="furlong">"#,
            &same,
            "3D/3dmodel.model: refused unit 0 0 furlong",
        );
        refused(
            r#"<model unit="millimeter" xmlns:b="http://schemas.microsoft.com/3dmanufacturing/beamlattice/2017/02" requiredextensions="b">"#,
            &same,
            "refused extension 0 0 http://schemas.microsoft.com/3dmanufacturing/beamlattice/2017/02",
        );
        refused(
            CORE,
            &|s| s.replacen(r#"x="10""#, r#"x="ten""#, 1),
            "refused vertex 2 1 ten",
        );
        refused(
            CORE,
            &|s| s.replacen(r#"x="10""#, r#"x="NaN""#, 1),
            "refused vertex 2 1 NaN",
        );
        refused(
            CORE,
            &|s| s.replacen(r#"v3="1""#, r#"v3="8""#, 1),
            "refused index 2 0 8",
        );
        refused(
            CORE,
            &|s| s.replacen(r#"v3="1""#, r#"v3="-1""#, 1),
            "refused triangle 2 0 -1",
        );
        refused(
            CORE,
            &|s| s.replace("1 0 0 0 1 0 0 0 1 100 50 0", "1 0 0 0 1 0 0 0 1 100 50"),
            "refused transform 0 0 1 0 0 0 1 0 0 0 1 100 50",
        );
        refused(
            CORE,
            &|s| s.replace("100 50 0", "100 fifty 0"),
            "refused transform 0 0 1 0 0 0 1 0 0 0 1 100 fifty 0",
        );
        refused(
            CORE,
            &|s| s.replace(r#"<item objectid="2""#, r#"<item objectid="two""#),
            "refused id 0 0 two",
        );
    }

    #[test]
    fn extensions_the_loader_reads_or_may_leave_out_still_load() {
        let head = r#"<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" xmlns:p="http://schemas.microsoft.com/3dmanufacturing/production/2015/06" xmlns:m="http://schemas.microsoft.com/3dmanufacturing/material/2015/02" xmlns:b="http://schemas.microsoft.com/3dmanufacturing/beamlattice/2017/02" requiredextensions="p m">"#;
        // beam lattice is declared but not required: it is left out
        assert_eq!(cube_file(head, &|s| s).unwrap().triangle_count(), 12);
        for unit in ["micron", "millimeter", "centimeter", "inch", "foot", "meter"] {
            let head = format!(r#"<model unit="{unit}">"#);
            assert!(cube_file(&head, &|s| s).is_ok(), "{unit}");
        }
    }

    /// The plate objects `sx slice` makes of a plate's build items: one each, the plate centered as a whole.
    fn as_plate(items: Vec<Mesh>) -> Vec<crate::plate::PlateObject> {
        crate::plate::Plate::items_on(items, [0.0; 4], 0.0, crate::plate::ItemsPlacement::Centered).objects
    }

    #[test]
    fn build_items_of_one_object_are_copies_only_when_moved() {
        type Reader = fn(&[u8], &str) -> Result<Vec<(u32, Vec<Mesh>)>>;
        // One box placed seven times: moved, turned, mirrored, scaled and lifted.
        let items = [
            "1 0 0 0 1 0 0 0 1 50 50 0",
            "1 0 0 0 1 0 0 0 1 87.3 50 0",
            "0 1 0 -1 0 0 0 0 1 130 50 0",
            "-1 0 0 0 1 0 0 0 1 50 100 0",
            "1.5 0 0 0 1.5 0 0 0 1.5 90 100 0",
            "1 0 0 0 1 0 0 0 1 130 100 0.5",
            "1 0 0 0 1 0 0 0 1 50 151.7 0",
        ];
        let build = items.iter().fold(String::new(), |mut acc, t| {
            use std::fmt::Write as _;
            let _ = write!(acc, r#"<item objectid="1" transform="{t}"/>"#);
            acc
        });
        let model = format!(
            r#"<model unit="millimeter"><resources>{}</resources><build>{build}</build></model>"#,
            box_object(1, [0.0, 0.0, 0.0], [20.0, 10.0, 5.0])
        );
        let bytes = zip(&[("3D/3dmodel.model", model.as_bytes(), true)]);
        // A skirt goes around the whole plate, which copies cannot follow.
        let config = crate::config::PrintConfig {
            skirt_loops: 0,
            ..crate::config::PrintConfig::default()
        };
        let moved = |dx: f64, dy: f64| [dx, dy];
        let want = [
            (0, moved(0.0, 0.0)),
            (0, moved(37.3, 0.0)),
            (2, moved(0.0, 0.0)),
            (3, moved(0.0, 0.0)),
            (4, moved(0.0, 0.0)),
            (5, moved(0.0, 0.0)),
            (0, moved(0.0, 101.7)),
        ];
        let readers: [(&str, Reader); 2] = [
            ("loader", load_plate_objects),
            ("legacy", load_plate_objects_legacy),
        ];
        for (reader, load) in readers {
            let (_, items) = load(&bytes, "boxes.3mf").unwrap().remove(0);
            assert_eq!(items.len(), 7, "{reader}");
            let plate = as_plate(items);
            let objects: Vec<&crate::plate::PlateObject> = plate.iter().collect();
            let placed = crate::session::copies_of(&objects, &config).unwrap_or_default();
            assert_eq!(placed.len(), want.len(), "{reader}: no copies found");
            for (i, ((of, off), (want_of, want_off))) in placed.iter().zip(&want).enumerate() {
                assert_eq!(of, want_of, "{reader}: item {i}");
                assert!(
                    (off[0] - want_off[0]).abs() < 1e-4 && (off[1] - want_off[1]).abs() < 1e-4,
                    "{reader}: item {i} moves {off:?}, not {want_off:?}"
                );
            }
            // A copy whose mesh changed after it loaded is sliced on its own.
            let mut plate = plate;
            if let Some(m) = plate.get_mut(1).map(|o| std::sync::Arc::make_mut(&mut o.mesh))
                && let Some(v) = m.parts.get_mut(0).and_then(|p| p.positions.get_mut(0))
            {
                v[0] += 0.01;
            }
            let objects: Vec<&crate::plate::PlateObject> = plate.iter().collect();
            let placed = crate::session::copies_of(&objects, &config).unwrap_or_default();
            let of: Vec<usize> = placed.iter().map(|c| c.0).collect();
            assert_eq!(of, [0, 1, 2, 3, 4, 5, 0], "{reader}");
        }
    }

    #[test]
    fn build_items_with_other_height_ranges_are_not_copies() {
        type Reader = fn(&[u8], &str) -> Result<Vec<(u32, Vec<Mesh>)>>;
        // Two items of one box, the second moved, and a range layer height for the box, which both items take.
        let ranges = r#"<?xml version="1.0" encoding="utf-8"?>
<objects>
 <object id="1">
  <range min_z="2" max_z="4"><option opt_key="layer_height">0.1</option></range>
 </object>
</objects>"#;
        let model = format!(
            r#"<model unit="millimeter"><resources>{}</resources><build><item objectid="1" transform="1 0 0 0 1 0 0 0 1 50 50 0"/><item objectid="1" transform="1 0 0 0 1 0 0 0 1 87.3 50 0"/></build></model>"#,
            box_object(1, [0.0, 0.0, 0.0], [20.0, 10.0, 5.0])
        );
        let bytes = zip(&[
            ("3D/3dmodel.model", model.as_bytes(), true),
            ("Metadata/layer_config_ranges.xml", ranges.as_bytes(), false),
        ]);
        let config = crate::config::PrintConfig {
            skirt_loops: 0,
            ..crate::config::PrintConfig::default()
        };
        let copies = |items: &[Mesh]| -> Vec<usize> {
            let plate = as_plate(items.to_vec());
            let objects: Vec<&crate::plate::PlateObject> = plate.iter().collect();
            crate::session::copies_of(&objects, &config)
                .map(|placed| placed.iter().map(|c| c.0).collect())
                .unwrap_or_default()
        };
        let readers: [(&str, Reader); 2] = [
            ("loader", load_plate_objects),
            ("legacy", load_plate_objects_legacy),
        ];
        for (reader, load) in readers {
            let (_, items) = load(&bytes, "boxes.3mf").unwrap().remove(0);
            assert_eq!(items.len(), 2, "{reader}");
            assert_eq!(items[0].layer_heights.len(), 1, "{reader}");
            // The same layer heights: copies, which print on the plate's layers like the first.
            assert_eq!(copies(&items), [0, 0], "{reader}");
            // Other layer heights on the second item: not a copy.
            let mut other = items.clone();
            other[1].layer_heights[0].height_mm = 0.15;
            assert!(copies(&other).is_empty(), "{reader}: other layer heights");
            let mut other = items.clone();
            other[1].layer_heights.clear();
            assert!(copies(&other).is_empty(), "{reader}: no layer heights on one");
            // Settings by height on one item only, or other settings on each: not copies.
            let range = |loops: &str| crate::HeightRange {
                z_from_mm: 2.0,
                z_to_mm: 4.0,
                settings: serde_json::json!({ "wall_loops": loops }),
                objects: Vec::new(),
            };
            let mut other = items.clone();
            other[1].height_ranges = vec![range("4")];
            assert!(copies(&other).is_empty(), "{reader}: a range on one");
            other[0].height_ranges = vec![range("3")];
            assert!(copies(&other).is_empty(), "{reader}: other range settings");
            other[0].height_ranges = vec![range("4")];
            assert_eq!(copies(&other), [0, 0], "{reader}: the same range on both");
        }
    }

    #[test]
    fn the_bench_projects_load_as_before() {
        for (file, parts) in [("x-mark-2color.3mf", 2), ("x-mark-2color-orca.3mf", 2)] {
            let bytes = std::fs::read(format!("{}/bench/models/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap();
            let mesh = Mesh::load(&bytes, file).unwrap();
            assert_eq!(mesh.parts.len(), parts, "{file}");
        }
    }
}
