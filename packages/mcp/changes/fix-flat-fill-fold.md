### Fixed

- `slicerx_geom_boolean` 1.4.1 (from 1.4.0) joins parts when the engine's cleanup of flat faces would have folded one into its neighbors. That happened on a part with a lofted tip whose last section ends in points a few hundred-thousandths of a mm apart: the union was refused with "boolean: the result is unsafe at mesh storage precision (intersecting faces); change the cut or placement", though the joined body was sound. The result now keeps the triangles the join made where the cleanup would fold them.
- `slicerx_geom_extrude` 1.15.3 (from 1.15.2) does the same for a join or cut on such a part, which was refused in the same words.
