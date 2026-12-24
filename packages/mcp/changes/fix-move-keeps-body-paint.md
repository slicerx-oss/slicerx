### Fixed

- `slicerx_design_edit_step` 1.11.4 (from 1.11.3) moves or stretches paint with a step only when the step made the painted part, or when the paint is only on what the step added. Before, moving a small knob joined to a painted tower moved every color band and fill on the tower with it. Paint on a part added by `slicerx_geom_build` now follows a move of that step too.
