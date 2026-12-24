### Fixed

- `slicerx_project_open` reads the profiles it is given on the project's printer and nozzle, as `slicerx_slice_file` does: `process:standard` on a 0.6 mm nozzle has that nozzle's layer height and line widths, and a printer with its maker's own process gets it. Before, a project got the generic process for a 0.4 mm nozzle.
