### Fixed

- `slicerx_geom_extrude` lifts a whole part when a join raises the body under it. Before, only the step that made the part and its paint moved, so a pocket, a hole, a joined handle or a rounded edge on it stayed at the old height: a flue in a chimney ended up closed at the top and open at the bottom. A body subtracted from the part or joined into it moves too.
- `slicerx_design_edit_step` 1.11.3 (from 1.11.2) does the same for the parts it re-seats after a `section` edit of the loft they stand on.
