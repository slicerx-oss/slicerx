### Fixed

- `slicerx_geom_extrude` 1.15.4 (from 1.15.3) joins a shape whose face lies flush with a face of the part, however that face's position rounds when the part is stored. Before, a block whose side is flush with the part's top, a disc whose end lands on the part, or a slat started on a face it hangs past could be refused with "boolean: the result is unsafe at mesh storage precision (collapsed triangles); change the cut or placement" or the same with "(intersecting faces)". A shape drawn further off the face than the stored rounding stays where it was asked.
- `slicerx_design_edit_step` 1.11.1 (from 1.11.0) keeps a later step that joins such a shape working when it replays the steps after the edit. Before, that step could break with the same refusal.
