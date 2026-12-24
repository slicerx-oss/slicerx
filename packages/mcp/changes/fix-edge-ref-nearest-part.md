### Fixed

- `slicerx_geom_fillet` 1.7.3 (from 1.7.2) and `slicerx_geom_chamfer` 1.7.3 (from 1.7.2) work on the part a `loopRef` or `chainRef` was picked on when no `part` is given. Before, the first part with a flat face the same way within 25 mm of the point was taken, so in a design of a box and its lid side by side, the lid's reference rounded the box.
