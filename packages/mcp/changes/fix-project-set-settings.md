### Fixed

- `slicerx_slice` sends the engine every setting the project's profiles and overrides set, the ones that equal the schema default too. Before, sleipnir quality layers (`slicerx_smart_layer` with `apply`), aegis walls on a Bambu Lab printer and a 0.2 mm support gap at another layer height were left out, and the plate printed with fixed layers, classic walls and a gap of one layer.
