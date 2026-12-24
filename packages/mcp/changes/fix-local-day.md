### Fixed

- `slicerx_kb_intent` 1.0.0 reads "tomorrow" and "by Monday" from this computer's calendar day. Before, it used the UTC day, so a deadline came out a day or a week late in the evening in the Americas and a day early in the morning in Australia.
