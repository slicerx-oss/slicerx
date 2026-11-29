### Fixed

- The server keeps its design engine served when it starts on a busy machine. Before, its one look at whether `sx-geom` serves closed the engine's input at once, and the engine could end before it said HELLO, so the server ran `sx-geom` once per call for its whole life and kept no bodies between steps. The look now waits for HELLO, tries again when the engine ends without a word, and takes `sx-geom` for one with no serve mode only when it refuses `serve`. Such an older `sx-geom` is now told apart after 5 s rather than at once.
