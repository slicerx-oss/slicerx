### Fixed

- `slicerx_geom_subtract` 1.4.1 (from 1.4.0) reads the parts standing on the face it cuts where they are on the plate. Before, in a project whose object does not stand at the origin, a pocket under a standing part went through and left the part on nothing, and a cut on an open area could be refused for a part that was elsewhere.
