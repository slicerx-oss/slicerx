# Test ids

`data-testid` values are part of the UI contract. The agent bridge ([agent-bridge.md](agent-bridge.md)) clicks, fills and
reads controls by them, and the release gate's scenarios name them, so a rename breaks a test run the same way a
renamed API breaks a client. The rules:

- Keep a test id when the control moves or its text changes. Rename one only together with every scenario that uses it.
- New screens add test ids to the controls a person uses to get through them, and list them here in the same change.
- Names are lower case words joined by hyphens: the screen or area first, then the control (`vault-detail-open`).
  A row repeated per item keeps one id and carries the item in another attribute (`data-listing`, `data-object-id`).
- A control that prints, sends to a printer, deletes, archives, publishes, installs an update or cancels something
  gets an id starting with `danger-`, or none. The bridge refuses `danger-` controls, and
  `packages/app/test/test-ids.test.ts` fails on an id with one of those words (delete, print, send-to, archive, erase,
  remove-account, publish, update, cancel) named any other way, unless it is listed under
  [Exceptions to the danger- rule](#exceptions-to-the-danger--rule) with the reason. The bridge also refuses everything
  inside the approval dialog, the Print sheet and any element marked `data-agent-refuse`.
- That test also fails when an id in the source is missing from this page.

Ids written with `<...>` stand for a family: `tab-<workspace>` is `tab-prepare`, `tab-feed` and so on.

## App frame

| Test id | Control |
| --- | --- |
| `tab-<workspace>` | A workspace tab in the top bar: `tab-prepare`, `tab-preview`, `tab-printers`, `tab-feed` (the Vault). In an edition with modeling tools the first three tabs are mimir, Model and Slice: `tab-mimir`, `tab-model` and `tab-prepare` (Slice); the browser build has `tab-mimir` and `tab-model`. `mimir-btn` is the top bar's mimir button, which opens the mimir tab (hidden in place while the tab is open where `tab-mimir` shows, pressed while open in an edition without modeling tools). The Model tab also answers to its old id, `tab-design`, through `data-testid-alias`, until scripts move to `tab-model` |
| `phone-tabs` | The tab bar at the bottom of a phone. Its tabs keep the top bar's ids (`tab-model`, `tab-<workspace>`), and `tab-mimir` there opens the mimir tab, its chat under the view; it is not drawn when only one tab is left |
| `tab-overflow` | More, at the end of the tabs on a narrow window, holding the tabs that no longer fit; each item is `tab-overflow-<workspace>` (`tab-overflow-printers` first) |
| `edge-tab-<side>` | The tab on a panel's edge that shuts and reopens it: `edge-tab-left` (the left sidebar), `edge-tab-right` (the right pane), `edge-tab-bottom` (the bottom panel, and in Slice the playback bar); `aria-expanded` says whether the panel is open, `data-attention` is set while a shut panel's tab glows for something to look at, and `data-panel` says which panel: `model-tree`, `model-inspector`, `model-timeline`, `slice-sidebar` or `slice-summary` |
| `model-tree`, `model-inspector`, `slice-sidebar`, `slice-summary` | The body of the side pane with that edge tab: Model's tree and its tool and transform pane, Slice's printer and settings sidebar (its printer and filaments sit above it, pinned) and its right pane with the objects and the slice summary. It is gone while the pane is shut |
| `open-in-app` | Open in SlicerX in the top bar of the CAD-only browser build: downloads the design and asks the desktop app to open it |
| `toasts` | The card the toasts on screen share, a line each; `data-held` while the plate grid covers it |
| `toast` | A toast on screen; `data-tone` is ok, info, warn or error |
| `toast-details` | Details on a toast line with more than one sentence, or a first sentence longer than two lines: shows the rest in place, then reads Less |
| `toast-dismiss` | Dismiss on a warning or error line, which stays on the card until it is dismissed |
| `open-settings` | Settings in the top bar |
| `phone-search` | Search in a phone's top bar, which opens the command bar |
| `phone-view-notice` | A warning icon in a phone's top bar, before Search, shown only while the 3D view is drawn without hardware acceleration; it opens the full notice, `phone-view-notice-text`. A phone shows this instead of the toast a desktop gets |
| `phone-view-notice-text` | The notice `phone-view-notice` opens |
| `settings-list` | On a phone, Settings opens on this list of sections; each row is `settings-nav-<section>` |
| `settings-back` | On a phone, All settings at the top of a section, back to `settings-list` |
| `settings-nav-<section>` | A section in Settings' list: `settings-nav-pilot` (mimir), `settings-nav-look` and so on |
| `toast-action` | The button on a toast (Undo and the like) |
| `toast-details`, `toast-close` | On a toast with details (the slow 3D view notice): Details opens the rest under the line (`aria-expanded`), and the close button dismisses it |
| `dialog-close` | The close button of a dialog |
| `frame-close` | The close button of a full window frame (creator page editor, upload) |
| `unsaved-dialog` | Save changes first? |
| `unsaved-save`, `unsaved-discard`, `unsaved-cancel` | Its Save project, Don't save and Cancel buttons |
| `multi-body-dialog` | Load as one object with parts? (a model file of several separate bodies) |
| `multi-body-parts`, `multi-body-objects`, `multi-body-remember` | Its one object, separate objects and Remember my choice controls |
| `projects-dialog` | Restore unsaved work? at startup, or Recent projects (the title says which) |
| `recover-work` | The unsaved work it offers back: name, objects and time |
| `recover-restore` | Restore it |
| `danger-recover-discard` | Discard it (deletes the kept copy; the bridge refuses it, Close keeps the copy for later) |
| `recover-nothing` | There is nothing to restore |
| `recent-project` | A project in Recent projects (opens it) |
| `projects-close` | Close (keeps the unsaved work for next time) |
| `agreement` | The pre-alpha agreement screen |
| `agreement-check`, `agreement-accept` | Its checkbox and Accept and continue |
| `slice-track` | A slice in progress in the Estimate block: its bar and Cancel, in the big button's place |
| `raven-slice-glide` | Muninn riding the Estimate block's slicing bar, for a slice past about 1.2 s |
| `slice-outdated` | The note under the slice summary's Export when the plate changed after the slice shown: Export waits for a new slice |
| `rolled-back` | The notice under Print and Export while the design timeline is rolled back, with Move to the end |
| `raven-loading` | Huginn and Muninn over the plate while a model loads for more than about 1.2 s |
| `step-reading`, `step-reading-cancel` | The bar in the middle of the view while a STEP file is read for more than about 1.2 s, with the file's name, and its Cancel, which stops the read |

## mimir tab

| Test id | Control |
| --- | --- |
| `mimir-chat` | The chat column on the left of the mimir tab; a dropped image joins the message |
| `mimir-transcript` | The conversation in the chat |
| `mimir-filament` | Under a finished run in the chat, the loaded spools: a click picks the spool the part prints with |
| `mimir-model-switch` | Auto's one line when a run moves to another model (Using Sonnet 5.5 for this one.) |
| `mimir-composer` | The message box pinned at the foot of the chat |
| `mimir-composer-input` | The text field in that box, where a person types a message; Return sends it |
| `mimir-composer-files-note` | Under the message box while a question or size sheet waits and files are attached: files cannot go with an answer, remove them to send |
| `mimir-connect` | In place of the conversation before a model is connected (and with no mimir cloud): the shared mimir setup; nothing is sent |
| `mimir-pause` | Pause and Resume in the chat's header, beside New conversation: holds mimir before its next step (`aria-pressed` while held, named Resume mimir then). It never pauses a printer or answers a waiting card; off with no run going and none held |
| `mimir-chat-more` | The More button in the chat's header; it opens `mimir-chat-menu` with Skills and permissions, Show thinking and Connect a model |
| `mimir-chat-menu` | The menu `mimir-chat-more` opens |
| `mimir-chat-thinking` | In `mimir-chat-menu`, the Show thinking switch (a checkable item, `aria-checked`) |
| `mimir-more` | Skills and permissions, in the chat's place until closed from the menu |
| `mimir-attach` | The composer's attach button, which opens the image picker |
| `mimir-attachment` | An image on the message or on a sent turn; its remove button is named Remove and the file name |
| `mimir-choice` | A choice card in the conversation; `data-picked` holds the picked answer's id once there is one |
| `mimir-target` | The printer and spool pick in the conversation, when what the person said and their notes do not settle it: each online printer with its loaded spools, and None of these; `data-picked` holds the picked answer's id once there is one |
| `mimir-target-spool` | One loaded spool on `mimir-target`, with its swatch and words; a tap picks that printer and spool (`aria-pressed` once picked) |
| `mimir-target-note` | The status line on `mimir-target`: empty until it has something to say, such as "Nothing picked. Ask mimir again." when an answer no longer lands |
| `mimir-plan-card` | A part plan in the conversation (design.plan): its features and sizes before anything is built; `data-plan-id` holds the planId and `data-picked` the answer once there is one. A change the build asks to make to an approved plan shows on one too, with `data-amends` |
| `mimir-plan-feature` | One planned feature on `mimir-plan-card`, with its sizes |
| `mimir-plan-detail` | The detail level on `mimir-plan-card` (`data-detail` holds basic, display or fine), with a line saying what it means |
| `mimir-plan-detail-basic`, `mimir-plan-detail-display`, `mimir-plan-detail-fine` | The level options on a waiting plan card: picking one changes the level the plan goes with on Go |
| `mimir-plan-status` | The plan card's status beside its buttons: waiting, approved (with a check) or sent back for changes |
| `mimir-plan-change` | Not yet on a waiting plan card: mimir changes the plan before it builds |
| `mimir-plan-go` | Go on a waiting plan card: mimir builds the part to the plan |
| `mimir-plan-auto` | On a plan card approved at its default size with nobody asked (`data-auto` on `mimir-plan-card`), in place of its buttons: the line saying to ask to resize or change it |
| `mimir-plan-why` | On a plan change card (`data-amends` holds the approved plan's planId): why the build asks to change the plan |
| `mimir-plan-was` | Beside a size on a plan change card: the value the approved plan has |
| `mimir-plan-moved` | Beside a feature on a plan change card that now stands on another one: where it stands and where the approved plan had it ("stands on Piers, was Base plate") |
| `mimir-send` | The send card in place of the approval card for mimir's own printer.queue: the question, the time, the grams, the plate, the printer's spools and the slide; `data-request-id` is the request, `data-state` is off, ready, approved or closed, `data-send` is sending, sent or failed once the slide is done |
| `mimir-send-title` | The send card's question: "<Part> ready. Send it to <printer>?" |
| `mimir-send-spools` | The spool strip on `mimir-send`: every slot the printer reports, by unit, under a header with the unit and printer and the pick |
| `mimir-send-spool` | One spool chip on the strip; `data-slot` is the slot id, `data-empty` an empty slot, `data-other` a spool of another material (neither can be picked), `data-on` the picked one, `data-feeds` the filament it feeds on a plate of two or more |
| `mimir-send-pick` | The strip header's right side: Choose material, the picked spool ("White PETG · Slot A4"), or the slots in use |
| `mimir-send-slide` | Slide to print on `mimir-send`; `data-state` is off, ready, sending, sent or failed |
| `mimir-send-knob` | The slide's knob, a slider: dragged to the end, or End from the keyboard, it starts the print. The agent bridge refuses it |
| `mimir-send-bed` | The bed tick on `mimir-send`, unchecked on every card; the slide stays off until it is ticked |
| `danger-mimir-send-print` | The ring at the end of the slide on `mimir-send`, its click target: on only with a spool picked, the tick, a passing preflight, a fresh slice, an idle or finished printer and a request that has not expired. It starts a print, so the agent bridge refuses it |
| `mimir-send-status` | The send card's status under the slide: checking, what keeps the slide off with the time left, or the answer |
| `mimir-send-errors` | The lines that keep the slide off on `mimir-send`: a stale slice, preflight errors, a busy printer with its time left |
| `mimir-send-dev` | On `mimir-send` for a printer with Developer Mode off: the steps to turn it on, and Bambu Connect as the other way |
| `mimir-slice` | The slice card in the conversation after mimir slices: the plate's outline, the print time, filament and cost, and each warning on a line of its own; `data-stale` once the plate changed after slicing, when it says to slice again |
| `mimir-slice-open` | Open in Slice on `mimir-slice`: shows that plate in the Slice tab |
| `mimir-progress` | The progress card in the conversation for a print mimir's run started: the printer, the file, the layer, the time left and a bar; `data-state` is the printer's state while it prints, then `finished`, `failed` or `canceled` |
| `mimir-progress-still` | The camera still on `mimir-progress`, refreshed every 30 s while the printer prints; absent for a printer without a camera |
| `mimir-sheet-record` | A dimension sheet as it stays in the conversation: a numbered row per size (the number is its callout), guesses marked (`data-guess`), each row `data-dim` with its key; while it waits in the tab its rows are fields; `data-auto` when it went ahead with its sizes with nobody asked |
| `mimir-sheet-source` | The page the looked-up sizes came from, once in the record's header |
| `mimir-sheet-confirm` | Confirm sizes and build, on a sheet still waiting; it confirms the sheet with the record's values |
| `mimir-sheet-status` | The record's status beside its buttons: the assumed values (`data-assumed`) while guesses remain, then whether it was confirmed or canceled |
| `mimir-sheet-said` | On a sheet's record, the words the person wrote to mimir while it waited, which set the sheet aside |
| `mimir-sizes-pill` | Sizes, floating over the chat while a waiting sheet's record is scrolled out of view; it scrolls the record back and focuses the first assumed size |
| `mimir-reply-pill` | New reply below, floating over the chat while a pressed card holds it and mimir's reply goes on below the fold; it scrolls to the end and the chat follows the reply again |
| `mimir-sheet-open` | On a built sheet's record in the tab: Edit sizes, once its rows drive the built steps |
| `mimir-sheet-drawing` | The drawing that covers the view while a sheet waits: front, right, top and iso, with callouts. On a phone (`data-phone`) it shows Top and Isometric side by side, or Front or Right alone, picked in its header, and `data-folded` while folded to the header |
| `mimir-drawing-views` | On a phone, the drawing's view picker (a radio group named Drawing view): Top and iso, then Front and Right when the sheet draws a callout in them, opening on Top and iso |
| `mimir-drawing-name` | On a phone, the drawing's name in its header (Drawing), in place of `mimir-drawing-views` while folded or when the sheet offers only Top and iso |
| `mimir-drawing-view-<choice>` | One choice on `mimir-drawing-views`: `mimir-drawing-view-main` (Top and iso), `-front` and `-side` (Right); `aria-checked` on the one showing |
| `mimir-drawing-fold` | On a phone, the 44 px control at the right of the drawing's header: Hide drawing folds it to the header and gives the chat the room, Show drawing opens it on the choice it had (`aria-expanded`) |
| `mimir-sheet-callout` | A numbered callout on the drawing (`data-key` is its row); clicking it picks the row |
| `mimir-sheet-panel` | The sizes panel docked on the view's right (`data-mode` confirm or drive) |
| `mimir-sheet-row` | One size in the panel (`data-key`, `data-guess` while an unchanged guess, `data-on` while edited) |
| `mimir-sheet-hint` | The panel's two-line hint: the edited row's note and range, or a step edit's result |
| `mimir-sheet-build` | Build: confirms the sheet with the panel's values |
| `mimir-sheet-cancel` | Cancel, quiet, on the waiting record (or the panel when a sheet has no drawing): answers the sheet as not confirmed, so nothing builds |
| `mimir-sheet-close` | Done: puts the panel away after the build |
| `mimir-ravens` | The battle ravens watermark behind the conversation; `data-shown` while no model answers in the tab |
| `mimir-split` | Holds the chat's resize edge (`role="separator"`), 340 px to half the window |
| `mimir-caption` | The pill at the view's top left that names the view, such as Top, XY |
| `mimir-drawing-status` | The strip on the drawing's bottom edge: the sheet's title, its units and whether the part is built (`mimir-drawing-built`) |
| `mimir-drawing-built` | The last cell of `mimir-drawing-status`: As built when the drawing shows a design already built, Not built yet when it draws the sheet's own solids |
| `mimir-lookup-card` | A card over the view with what mimir looked up: two rows and the source; Escape closes it |
| `mimir-lookup-close` | The close button on a lookup card |
| `mimir-loop` | A reply's working steps (thoughts and tool steps) in one block; `data-state` is `live` while it works and `done` after, and `data-failed` is set when a step failed. A card that waits for the person, an error or mimir's own text closes it, and the next step opens another |
| `mimir-loop-live` | The loop while it works: the raven's mark, "mimir is thinking", the step under way and a strip of one tick per step |
| `mimir-loop-label` | In the live loop, the step under way in plain words, or Thinking |
| `mimir-loop-line` | The done loop's one line ("Built in 14 steps, 2 min 35 s", "Done in ...", "Stopped after ..."); it opens to the steps by part, with a time per part and per step |
| `mimir-part` | A part card in the conversation: in place of the call that made a part, or after the working loop of the design a reply built (one card per reply); `data-part` is the part's object id on the plate. The body (`Select the <name>`) selects the part and the tab stays; Edit (`Edit the <name>`, none on a phone) opens it in Model at its newest step |
| `mimir-follow` | A next step chip under a finished reply's part card; `data-request` is the request it sends, absent on Change size, which asks for the size first |
| `mimir-reply-tags` | The part card's flat tags under its name: the size, the plan's scale (only when the plan has one) and the part count (only past one) |
| `mimir-reply-warn` | The part card's warnings, a list named Warnings that is always in view: a failed check item, a size kept under the printer's smallest, a step that now needs supports, the part off the bed |
| `mimir-details` | The part card's Details line, closed on every new reply (`aria-expanded`, `aria-controls`); it opens to the groups that have content: Parts, Colors, Guessed, Left out, Print note and Source (the reply's sources, which then have no line of their own) |
| `mimir-see-usage` | See usage, on a refusal for a used-up free allowance (`data-code` day_used, edition_day_used or slow_down on the line); opens Settings at Account > Usage |

## Setup (first run and Printers > Add)

| Test id | Control |
| --- | --- |
| `printers-add` | Add printer (or Add one by hand) in Printers: setup on the hand-made form |
| `bridge-reconnecting` | The note on Printers while a dropped printer bridge connection reconnects |
| `bridge-error` | The note on Printers when the app's own printer bridge did not start (its port is taken), with Try again |
| `printer-card` | A printer's card on Printers (`data-printer` is its id; `data-away` while the bridge reconnects) |
| `printer-card-open`, `printer-card-options` | A card's open area and its options button; both are off while the bridge reconnects |
| `printer-card-tunnel` | A card's line for a printer reached through Obico: the mark and this month's tunnel data |
| `printer-card-repaste`, `printer-card-repaste-menu` | Paste a new Obico address: the line on the card of a printer whose Obico access is gone, and the item in a tunnel printer's options menu |
| `printer-card-web-ui` | Open the printer's own web page, in a card's options menu (only on the printer's network) |
| `printer-repaste`, `printer-repaste-box`, `printer-repaste-save` | The Paste a new Obico address dialog, its paste box (the field and host line keep the `setup-obico-paste` and `setup-obico-host` ids) and its Save address button |
| `setup` | The setup window; `data-step` is welcome, look, printer, mimir and so on |
| `setup-skip-all` | Skip, use defaults |
| `setup-back`, `setup-skip`, `setup-secondary`, `setup-next` | The footer: Back, Skip, the second action, and the main one (Next, Save printer, Open the plate) |
| `setup-leave-dialog`, `setup-leave`, `setup-stay` | Leave setup? and its two answers |
| `setup-printer-by-hand` | Not listed? Add it by hand (from the network scan to the hand-made form) |
| `setup-printer-search` | Search brand or model |
| `setup-printer-hit` | A search result; `data-model` is the model id |
| `setup-brand-<brand>` | A brand tile |
| `setup-model-<model>` | A model card; `setup-model-custom` is Not listed, set it up by hand |
| `setup-connection-<method>` | A connection choice; `setup-connection-export` is No connection (export files) |
| `setup-via-lan`, `setup-via-obico` | Where a Klipper (Moonraker) or OctoPrint printer is: On my network or Through Obico |
| `setup-obico`, `setup-obico-paste`, `setup-obico-host` | The Obico paste box: its section, the masked field for the tunnel address, and the line with the host it read (empty until an address is accepted) |
| `setup-printer-step-<step>` | A step in the printer form's step list |
| `setup-printer-error` | The printer was not saved |
| `setup-mode-<mode>` | The settings mode in setup's slicer step: `setup-mode-simple`, `setup-mode-advanced`, `setup-mode-expert` |
| `setup-autoslice-<mode>` | Auto slice in setup's slicer step: `setup-autoslice-auto`, `setup-autoslice-always`, `setup-autoslice-off` |
| `set-autoslice-<mode>` | Auto slice in Settings, Slicing and modeling: `set-autoslice-auto`, `set-autoslice-always`, `set-autoslice-off` |
| `set-multibody-<mode>` | Files with several bodies in Settings, Slicing and modeling: `set-multibody-ask`, `set-multibody-parts`, `set-multibody-objects` |
| `set-units-<unit>` | Display units in Settings, Modeling: `set-units-mm`, `set-units-in` |
| `set-precision` | The Precision row in Settings |
| `set-toolbar-size` | The Toolbar size row in Settings, Look and feel: Large, Medium or Small (desktop only) |
| `preset-compare-kind`, `preset-compare-a`, `preset-compare-with` | Compare presets in Settings, Presets: the kind, the preset to compare, and what to compare it with (another preset of the kind, its parent preset or the stock settings) |
| `preset-compare-all` | Show all: every setting of the kind, not only those that differ |
| `preset-compare-undo` | Undo the last value copied into the preset |
| `preset-compare-group` | A settings group of the comparison; `data-group` names it (`quality`, `cooling`) |
| `preset-compare-row` | A setting in it; `data-key` is the setting's key and `data-differs` is set when the two sides differ |
| `preset-compare-copy` | On a row that differs: copies the second side's value into the preset being compared |
| `set-model-framing` | The Frame the view row in Settings, Look and feel, Workspace: Always or On open and add (editions with Model) |
| `set-model-framing-<choice>` | Frame the view's two options: `set-model-framing-selection` (Always), `set-model-framing-open` (On open and add) |
| `set-precision-pick` | Precision of shown lengths, a select: `d0` to `d4` decimals, `f16`, `f32`, `f64` inch fractions |
| `theme-<family>` | A theme card in setup's theme step and in Settings, Look and feel: `theme-subban`, `theme-dracula` and so on |

## Slice: sidebar

| Test id | Control |
| --- | --- |
| `slice-machine-card` | The machine card at the top of the Slice sidebar: one row of printer, nozzle and plate type boxes; its row's `data-summary` reads like "Bay 1, 0.4 mm, Textured PEI, Ready" |
| `slice-machine-printer` | The printer box (picture, name, model and status); opens the printer list |
| `slice-machine-printer-option` | A printer in that list, with `data-printer-id` |
| `slice-machine-printer-add` | Add printer, in the list or on the card with no printer |
| `slice-machine-printer-settings` | Printer settings in the list (Advanced and up) |
| `slice-machine-model` | The printer's maker and model, muted under its name in the printer box |
| `slice-machine-nozzle` | The nozzle box ("Nozzle", the size and the type), with `data-nozzle` and an `aria-label` such as "Nozzle: 0.4 mm" |
| `slice-machine-nozzle-option` | A nozzle size in its popover, with `data-nozzle` |
| `slice-machine-plate` | The plate box beside the nozzle box: the icon and name of the type the active plate prints on, with `data-bed-type` and an `aria-label` such as "Plate: Textured PEI" |
| `slice-machine-plate-label` | The plate type's name in the plate box |
| `slice-machine-plate-option` | A plate type in its popover, with `data-bed-type` (empty for the printer's default) |
| `slice-machine-status` | The printer's status: Ready, Printing, Paused, Error, Offline or Export only |
| `slice-mode-chip` | The settings mode chip in the Slice pane title |
| `slice-mode-chip-<mode>` | An item in its menu: `slice-mode-chip-simple`, `slice-mode-chip-advanced`, `slice-mode-chip-expert`, `slice-mode-chip-developer` |
| `slice-filament-rail` | The Filament section's spools: every slot the printer has loaded (or the project holds), grouped by unit |
| `slice-filament-slot` | A spool, with `data-slot`, `data-used`, `data-parts` (parts on the shown plate), `data-mismatch` and `data-empty`; `aria-pressed` when the target prints with it. A click moves the target to it, Alt-click selects the objects on it, right-click opens its menu |
| `slice-filament-edit` | Edit filament, in a spool's menu: what the slot holds |
| `slot-z-hop` | In the Filament dialog (Advanced and up), the filament's own Z hop height in mm, empty for the printer's value |
| `slot-z-hop-type` | In the Filament dialog (Advanced and up), the filament's own Z hop type (Auto, Normal, Slope, Spiral or Ramp), or Printer value |
| `slot-travel-slope` | In the Filament dialog (Advanced and up), the filament's own travel slope in degrees: the angle its lifts climb at, empty for the printer's value |
| `slot-chamber` | In the Filament dialog (Advanced and up), on a printer with a chamber limit (the H3C's 65 C): the filament's chamber temperature in C, held to the limit, with the limit on the line under it |
| `slice-filament-target` | Under the spools: what a click moves (`data-kind` objects, plate or filament) |
| `slice-filament-target-*` | With two or more filaments in use and nothing selected, the option that picks the filament to move, by slot |
| `slice-filament-slot-line` | The line under the spools: the hovered or focused spool, else the one the target prints with |
| `slice-filament-note` | Why the target prints with its spool, or that it is another material than the profile's (`data-other`) |
| `slice-filament-foot` | The section's last line: how to change a filament and Add filament, or, with `data-from="printer"`, where the printer's slots come from and how to change or add one |
| `slice-filament-add` | Add filament: adds the next filament and opens it (no printer reports the slots) |
| `slice-filament-foot-reset` | Reset to printer, in the line under the rail (the printer's slots, one changed here) |
| `slice-filament-mixes` | The Mixes row under the spools (two filaments or more; in Simple mode only once the project has a mix) |
| `slice-filament-mix` | Mix, in that row's header: opens the editor for a new mix (four at most) |
| `slice-filament-mix-spool` | A mix's striped spool, with `data-slot` (its filament number) and `data-parts`; `aria-pressed` when the target prints with it. A click moves the target to it, Alt-click selects the objects on it, right-click opens the editor |
| `slice-filament-mix-clash` | Under the Mixes row: the printer reports filaments up to a mix's number and the mixes have no free number left |
| `mix-dialog` | The mix editor |
| `mix-a`, `mix-b` | Its two filament pickers |
| `mix-ra`, `mix-rb` | Layers of each filament per cycle |
| `mix-name` | The mix's name |
| `mix-preview` | The layer pattern and the approximate color |
| `mix-cost` | The tool changes and flush the mix adds on the shown plate (`data-many` when they run high) |
| `mix-error` | Why the mix cannot be saved yet |
| `mix-save` | Add mix, or Save for a mix being changed |
| `danger-mix-delete` | Delete mix: parts and paint on it go back to its first filament, in one undo step |
| `object-part-mix` | A mix in a part's filament menu in the object list |
| `nozzle-map-sizes-note` | Under Pick nozzles automatically on a two-extruder printer whose nozzles differ in size: why the switch is off and the map is set by hand |
| `slice-filament-total` | Grams and filament changes from the last slice, in the Filament header |
| `slice-filament-menu` | The Filament options menu |
| `slice-filament-calibrate` | Calibrate, in that menu |
| `slice-filament-flush` | Flush volumes, in that menu (two filaments or more) |
| `slice-filament-reset` | Reset to printer, in that menu (when a slot was edited) |
| `slice-filament-swap` | Swap colors, in that menu (two filaments or more); opens the swap in a popover |
| `slice-filament-use-printer` | Use printer's filament, for a slot that differs from what the printer holds |
| `slice-feature-filaments` | The Color tab's "Filament for features" table, with `data-scope` (plate or the selection) |
| `slice-feature-filament-row` | A feature's row in that table, with `data-feature`, `data-key`, `data-source` (plate, own or mixed) and `data-value` (empty when mixed) |
| `slice-feature-filament-pick` | The row's filament menu button |
| `slice-feature-filament-menu` | That filament menu |
| `slice-feature-filament-option` | A choice in that menu, with `data-value` (0 is the object's own filament, 1 and up a slot) |
| `slice-feature-filament-row-reset` | Reset, on a row the scope set itself, with `data-key` |
| `slice-feature-filament-printed` | The swatches after the row's label: the slots that feature printed with in the current slice, in `data-slots` |
| `slice-settings-tab-<group>` | A print settings tab in Advanced and Expert: `quality`, `strength`, `speed`, `supports`, `adhesion`, `multicolor` (Color, with two or more filaments), `effects` (Surface), `output` |
| `slice-settings-tab-count` | A tab's count of changed settings, on the tab |
| `slice-settings-section` | A section header in the open tab, with `data-section` (`tab/section`) and `aria-expanded`; it folds the section to a summary line |
| `slice-settings-changed` | The changed chip over the tabs: lists only changed settings, from every tab |
| `slice-settings-pins` | Pinned settings, above the tabs |
| `slice-settings-printer-fixes` | Under a settings search: Printer settings that help with the searched problem; each row opens that setting in Printer settings |
| `slice-tower-atlas` | Under the Prime tower switch in the Color tab: where atlas puts the tower; `data-auto` is `true` while atlas places it, `false` once set by hand (with Place automatically) |
| `slice-goal-<tier>` | A Goal tile in Print settings: `slice-goal-draft`, `slice-goal-standard`, `slice-goal-fine`, `slice-goal-strong`; the picked tile's tooltip gives about how long and how much from the last slice, or "Updating the estimate." |
| `slice-estimate` | The Slice sidebar footer: the estimate line over the main action; `data-stale` while it updates |
| `slice-estimate-time` | The print time in the footer; opens the breakdown |
| `slice-sleipnir-cap` | Under the Slice plate button while the settings are off screen: sleipnir's layers are thinner than the layer height |
| `slice-sleipnir-cap-off` | Turn sleipnir off, beside that line |
| `slice-estimate-breakdown` | The breakdown: where the time goes, filament per slot, electricity, filament changes and layers |
| `slice-estimate-warnings` | The warnings chip, shown only with warnings; shows the first one on the plate |
| `slice-estimate-error` | The engine's message when a slice fails |
| `slice-error-show` | Show me on a slice the safety check refused, when its message names a spot: turns the view there and picks the object |
| `slice-block-show` | Show me on the footer's heimdall block: opens the toolpaths at the first strike |
| `slice-clearance-warning` | The footer's by-object warning: objects closer than the clearance, or a tall one printing first, before a current slice. On the desktop, heimdall's plate check replaces it once it answers for the plate as it sits; `data-verdict` is then `sure` or `slice-decides` |
| `slice-clearance-select` | The warning's flat row under the headline (no border): selects the closest pair (or the tall object) on the plate |
| `slice-clearance-decides` | The plate check's muted line under a pair only the slice can tell: "May clash. Slice to check." |
| `slice-clearance-unchecked` | The plate check's quiet line for what only the slice checks (tool changes, tree supports, a raft, brim ears), shown when another object is near |
| `slice-clearance-fix-reorder` | The plate check's one-click new print order under a sure strike, a button beside Arrange |
| `slice-clearance-fix-by-layer` | The plate check's Print by layer under a sure strike, a button beside Arrange, when it clears every one |
| `slice-clearance-checking` | The warning's muted Checking line while the plate check takes a moment |
| `collision-select` | A strike's row in the Collisions list: selects the parts it names, rings them on the bed and frames them when they are off screen; pressed while they are the selection |
| `collision-said` | The Collisions list's polite live region: says which parts a picked strike selected, the one hit marked |
| `collision-chip` | The collisions chip in the view's top row: counts the strikes and picks the next one, as its row does |
| `slice-clearance-arrange` | Arrange on the warning, the first of its buttons under the row: lays the plate out with the clearance between objects |
| `slice-estimate-held` | The footer's quiet line when Auto slice holds a big plate's slice for Slice |
| `danger-slice-print` | Print, the footer's main action (opens the Print sheet; the bridge refuses it) |
| `check-show` | Show me on a Print sheet check that blocks the print and has a place in the slice: closes the sheet and opens the toolpaths there |
| `slice-estimate-export-gcode` | Export G-code, the main action for an export-only printer |
| `slice-estimate-slice` | Slice, the main action with Auto slice off, and Slice again beside Print |
| `slice-output-menu` | The menu half of the main action |
| `slice-output-export-gcode`, `slice-output-export-3mf` | Export G-code and Export plate 3MF in that menu |
| `easy-layer-edit` | Edit layer heights, in the layer height picker's menu: opens the layer height editor, checked when the plate has layer heights of its own |
| `easy-layer-custom` | Custom, the layer height picker's value when the plate has layer heights of its own |
| `easy-sleipnir-cap` | Under Layer height in Easy: sleipnir's layers are thinner than the layer height |
| `easy-sleipnir-cap-off` | Turn sleipnir off, beside that line |
| `layer-profile-editor` | The layer height editor dialog |
| `lp-graph` | Its graph of layer height against height on the plate |
| `lp-area` | The graph's plot area: a press adds a point there |
| `lp-point` | A point handle on the graph, with `data-picked` on the picked one and `data-points` (the count) on a handle that draws several close points |
| `lp-z`, `lp-h` | The picked point's height and layer height in mm |
| `lp-remove` | Remove point: removes the picked point |
| `lp-from-sleipnir`, `lp-flat` | Start over from sleipnir's plan, or from a flat line at the plate's layer height |
| `lp-summary` | The line under the fields: the layer count, the thinnest and thickest layer, and the printer's range |
| `lp-apply` | Apply, the dialog's primary: off until something changed |
| `resume-plan-again`, `resume-print-everything` | Plan again and Print everything again, after the note in the footer and on the sliced plate in Preview that the kept resume plan no longer matches the plate: the first opens the resume dialog, the second clears the plan so the plate slices in full |
| `resume-elsewhere` | The note in the footer and on the sliced plate in Preview that a resume plan is kept for another plate, so this one prints in full |
| `resume-kept` | In the resume dialog, the note that the plate's kept plan no longer matches it, with Print everything again |
| `resume-elsewhere-dialog` | In the resume dialog, the note that a plan is kept for another plate and a plan made here replaces it |

## Slice: objects and Export

| Test id | Control |
| --- | --- |
| `objects-list` | The Objects list |
| `objects-search` | Search objects and parts (two or more objects) |
| `object-row` | One object; `data-object-id` is its id |
| `object-select` | The row's button: selects it (Cmd or Ctrl adds it); a double-click or F2 renames it |
| `object-name` | The object's name in the row |
| `object-warning` | The row's warning icon (off the bed, a missing filament); `data-kind` names the first, the tooltip lists all |
| `explode-bar` | The Spread bar over the view, shown while an object with two or more parts is selected; `data-held` while an edit tool holds the parts home |
| `explode-spread` | Spread: how far the parts move apart, 0 to 100 percent |
| `explode-axis-radial` | Spread the parts out from the middle of the object |
| `explode-axis-x` | Spread the parts along X |
| `explode-axis-y` | Spread the parts along Y |
| `explode-axis-z` | Spread the parts along Z: the lowest part stays, the others rise |
| `explode-hint` | The bar's line saying the parts are back in place while an edit tool holds them |
| `object-lock`, `object-printable` | Lock, and leave out of the print |
| `object-rename` | The name field that replaces the row's name while renaming |
| `object-part-slot` | The filament ring of a part in the row's tree, one per part; opens the slot menu |
| `object-part-rename` | The name field that replaces a part's name in the row's tree while renaming |
| `object-part-rename-item` | Rename, in a part's menu (F2) |
| `object-nozzle` | The row's nozzle chip ("0.6 R"), on printers whose nozzles differ in size only; `data-extruder` is its nozzle, `data-conflict` marks an object on two sizes; opens `object-nozzle-pick` |
| `object-nozzle-pick` | The object's nozzle menu (`data-target` is the object id) |
| `object-nozzle-item` | One nozzle in that menu, `data-extruder` 1-based, checked for the object's own |
| `object-nozzle-move` | In that menu, for a filament other objects share: move the filament to that nozzle with them |
| `object-nozzle-new` | In that menu, for a filament other objects share: give the object a new filament on that nozzle |
| `object-nozzle-paint-warning` | Under Move filament, when the move would print a painted object on two nozzles: names the painted objects |
| `object-part-row` | A part in the row's tree, one per part; `data-part-index` is its place. It drags to reorder the parts |
| `object-part-more` | The part's More button: opens its Part menu |
| `object-part-menu` | The Part menu |
| `object-part-clone` | Clone, in the Part menu |
| `object-part-up`, `object-part-down` | Move up and Move down, in the Part menu |
| `objects-add-model` | Add, the main half of the Add button (opens the system's file dialog) |
| `objects-from-vault` | From the Vault, in the Add menu |
| `add-shape` | Add shape, in the Add menu (Design's shelf keeps its own button) |
| `object-menu` | Object (split, merge), in the Add menu |
| `export-menu` | Export, in the Add menu |
| `objects-tools` | Tools, in the Add menu |
| `objects-tool-<id>` | One tool in the Tools menu, by its shelf id (`objects-tool-cut`, `objects-tool-paint`) |
| `paint-from-texture` | From texture in the paint panel: previews color paint from the selected object's texture, asking for the files when the object has none |
| `paint-texture-preview` | The From texture preview: the filaments it paints with their areas, and any notes |
| `paint-texture-apply` | Apply in that preview: paints the object as one Undo step |
| `paint-texture-palette` | Pick filament colors from the texture, in that preview, when no filament color is set by hand or by the printer |
| `slice-objects-add-menu` | The Add button's menu half |
| `slice-object-expand` | The row's chevron: opens its tree of parts and volumes |
| `slice-object-override-badge` | The badge for settings an object has of its own |
| `slice-object-volume` | A volume in the row's tree, with `data-role` |
| `slice-object-part` | A part's name in the row's tree: picks the part, so Print settings edit it |
| `slice-tool-done` | Done on a tool open in the Objects card's place (Cut, Paint, Brim ears, the modeling tools) |
| `slice-selection-bar` | The selection bar under the object list, shown while objects are selected |
| `slice-selection-count` | Its count, "2 selected" |
| `slice-selection-arrange`, `slice-selection-transform` | Arrange and Transform (Advanced and up; in Simple they are in its menu) |
| `slice-selection-move-plate` | Move to plate, with two plates or more |
| `slice-selection-skip`, `slice-selection-lock` | Skip or Print, and Lock or Unlock, for every selected object (Advanced and up; in Simple they are in its menu) |
| `slice-selection-more` | The bar's menu button; `slice-selection-menu` is the menu |
| `slice-selection-clear` | Clear selection, Advanced and up (Esc does the same; Simple has it in the bar's menu) |
| `slice-ctx` | The selection's context menu, on a row or in the view (`data-target="selection"`) |
| `slice-ctx-arrange`, `slice-ctx-transform`, `slice-ctx-move-plate`, `slice-ctx-skip`, `slice-ctx-lock`, `slice-ctx-center`, `slice-ctx-drop`, `slice-ctx-duplicate` | Its items, the same in the bar's menu |
| `slice-ctx-rename`, `slice-ctx-object-settings`, `slice-ctx-merge`, `slice-ctx-split-objects`, `slice-ctx-split-parts` | The object's own verbs after Duplicate, in the selection's menu on a row or in the view: Rename (one object), Object settings (Print settings for the selection), Merge (two or more), Split to objects and Split to parts (one object with more than one piece) |
| `slice-ctx-mirror-<axis>` | Mirror along `x`, `y` or `z`, for one object |
| `slice-ctx-more` | Volumes, in Simple's bar menu: shows the selected object's volumes |
| `slice-ctx-clear` | Clear selection, in Simple's bar menu |
| `slice-ctx-plate-<n>` | A plate to move the selection to, by its number |
| `danger-slice-ctx-delete` | Delete in the selection's menus; it is one undo step and the toast offers Undo |
| `slice-scope-plate`, `slice-scope-object` | The scope pill over Print settings: the plate, or the selection (or the part picked in the tree) |
| `slice-scope-label` | The selection's name in the pill, with how many settings it has of its own |
| `tower-layer-conflict` | In the selection's settings: a prime tower makes every object print at one shared layer height, and some objects have their own |
| `tower-one-layer-height` | Its Use one layer height button: clears every object's own layer height |
| `slice-setting-row` | A setting's row, with `data-key` and `data-source` (`plate`, `own` or `mixed` in the selection's scope) |
| `slice-setting-pin` | A row's pin, with `data-key` and `aria-pressed` |
| `slice-setting-object-chip` | On a plate row, an object that prints the setting with its own value, with `data-object`; a click selects it |
| `slice-setting-reset` | A row's reset, with `data-key`: back to the Easy value, or in the selection's scope to the plate's |
| `slice-setting-unsupported` | Under a select holding a value the engine cannot print: what slicing uses instead; the select's `aria-describedby` |
| `slice-setting-sleipnir-cap` | Under the Expert Layer height row: sleipnir's layers are thinner than the layer height, with Turn sleipnir off |
| `setting-text` | A text setting's field in its row (an infill angle template, extra solid infill layers, notes) |
| `setting-mm-or-percent` | A number-or-percent setting's unit toggle and number field, in its row |
| `export-save-project`, `export-locked-project`, `export-gcode-3mf`, `export-all-plates` | Its items (each opens the system's save dialog) |

## Opening a project

| Test id | Control |
| --- | --- |
| `project-open-dialog` | Open this project? (another slicer's project added to a plate that has objects) |
| `project-open-as-project`, `project-open-geometry-only` | Its Open as project and Import geometry only |
| `project-gcode-dialog` | This project's G-code doesn't match your printer (an .sx3mf with its own printer G-code) |
| `project-gcode-use-project`, `project-gcode-use-profile` | Its two choices |
| `project-gcode-differences` | Its Show differences section, folded until clicked |

## Vault

| Test id | Control |
| --- | --- |
| `vault-feed`, `vault-saved` | Feed and Saved |
| `vault-sign-in` | Sign in (signed out) |
| `vault-upload` | Upload |
| `account-menu` | The account button (signed in) |
| `account-uploads`, `account-creator-page`, `account-review`, `account-settings`, `account-sign-out` | Its items |
| `vault-featured` | The featured design; `data-listing` is its listing id |
| `vault-featured-open` | Its Open in SlicerX |
| `vault-featured-size` | Its Size fact (dt and dd), when the scan measured one |
| `vault-card` | A design card in a row or the grid; `data-listing` is its listing id |
| `vault-card-details`, `vault-card-save` | The card's picture (opens its sheet) and its Save |
| `vault-creator` | A creator in New creators; `data-handle` is the handle |
| `vault-listing-sheet`, `vault-listing-close` | A design's sheet and its close button |
| `vault-detail` | The design in the sheet; `data-listing` is its listing id |
| `vault-detail-open`, `vault-detail-download` | Open in SlicerX and Download .sx3mf |
| `vault-detail-size` | The Size fact in the sheet (dt and dd), "30.0 x 12.0 x 8.0 mm", when the scan measured one |
| `vault-download-status` | Download progress or failure; `data-state` is downloading or error |
| `vault-download-retry` | Try again after a failed download |

## Sign-in

| Test id | Control |
| --- | --- |
| `signin-dialog` | Sign in or create an account |
| `signin-notice` | The sign-in form shown where an action needs a session |
| `signin-form` | The form |
| `signin-email`, `signin-submit` | The address and Email me a link |
| `signin-provider-<provider>` | Continue with a sign-in provider |
| `signin-sent` | We sent a sign-in link |
| `signin-send-again` | Send again (Send a new link after a failed link), with its countdown while disabled |
| `signin-other-address` | Use another address |
| `signin-error` | The error under the form or the sent message |
| `signin-failed` | Sign-in did not finish |

## Upload and your uploads

| Test id | Control |
| --- | --- |
| `upload-dialog` | Upload a design |
| `upload-form` | Its form |
| `upload-source-project`, `upload-source-file` | This project or A file |
| `upload-project-file` | The project's packed file and size |
| `upload-file` | The file picker (a file input; set by a person) |
| `upload-title`, `upload-description`, `upload-tags`, `upload-license` | The fields |
| `upload-tag-<tag>` | A suggested tag |
| `upload-cover` | The cover as it will show; `data-source` is render (drawn from the model), picture or none |
| `upload-cover-file`, `upload-cover-render` | Use a picture, and Use the render |
| `colors-row` | One color of the design (upload and Colors); `data-hex` is the color |
| `upload-include-profile` | Show how it printed on the listing |
| `upload-state` | The status line (Ready to send, Uploading) |
| `raven-upload-carry` | The raven carrying the file, in the status line of an upload past about 1.2 s |
| `upload-cancel`, `upload-publish` | Cancel and Submit for review (sends the design to the Vault, where it waits for review) |
| `upload-your-uploads` | Your uploads |
| `uploads-list` | Your uploads |
| `uploads-new` | Upload a design |
| `uploads-row` | One upload; `data-listing` is its listing id |
| `uploads-stage` | Its stage; `data-stage` is uploading, scanning, review, live and so on |
| `uploads-view` | View, once it is live |

## Creator page editor

| Test id | Control |
| --- | --- |
| `creator-editor` | The editor |
| `creator-form` | Its form |
| `creator-banner-file`, `creator-logo-file` | Upload or change the banner and the logo (file inputs) |
| `creator-banner-remove`, `creator-logo-remove` | Remove them |
| `creator-name`, `creator-handle`, `creator-location`, `creator-bio` | The fields |
| `creator-link-site`, `creator-link-label`, `creator-link-url` | A link's site, label and address, one each per link |
| `creator-add-link` | Add link |
| `creator-state` | The status line (Unsaved changes, All changes saved) |
| `creator-save`, `creator-discard`, `creator-cancel` | Save, Discard (or Close), and Cancel when it opened from Upload |
| `creator-view-sheet` | View my sheet |

## Updates

| Test id | Control |
| --- | --- |
| `update-sheet` | The update sheet |
| `update-body` | Its body; `data-step` is checking, current, available, downloading, ready, installing or error |
| `danger-update-now`, `update-download` | Update now (downloads and installs), or Download for package installs |
| `danger-update-restart` | Restart to update |
| `update-later` | Later (Close after an error) |
| `update-quit` | Quit, when the update is required |
| `update-retry` | Try again |

## Preview

| Test id | Control |
| --- | --- |
| `open-note` | The last open's or import's note under the printer card in the left pane (printer it opened on, settings applied, "Added cube.stl") |
| `open-note-text` | Its text, one line until Details |
| `open-note-details` | Shows the whole note when the line cuts it short (`aria-expanded`) |
| `open-note-action` | The note's action, such as Change printer, Keep separate or Use as millimeters |
| `open-note-dismiss` | Closes the note |
| `legend-row` | The row in the view's top left corner with the view switch (Solid, Layer lines, Toolpaths) and the legend chip |
| `legend-chip` | The legend shut to one chip: its list button and the Color by menu |
| `legend-toggle` | The chip's list button: opens and shuts the legend's list (`aria-expanded`), kept between sessions |
| `legend-color-by` | The legend chip's Color by menu: what the toolpath colors show |
| `legend-color-<mode>` | Its items: `legend-color-feature`, `legend-color-tool` (Filament), `legend-color-speed`, `legend-color-flow`, `legend-color-layer-time` |
| `legend-slot` | A slot's swatch and path length in the Filament colors; `data-slot` is the slot number |

## Settings: Connected apps

| Test id | Control |
| --- | --- |
| `connected-apps` | The Connected apps section (Settings, after Printer bridge) |
| `connected-app-<app>` | An app's card: `connected-app-bambuddy`, `connected-app-spoolman`, `connected-app-home-assistant` |
| `connected-app-bambuddy` | BamBuddy's card |
| `connected-app-bambuddy-address` | BamBuddy's address |
| `connected-app-bambuddy-key` | BamBuddy's API key (kept in the secrets store; empty keeps the saved one) |
| `connected-app-bambuddy-save` | Add BamBuddy, or Save after Edit |
| `connected-app-bambuddy-status` | Connected, Not answering, Testing or Added |
| `connected-app-bambuddy-test` | Test connection |
| `connected-app-bambuddy-edit` | Edit the address or key |
| `connected-app-bambuddy-remove` | Remove BamBuddy and its key |
| `connected-app-spoolman` | Spoolman's card (moved from Printer bridge, unchanged) |
| `connected-app-home-assistant` | Home Assistant's card; the same `-address`, `-key`, `-save`, `-status`, `-test`, `-edit` and `-remove` ids as BamBuddy's |
| `connected-app-<id>-experimental` | The Experimental label on an experimental app's card |
| `connected-apps-experimental` | Try experimental connectors, at the bottom of Connected apps in Developer mode |

Once BamBuddy is added, printer setup offers `setup-connection-bambuddy` for the models that can use it.

## Settings: Partner app and Devices

| Test id | Control |
| --- | --- |
| `agent-partner` | The Partner app tile in Connect your AI agent (Settings, mimir) |
| `partner-name` | The partner app's name |
| `partner-create` | Create key |
| `partner-made` | The result once a key is made |
| `partner-key` | The key, shown once |
| `partner-copy` | Copy key |
| `partner-hide` | Hide key |
| `devices-list` | Devices in Settings, Printer bridge: the keys the hub holds for partner apps, agents and detectors |
| `devices-empty` | The line shown when no key is held |
| `device-<id>` | A key's row; `<id>` is the hub's client id |
| `device-revoke-<id>` | Revoke on that row; it also closes the connection the key has open |
| `partner-routes` | The list of open partner routes under Devices: a partner app's connection to its own phone |
| `partner-route-<id>` | One open route's row; `<id>` is the route's id |
| `partner-route-close-<id>` | End route on that row |
| `partner-phones` | The list of paired partner phones under Devices |
| `partner-phones-empty` | The line shown when no partner phone is paired |
| `partner-phone-<id>` | A partner phone's row; `<id>` is the pairing's id |
| `partner-phone-revoke` | Revoke on a partner phone's row; it removes the pairing and disconnects the phone |
| `partner-phone-approve-row` | The row's switch that lets the phone approve prints, pauses and skips |
| `partner-phone-send-row` | The row's switch that lets the phone send prints and see the library |
| `partner-phone-rights-pending` | Under a partner phone's approve switch: approve is off here but remote access hasn't heard yet, with Retry |
| `partner-phone-key` | The row's pick of the partner app key on this computer it is linked to |
| `partner-phone-pair` | Pair a partner phone, which opens the pairing dialog for a partner |
| `partner-phone-name` | The partner app's name in the pairing dialog |
| `partner-phone-make` | Make a code in the pairing dialog |
| `partner-phone-approve` | The pairing dialog's switch for approving prints, pauses and skips |
| `partner-phone-send` | The pairing dialog's switch for sending prints |
| `pair-match` | They match, in the pairing dialog, once both screens show the same code |
| `partner-link-dont` | Don't link, in Link to a key with another name?: closes it and links nothing |
| `partner-link-anyway` | Link anyway, in Link to a key with another name? |

## mimir's notes: the chip and Settings > Memory

The notes mimir keeps about the person's printers, filaments, preferences, sizes and what worked, on this computer.

| Test id | Control |
| --- | --- |
| `mimir-remember` | The chip in the chat before mimir keeps a note, in place of the approval card; `data-done` is `saved` or `dropped` once answered |
| `mimir-remember-yes` | Remember on the chip: the note is saved |
| `mimir-remember-no` | Not now on the chip: nothing is saved |
| `memory-without-asking` | Settings > Memory: Save notes without asking (off by default; on, no chip shows) |
| `memory-sync` | Settings > Memory: Sync with my account (shown only when signed in and the edition's ai.brain.memory.sync is opt-in; off by default) |
| `memory-export` | Export: saves every note as one JSON file |
| `danger-memory-clear` | Clear all (asks first) |
| `danger-memory-clear-confirm` | Clear all in the confirm: removes every note from this computer |

## Settings: mimir cloud

Shown only in a build whose edition runs mimir cloud (the desktop app).

| Test id | Control |
| --- | --- |
| `mimir-share` | Save my chats to improve mimir (on by default during alpha; off saves nothing) |
| `mimir-share-caption` | The caption under it, saying what the switch does in its current state |
| `mimir-integrations` | Settings > mimir: the read-only list of integrations, each with its state |
| `danger-mimir-forget` | Delete my saved chats (asks first) |
| `danger-mimir-forget-confirm` | Delete in the inline confirm: removes every saved chat from this computer |
| `mimir-cloud-notice` | The notice before the first chat on mimir cloud (mimir tab and dock) |
| `mimir-notice-share` | The notice's Save my chats switch, the same setting as `mimir-share` |
| `mimir-notice-ok` | Start: the notice was read, and does not show again |
| `ms-choice-<id>` | A card in the shared mimir setup (first-run, Settings and the mimir panel): `ms-choice-cloud`, `ms-choice-chatgpt`, `ms-choice-key`, `ms-choice-local`, `ms-choice-skip` |
| `ms-cloud-note` | First-run's line under mimir cloud: no key, it connects when you finish, and free chats are saved for 30 days during alpha |
| `ms-cloud-saved` | Settings and the mimir panel: the line under mimir cloud saying free chats are saved for 30 days, and where to turn that off |
| `ms-cloud-signin` | The inline sign-in form under "Sign in to use mimir free" where mimir cloud needs a signed-in person |
| `pc-model` | The model list under your own key or a local server: Auto first, each with a cost hint, then Other model id |
| `pc-provider-<id>` | A provider under Use your own API key or a local model: `pc-provider-anthropic`, `pc-provider-openai`, `pc-provider-local`, `pc-provider-mimir-cloud` |
| `pc-key` | The API key field for OpenAI or Anthropic |
| `pc-test` | Test and connect: one call to the provider's model list; the connection is saved when it passes |
| `pc-result` | The line under Test and connect; `data-state` is `ok` or `failed` |

## Settings: Account > Partner apps

Cloud tokens a signed-in person makes for another app, such as a phone app, to slice on their account.

| Test id | Control |
| --- | --- |
| `partner-tokens` | The Partner apps section |
| `partner-token-name` | The app's name |
| `partner-token-days` | How long the token lasts |
| `partner-token-create` | Create token |
| `partner-token-made` | The result once a token is made |
| `partner-token-secret` | The token, shown once |
| `partner-token-copy` | Copy token |
| `partner-token-hide` | Hide token |
| `partner-token-list` | The tokens made so far |
| `partner-token-row` | One token's row; `data-state` is `active`, `revoked` or `expired` |

## Settings: Account > Usage

Shown only while mimir runs on mimir cloud and the proxy sends the v2 usage report. While the report loads, each element
carries `data-loading`.

| Test id | Control |
| --- | --- |
| `mu-section` | The Usage section (`aria-busy` while the report loads) |
| `mu-today-left` | Today's share left, as a percent |
| `mu-today-bar` | Today's bar, a meter filled with what is left |
| `mu-today-reset` | When today's limit resets, on the person's own clock |
| `mu-today-out` | The note that today's free mimir is used up |
| `mu-hours` | Use in each of the last 24 hours, one bar per hour |
| `mu-days` | Use on each of the last 7 days, one bar per day; absent until the proxy sends days |
| `mu-rate` | The per-minute limit |

## Settings: Agents and the app link

| Test id | Control |
| --- | --- |
| `agents-settings` | Settings, Agents (the desktop app only); the agent bridge refuses everything in it |
| `agents-app-link` | Let agents use the open project (off until turned on) |
| `agents-grants` | The agents the person answered for |
| `agents-grants-empty` | The line shown when no agent has asked |
| `agents-grant-<id>` | An agent's row; `<id>` is the hub's client id |
| `agents-revoke-<id>` | Revoke (or Ask again after a deny) on that row |
| `app-link-prompt` | The question when an agent first calls on the open project; the agent bridge refuses its buttons |
| `app-link-who` | Who is asking: an agent the person connected, the day it was connected and the name it gave itself |
| `app-link-allow` | Allow: read and change the open project |
| `app-link-read` | Allow read only |
| `app-link-deny` | Deny |
| `app-link-sheet` | A client's dimension sheet, for the person to confirm; the agent bridge refuses its buttons |
| `app-link-sheet-confirm` | Build with these sizes |
| `app-link-sheet-decline` | Not now |
| `app-link-preset` | A client's change to a saved preset (a copied setting, or that copy put back), asked each time; the agent bridge refuses its buttons |
| `app-link-preset-what` | The change it asks about: the setting, the preset and the value |
| `app-link-preset-allow` | Change preset |
| `app-link-preset-decline` | Not now |

## Settings: Controls > 3D mouse

| Test id | Control |
| --- | --- |
| `space-mouse-settings` | The 3D mouse section in Settings, Controls: Use a 3D mouse, then Sensitivity, the Invert switches and Dominant axis while it is on |
| `space-mouse-status` | Its status line: off, no device, connected with the device's name, held by another program, or not available in this browser |
| `space-mouse-connect` | Connect 3D mouse, in a browser with WebHID: asks the browser for the device once; the desktop app finds the device on its own and has no Connect |

## Print sheet

The bridge refuses everything inside the Print sheet; these ids are for reading it and for the e2e specs.

| Test id | Control |
| --- | --- |
| `developer-mode-needed` | The box shown after a Bambu Lab printer sent status but took no print (`needs_developer_mode`): why, and the two ways past it |
| `danger-bambu-connect-send` | Send with Bambu Connect in that box (Save file for Bambu Connect on Linux and the web): hands the same plate to Bambu Connect |
| `developer-mode-steps-toggle` | How to turn on Developer Mode in that box: opens and closes the steps below it (closed at first) |
| `developer-mode-steps-list` | The LAN Only Mode and Developer Mode steps for the printer's model in that box, with what LAN Only Mode changes (shown while the toggle is open) |
| `storage-full-needed` | The box shown after the printer's storage had no room for the file (`printer_storage_full`): why, and the steps to free space |

## Phone app: Print

`testID` values in the native phone app (editions/slicerx/apps/mobile), for its jest tests and device flows.

| Test id | Control |
| --- | --- |
| `fit-card` | The card on top of the Print screen when the chosen model does not fit the chosen printer |
| `fit-card-drawing` | Its top view of the bed with the part where the cloud slicer places it |
| `fit-card-over` | A strip of the part past the bed's edge in that view, one per edge |
| `collision-card` | The card on top of the Print screen when the cloud's slice of the plate found a collision and nothing was sent |
| `collision-drawing` | Its top view of the bed with the collision picked |
| `collision-struck` | The outline of the part that gets hit in that view |
| `collision-mover` | The outline of the other part of the collision in that view, in the selection color |
| `collision-object` | The outline of another object on the plate in that view |
| `collision-region` | The region hit in that view |
| `collision-zone-<id>` | A zone the printer keeps clear in that view (`exclusion-area`, `wrap-check-zone`) |
| `collision-tower` | The prime tower in that view |
| `collision-no-plate` | The line in its place when the result has no plate to draw (an older cloud service) |
| `collision-one` | The words for the one collision of the plate |
| `collision-row-<n>` | The row of collision n (from 0) when the plate has more than one; pressing it shows it in the view |
| `collision-more` | How many more collisions the plate has than the rows show |
| `collision-footer` | The line beside Print saying how many collisions stopped the print |

## Exceptions to the danger- rule

These ids carry one of the rule's words but name no destructive act, so they keep their names and the bridge may use
them. `packages/app/test/test-ids.test.ts` keeps this table and its own list the same.

| Test id | Why it is not `danger-` |
| --- | --- |
| `upload-publish` | The release gate publishes its own test design; nothing goes live before a person approves it in review |
| `resume-print-everything` | Clears the kept resume plan so the plate slices in full again; nothing prints or sends, and the plan has to be made again to get it back |
| `unsaved-cancel` | Closes Save changes first? and keeps everything as it is |
| `upload-cancel` | Closes the upload form; nothing was sent |
| `creator-cancel` | Closes the creator page editor without saving |
| `model-tool-cancel` | Closes a modeling tool; what was applied stays, and nothing more is undone |
| `mimir-sheet-cancel` | Answers the size sheet as not confirmed; nothing is built and nothing is removed |
| `mimir-send-cancel` | Not now on the send card: answers it as not approved, so nothing is sent. Hidden, its place kept, once the slide is done |
| `step-reading-cancel` | Stops reading a STEP file that is opening; nothing on the plate or on disk is removed |
| `update-sheet` | The update sheet itself |
| `update-body` | The sheet body, read for its step |
| `update-download` | Opens the download page for a package install; nothing is installed |
| `update-later` | Closes the sheet without updating |
| `update-quit` | Quits the app when an update is required, without installing anything |
| `update-retry` | Checks for the update again |

## Other

Ids that tests read for their text:

| Test id | Control |
| --- | --- |
| `device-firmware` | The firmware version a printer reports, in its Controls and files dialog |
| `about-attribution`, `about-step-reader` | About: the engine attribution and the STEP reader line |
| `about-licenses` | About, in a desktop build that ships its license files: the line saying they come with the app, with Show license files, which opens their folder |
| `bug-preview` | Report a bug: what the report sends |
| `step-note`, `step-bind` | A CAD history step's note and binding |
| `model-box-select` | The box while a Shift and left drag selects in Model; `data-dir` is `inside` (left to right) or `touch` (right to left) |
| `model-shelf` | Model's tools: the ribbon on a desktop (`data-tab` the open tab, `data-setting` the Toolbar size, `data-size` the size drawn, `data-fit` `labels`, or `icons` when the row ran out of room), the shelf on a phone |
| `ribbon-tab-<tab>` | A ribbon tab: `solid`, `mesh` or `sketch`; `aria-selected` on the open one |
| `ribbon-<action>` | A ribbon button that is not a shelf tool: `extrude`, `revolve`, `chamfer`, `merge`, `split`, `look`, `mirror` and the Sketch tab's `draw-<family>` buttons (`draw-line`, `draw-rect` and so on); `aria-pressed` on the drawing tool in use, `aria-disabled` with the reason in its tip |
| `ribbon-menu-<menu>` | A ribbon menu button: `add` (Add shape) or `face` (On a face) |
| `model-shelf-tool` | A tool on the shelf; `data-tool` names it |
| `model-shelf-next` | The shelf's next slot: the tools for what is picked (an object, faces, edges or holes); hidden with nothing picked |
| `model-shelf-next-tool` | A tool in the next slot; `data-next-tool` names it (`chamfer` for the fillet tool's other shape). One that cannot take that many picks is `aria-disabled`, with the reason in its tip |
| `model-shelf-next-count` | The next slot's chip: what is picked and how many (its `aria-label`, such as `1 face`, `3 edges` or `1 round face`); none for a single object |
| `model-export` | The shelf's Export menu button, only on a host that cannot slice (the CAD-only browser build): STL, OBJ and the project file |
| `phone-add`, `phone-sketch`, `phone-tools`, `phone-edit`, `phone-tree`, `phone-more` | Model's bar along the view's bottom on a phone: Add, Sketch, Tools, Edit, Tree and More |
| `phone-tools-menu` | The menu that Tools opens on a phone: the shelf's tools in a list |
| `phone-sketch-bar` | The phone bar's sketch rows (the drawing tools and Finish sketch), shown while a sketch is open |
| `phone-timeline` | The timeline strip above the phone bar; shown only when the timeline has steps |
| `phone-undo`, `phone-redo` | Undo and redo at the view's top right on a phone |
| `phone-handles` | Move, Rotate and Scale under the selection pill on a phone |
| `phone-handle-<kind>` | One of those handles; `<kind>` is `move`, `rotate` or `scale` |
| `model-select-pill` | Model's selection pill at the top left of the view |
| `model-select-filter` | A pick filter button in the pill (Body, Face, Edge only; Face is on to start); `data-kind` is `object`, `face` or `edge`, and `aria-pressed` says whether it is on. A client sets the filter by clicking one |
| `model-select-readout` | What is picked, in words ("1 face on Box") |
| `model-select-clear` | Clears the faces, edges and objects picked |
| `model-select-object` | In the readout, the object the faces or edges are on: selects that object alone |
| `model-select-made-by` | The step that made the one face picked: opens it; `data-step` is its index, or `base` for "from the original mesh" |
| `push-in-view` | Push and pull in the view, while it has a face: the arrow and the Distance box; `data-op` is `pull`, `cut`, `through` or `none` |
| `push-arrow` | The arrow's shaft on the picked face; a drag on it sets the distance (Shift whole millimeters, Alt free values) |
| `push-arrow-tip` | The grab area round the arrow's tip |
| `push-view-box` | The Distance box at the arrow's tip |
| `push-view-distance` | The distance in that box; Enter applies, Escape closes the tool |
| `push-view-op` | The operation under the value: Pull out, Cut or Cut through; `data-op` as on `push-in-view` |
| `push-view-error` | The error under the value (a distance that does not read, an engine error); the view keeps the last good preview |
| `op-preview-error` | A Model tool panel's preview error (push and pull, fillet and chamfer), saying the last good preview stays |
| `text-fit` | Text on a face: the warning that the text is wider or taller than the picked face, with both sizes and a letter height that fits |
| `text-fit-use` | Text on a face: the pill under that warning that sets the letter height to the one that fits |
| `step-sketch` | A step's sketch line in the Model tree, with its loop count; a click opens the sketch |
| `sketch-dof` | The drawing card's status from the solver, in its header in short ("Defined", "4 DOF left", "Over-defined", "Not solved"), the whole line in its tooltip and accessible name; `data-dof` is the count |
| `sketch-drawing` | The sketch panel's drawing card: the tools, grid and snap, what shows, and the picked loop's actions; `sketch-drawing-sub` is the tool's name after the card's title ("Drawing · Line") |
| `sketch-grid-snap` | The row with Grid's switch and Snap's step (Off first), two separate controls; Section has its own row |
| `sketch-summary`, `sketch-sheet-toggle` | Phone: the docked sheet's header while sketching, with the tool and the sketch's state, and the button that folds or opens the sheet (`aria-expanded`); the sheet folds once, at the sketch's first point, and stays as the button leaves it after that |
| `sketch-solid` | The sketch panel's solid card; it has `data-muted` until the sketch has a closed profile, with its `.tp-card-reason` line on why it can't make a solid yet (the first problem the check found, or what's missing) |
| `sketch-flip` | Flip at the right of Direction's label line: `aria-pressed` when the extrusion goes the other way from its default for the result |
| `sketch-picked` | With Select, the picked curve and its size ("Line, 20.00 mm") |
| `sketch-svg-open`, `sketch-svg`, `sketch-svg-add` | Import SVG in the sketch panel: the button after the solid card that opens and closes the form (`aria-pressed` while open), the form itself (the file, Size, the width, height or scale, and Center X and Y), and its Add to sketch, off until a file is chosen |
| `sketch-project-card`, `sketch-project` | The sketch panel's Project card (desktop) and what it holds on every layout: the kinds to project, Use as for new projections, and each projection's row |
| `sketch-project-edges`, `sketch-project-face`, `sketch-project-body` | The options of Project's segmented row: checked while the view picks that kind, and pressed again to stop; `sketch-project-hint` says what to click, and `sketch-project-done` ends an edges projection |
| `sketch-projection-<id>` | One projection's row (`p1`, `p2` and on): its name, Use as (Real or Reference), and `sketch-projection-<id>-remove`, which takes it and its curves out of the sketch (a step opened from the history shows the name and mode only); `sketch-projection-<id>-lost` says why its source is gone |
| `sketch-trace-open`, `trace-dialog`, `trace-file`, `trace-preview`, `trace-count`, `trace-note`, `trace-add` | Trace image: the sketch panel button beside Import SVG, its dialog (a sheet on a phone), the PNG or JPEG chooser, the image with the traced area drawn over it (a click picks a color in the Color mode), the count line under it, the form's problem or the engine's refusal, and Add to sketch, off until a preview has traced |
| `shape-boxes`, `shape-box` | The dimension boxes on the shape, with the new Model feel: `shape-boxes` groups them (`data-mode` is `draw` for the shape being drawn, `edit` for a picked one), each `shape-box` is one field (`data-box` is `width`, `height`, `length`, `angle` or `diameter`; `data-typed` while a typed value holds it; `data-set` is `driving` or `driven` on a picked shape) with its number input inside |
| `sketch-pills`, `sketch-pill` | The live numbers beside the cursor in the view while a drawing tool is on (group "Exact size"); each pill has `data-label` (X, Y, Length, Angle...) and the focused one `data-focus`; typing edits it, with inputs named by label and unit, the group gets `data-typing` and a pill with typed text `data-typed`, and holds still while typed in; the group stays inside the view and off the cursor's point |
| `sketch-result-reason` | Sketch: the line under Result saying why Join and Cut are off (no body to join or cut) |
| `sketch-plane-ask`, `sketch-plane-keep`, `sketch-plane-drop` | Sketch: Other plane with something drawn asks first, with Keep drawing and Drop it and pick a plane |
| `sketch-look` | Look at the sketch, among the view's camera buttons while a sketch is open |
| `sketch-finish` | The shelf's Finish sketch button while a sketch is open (Ctrl/Cmd+Enter): the sketch goes in the timeline without a solid; it is the primary until the sketch can make a solid, when the panel's Extrude takes over |
| `sketch-ctx` | A finished sketch's menu, from the timeline strip or the Model tree |
| `sketch-ctx-edit` | In a finished sketch's menu: Edit sketch |
| `sketch-ctx-extrude` | In a finished sketch's menu: Extrude, which opens the sketch tool to extrude it |
| `sketch-ctx-revolve` | In a finished sketch's menu: Revolve |
| `model-tree-sketches` | The Sketches folder in the Model tree: the design's sketches from the timeline, rolled back ones dimmed |
| `model-tree-sketch` | A finished sketch's row in the Sketches folder: double-click edits it, right-click opens its menu. While Loft or Sweep is open a click picks it there, and a picked row has `data-pick` (its number in the loft, or Profile or Path) |
| `solid-result-new`, `solid-result-join`, `solid-result-cut`, `solid-result-reason` | Loft and Sweep: the Result options, and the line under them saying why Join and Cut are off |
| `loft-sides-straight`, `loft-sides-smooth` | Loft: the Sides options |
| `loft-ring-row`, `loft-ring`, `loft-ring-reason` | Loft: the Closed ring row, its checkbox, and the line saying why it is off (fewer than 3 profiles) |
| `loft-profiles`, `loft-profile`, `loft-profiles-empty` | Loft: the numbered profiles list, one row per profile in loft order (`data-kept` on a profile the step keeps with no sketch to match), and the note while it is empty |
| `loft-profile-up`, `loft-profile-down`, `loft-profile-remove` | Loft: a profile row's Up, Down and Remove buttons |
| `loft-message`, `sweep-message` | Loft and Sweep: a refused pick or the engine's refusal, above the footer |
| `sweep-profile-row`, `sweep-profile`, `sweep-path-row`, `sweep-path` | Sweep: the Profile and Path rows and their slots; a slot shows what fills it, and the pressed one (`aria-pressed`) takes the next pick |
| `model-tree-bodies` | The Bodies folder in the Model tree, holding the object rows |
| `tl-marker` | The design timeline's marker, a slider: drag it or use the arrows, Home and End to roll the design back |
| `tl-rolled` | The timeline's status while it is rolled back: "Rolled back to N of M" |
| `model-tree-object` | An object row in the Model tree; `data-object-id`, and `data-kind` is `body` (has a history) or `mesh` |
| `model-tree-step` | A step row in the Model tree; `data-object-id`, `data-index` and `data-state` (`done`, `broken`, `skipped`, `suppressed`), and `data-made-by` on the step that made the one face picked |
| `model-tree-step-later` | A step past the timeline marker in the Model tree, dimmed, with its timeline number |
| `model-tree-more` | A step row's More button, which opens the step's menu |
| `model-tree-filter` | The tree's filter field, opened by typing in the tree; Escape shuts it |
| `model-tree-rollback` | The rollback row after the step the part is shown at: drag it, or Up, Down and End with focus |
| `model-tree-rename` | The inline name field of an object or a step being renamed |
| `model-transform-summary` | Transform's position line while a tool is open and Transform is folded |
| `model-tool-crumb` | A tool's header while a step is being edited: the object, then the step |
| `model-tool-apply`, `model-tool-cancel`, `model-tool-more`, `model-tool-repeat` | A tool's footer: Apply (Enter) runs it and closes, Cancel (Esc) closes; on Hole, Fillet and Thread, More (the menu half of Apply) opens Apply and repeat, which runs it and stays open |
| `model-tool-reason` | Over a tool's footer while Apply is off: the one line saying why (the sketch's "Close the outline to make a solid.") |
| `model-tool-state` | A tool panel's state on the right of its header: "No hole yet", "1 edge" |
| `sketch-other-plane` | Sketch: Other plane, in the header after the plane's name; starts the sketch over on another plane or face |
| `cad-font-system`, `cad-font-file` | Text on a face: where the font comes from, the built-in or an installed font, or a TTF or OTF file |
| `model-inspector-multi` | The inspector with two or more objects selected |
| `model-multi-size` | The size the selected objects take together |
| `model-multi-object` | A selected object in the multi-selection; `data-object-id`; selects it alone |
| `model-ctx` | An open Model tree menu, from a right click, a long press, Shift+F10 or More; `data-target` is `step` or `object` |
| `model-ctx-edit`, `model-ctx-roll`, `model-ctx-suppress`, `model-ctx-rename`, `model-ctx-earlier`, `model-ctx-later`, `model-ctx-faces`, `model-ctx-sketch`, `model-ctx-end` | A step menu's items: edit it, roll the part back to it, turn it off or on, rename, move, select the faces it made, show its sketch, roll back to the latest |
| `model-ctx-lock`, `model-ctx-printable`, `model-ctx-split-objects`, `model-ctx-split-parts`, `model-ctx-merge`, `model-ctx-duplicate`, `model-ctx-center`, `model-ctx-drop`, `model-ctx-slice` | An object menu's items, with `model-ctx-rename`: lock, printable, split, merge, duplicate, center, drop to the bed, go to Slice |
| `danger-model-ctx-delete` | Delete in a Model tree menu: a step's asks first, an object's removes it as the Delete key does |
| `model-ring` | Model's ring menu in the 3D view, from a right click, Shift+F10, or More actions in a finger's `select-other` list; `data-target` is `object`, `face`, `edge` or `empty`. Its slices are `model-ring-<verb>` (`cut`, `array`, `duplicate`, `drop`, `rename`, `lock`; `push`, `sketch`, `shell`, `lay`, `text`, `measure`; `fillet`, `chamfer`; `shape`, `model`, `arrange`, `fit`, `all`, `paste`), and `model-ring-more` is its middle |
| `model-ring-list` | The ring's full list, opened from its middle or Add shape; items are `model-ring-list-<verb>` and `model-ring-list-shape-<shape>` |
| `danger-model-ring-delete` | Delete in the ring's full list: removes the object as the Delete key does. Never on the ring itself |
| `select-other` | Model's Select Other list, from a press or a finger held still on a model for half a second, or Alt+S at the pointer: everything under the spot, front to back. `data-target` is `pointer` or `touch` (44 px rows) |
| `select-other-row` | One thing in the list; `data-kind` is `edge`, `face` or `body`, `data-index` its place, and its name reads "Top face on Box". Hovering or focusing it shows what it picks; choosing it picks it |
| `select-other-more` | More actions, at the end of a finger's list: opens `model-ring` for what is under the spot |
| `select-other-tag` | The tag beside the pointer after a click on a spot with several things under it: what is picked and which of how many ("2 of 4"); clicking the same spot again steps on |
| `danger-model-confirm-delete` | Delete in the dialog that asks before a step is deleted |
| `parked-chip` | The chip that says a modeling tool is parked while you work in Slice |
| `hole-size-words`, `thread-words` | The hole and thread tools' size in words |
| `value-<name>` | A named value in the values panel |
| `brim-ear-count` | The number of painted brim ears |
| `cut-conn-tol-source` | Where the cut connector tolerance comes from |
| `pv-change`, `pv-purge` | Preview: the tool change and the purge at the playhead |
| `pv-layer-jump` | Preview: the jump to a layer field over the layer number |
| `pv-show-toolhead`, `pv-show-gantry` | Preview: the playback bar's Show toolhead and Show gantry checkboxes (icon toggles on a folded bar, still checkboxes) |
| `layer-pins` | Preview: the pause, color change and custom G-code pins over the playback bar's Layer slider |
| `preview-drawer` | Preview: the playback bar under the view; `data-mode` is `slim` while it is shut to its transport row, and its `edge-tab-bottom` opens the sliders |
| `plate-tools-group` | The plate toolbar with the view switch under it; `data-moved` is set once the person dragged it |
| `plate-tools-grip` | The grip at the toolbar's end that drags the group (the arrow keys move it too) |
| `plate-picker` | The plate picker at the foot of Slice's view: the previous plate, the plate in view and the next, one row |
| `plate-picker-prev`, `plate-picker-next` | The picker's previous and next plate buttons (Shift+[ and Shift+]); disabled at the first and last plate |
| `plate-picker-current` | The plate in view (thumbnail, `Plate N`, its name cut in the middle with the full name in `data-full`, and `of M`); opens the sheet |
| `plate-sheet` | The sheet of every plate, opened from the picker; its cards (`.pp-card`) carry `data-state` (`empty`, `not-sliced`, `slicing`, `sliced`, `stale`) |
| `plate-sheet-search` | The sheet's Find a plate field: words of the name, or a plate number |
| `plate-sheet-all`, `plate-sheet-not-sliced` | The sheet's All and Not sliced filter |
| `ph-placeholder` | The phone view's placeholder |
| `ph-no-camera` | The live view's line under the placeholder when the printer has no camera, so the camera guard can't watch it |
| `ph-camera-rate` | The live view's camera frame rate, the pictures a second reaching it over the last 10 seconds |
| `ph-web-ui` | Open the printer's own web page from the printer view (only on the printer's network) |
