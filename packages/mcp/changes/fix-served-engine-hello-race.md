### Fixed

- The server keeps its design engine served when it starts on a busy machine. Before, its one look at whether `sx-geom` serves closed the engine's input at once, and the engine could end before it said HELLO, so the server ran `sx-geom` once per call for its whole life and kept no bodies between steps. An `sx-geom` with no serve mode is now taken for one after 5 s rather than at once.
