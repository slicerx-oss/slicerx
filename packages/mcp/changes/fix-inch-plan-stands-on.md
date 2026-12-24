### Fixed

- `slicerx_design_check` reads the planned height of a stacked feature in the plan's unit. Before, a plan in inches had that number compared with millimeters, so a 2 inch post built 50.8 mm tall failed "stands on" and the answer said to make it 2 mm tall.
