### Fixed

- `slicerx_geom_extrude` lifts a part after a join only when the joined shape would sink it. Before, a tall post joined to one corner of a plate lifted every part standing anywhere on that plate to the height of the post, and left them in the air. A part under a new bridge stays too, and a part over a new level goes up by the height of that level, not to the highest point of the body.
