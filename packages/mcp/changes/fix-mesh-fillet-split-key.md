### Fixed

- `slicerx_geom_fillet` 1.7.1 (from 1.7.0) and `slicerx_geom_chamfer` 1.7.1 (from 1.7.0) round or bevel an edge picked on a face that a join left in pieces, on a design that is not exact, such as the top edges of a 30 by 20 by 3 mm plate with a ring joined on its top. Before, each such edge was left as it was with "the face reference was split; repair the reference before editing", and with `all_or_nothing` the whole call was refused in those words. An edge saved where its two faces no longer meet, or that is no longer their whole boundary, is still refused in the same words.
