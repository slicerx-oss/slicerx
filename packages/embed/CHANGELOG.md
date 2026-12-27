# Changelog

All notable changes to `@slicerx/embed` are listed here. The format follows Keep a Changelog, and the package uses semantic versioning (0.x: a breaking change bumps the minor version).

## [Unreleased]

## [0.2.11] - 2026-12-27

### Fixed

- `<sx-viewport>` shows the last `src` set when an earlier model finishes loading after it, and loads a failed `src` again when it is set again. `edition-src` does the same on all three elements.
- `<sx-viewport>`, `<sx-settings-panel>` and `<sx-agreement>` draw again after they are moved in the page or taken out and put back. Before, they threw and stayed blank.
- In the settings panel, clicking into Layer height, Infill density or Wall loops and out again changes nothing, so the Easy sliders stay in charge. An emptied field goes back to its old value.
- A `Viewport` without an `EmbedTheme` keeps the dark tool bar its icons are drawn for.
- `LocalAiSetup` and `useLocalAi` keep a running model download when the host renders again with a new `hardware` or `net` function.

## [0.2.8] - 2026-11-08

### Added

- `Viewport` and `<sx-viewport>` take SXPV v2 previews as well as v1 (through `readPreview`), such as `slicerx_slice_file` writes with `preview_format: "v2"`: the same toolpaths in about a fifth of the bytes.
- `Viewport` builds big parts (20,000 triangles or more) in a worker of its own, as the SlicerX app does: the plate shows at once with smooth shading and takes its creased normals and edges when the worker has them, instead of holding the page. On a plate of 10 objects and 1.3 million triangles in Chromium with a hardware GPU, the plate draws in 0.06 s instead of 0.55 s, and no task holds the page for more than 50 ms (0.5 s before). The new `meshWorker` prop is `true` by default; `false` builds on the page as before (for a strict CSP or a page without workers), and a function supplies your own worker. `<sx-viewport>` takes `mesh-worker="off"`. The worker ships as `dist/mesh-build-worker.js`, started with `new Worker(new URL('./mesh-build-worker.js', import.meta.url))` so bundlers emit it. A worker that cannot start or load leaves its parts to the page.

## [0.1.8] - 2026-10-18

### Added

- Edition theming at runtime: `EmbedTheme` takes `edition` (an edition config, or its `brand.theme` block), and `<sx-viewport>`, `<sx-settings-panel>` and `<sx-agreement>` take an `edition` property or an `edition-src` URL fetched at runtime, with `edition` and `error` events. The edition's colors, visual properties and studio colors (`scene`: top, bottom, glow, plate, grid, edge, xray) for the active scheme go over the theme; anything unset or invalid keeps the SlicerX value. `editionTheme`, `editionOverrides` and `editionThemeConfig` are exported, and `<sx-viewport>`'s `activeTheme` reads back the scheme, accent, edition overrides and scene colors in use.

### Fixed

- In a light `EmbedTheme`, the view's tool bar is light with readable icons. Tokens built from the palette (surfaces, the overlay, tool icon shades) are declared again on the theme wrapper, so they come from the theme instead of the default dark palette.
- The selection outline takes the theme's `--accent` when one is set, instead of always the palette purple.

## [0.1.7] and earlier

### Changed

- `RELEASE.bugReportsUrl` can be null. A fork built with its own edition config (`viteDefines`) gets its own bug link, or none, never SlicerX's channel; `defaultBugReportsUrl(edition)` gives the same answer for a given edition. With no link, the agreement asks people to report bugs to the app's makers.

### Fixed

- `Viewport` no longer forces `quality="high"`: its default is `auto`, which lets the viewport pick `low` without ambient occlusion on a weak or software GPU. A host's `quality` still overrides it.
- `<sx-viewport>` fills the element's height again; the view stopped at 240 px inside its theme wrapper.
- `tokenKeys` sends a publishable key (`sb_publishable_`) only as `apikey`, since it is not a JWT; the account token stays in the body. A legacy anon JWT is still also sent as the bearer.

### Changed

- `decodeStl` and `<sx-viewport src>` color a plain STL white PLA (`#ebebe6`) instead of the accent purple, which hid the selection outline. Picking rotate or scale with one object on the plate and nothing selected selects it, so its handles show.
- The default theme is now called Subban: `subban` and `subbanLight` replace `nocturne` and `nocturneLight`, which stay as deprecated names for the same themes. Subban light uses a new pale violet palette.

### Added

- Prepare tools in `Viewport` and `<sx-viewport>`: `tools` puts a toolbar over the view with select, move, rotate, scale, arrange and drop to bed (keys M, R, S and A). Move shows X, Y and Z arrows on the selected model, each a drag along its axis, Z stopping at the bed. `tool`, `selection`, `onToolChange`, `onSelect` and `onTransform` (`tool`, `select` and `transform` events on the element), and `arrange()` and `dropToBed()` on the element.
- `reveal: 'each-plate'` (`reveal="each-plate"`) plays the plate reveal for every new plate; `playReveal()` on the element plays it on demand.
- `bedOutline: 'subtle'` (`bed-outline="subtle"`): a faint hairline bed outline without the glow.
- `look="cad"` on `<sx-viewport>`.
- `fileTransform(transform, offset)` and `offset` on a decoded model: a viewport transform turned into one for the model file itself, for an `sx slice` request that names the file.

- `LocalAiSetup` and `useLocalAi`: Set up local AI as one piece or a hook, themed like the other pieces, with the models an edition allows.

- The pre-alpha agreement for apps that build SlicerX in: `Agreement` (React) and `<sx-agreement>`, with `agreementNeeded`, `readAgreement` and `acceptAgreement`, which records the version and date. `RELEASE` gives the release stage and the bug reports link to pass through. The version is the app's, so both ask again at the same time.
- The theme API without a second package: `createTheme`, `nocturne`, `nocturneLight`, `themeToCss` and the `Theme` types.
- The 3D scene follows the surrounding theme (its accent, and a light studio for a light theme). `<Viewport sceneTheme>` and the `sceneTheme` property of `<sx-viewport>` set any scene, toolpath or heat ramp color.
- `toolColors` on `Viewport` and `<sx-viewport>`: the filament color per slot.
- A `theme` property on the elements that takes a full theme. `<Viewport onError>` and an `error` event on `<sx-viewport>` for crash reports.
- The module can be imported where `HTMLElement` does not exist, such as a server render.
- `@slicerx/embed/sxlock`: `openSxlock`, `sealSxlock`, `readSxlockHeader` and `tokenKeys` (open with `sxlock_open`, lock with `sxlock_seal`) for locked projects (`.sxlock`), `lockSxlock`, `unlockSxlock` and `resealSxlock` for copies of an open locked file, and `SxlockError` with a code and a message for each refusal.
- Packaging for npm: a library build (`dist/index.js`, `dist/mesh.js`) with React, zod and `@slicerx/viewport` external and the settings schema bundled, and self-contained type declarations.
- `<Viewport>`: `@slicerx/viewport` as a React component (plate, SXPV preview, look, color mode, layer, view, pick events).
- `<SettingsPanel>`: Easy and Advanced settings over `@slicerx/settings`, reporting the resolved Orca config on every change.
- `defineSlicerXElements()`: the same two pieces as `<sx-viewport>` and `<sx-settings-panel>` custom elements, each in its own shadow root.
- `decodeStl` and `decodeQuantized` model decoders (`@slicerx/embed/mesh`).
- `EmbedTheme` and a `theme` attribute on both elements (`dark` or `light`); any `@slicerx/ui` theme works with the React pieces.
