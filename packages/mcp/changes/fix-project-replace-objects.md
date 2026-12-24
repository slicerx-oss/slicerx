### Fixed

- `slicerx_hollow`, `slicerx_emboss` and the other tools that change an object's mesh in place keep its filament, its lock and whether it prints. `slicerx_cut` puts the pieces on the object's own plate, with its settings and filament, and leaves them out of the print when the object was. Before, the object went back to filament 1, unlocked and in the print, and the pieces went to plate 1 with no settings.
