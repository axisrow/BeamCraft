# BeamCraft UI

V03: the native window and viewport. It shows the accepted (published) revision of a store.

```text
beamcraft-ui --store ROOT
beamcraft-ui --store ROOT --metrics FRAMES [--width W] [--height H] [--samples 1|4]
beamcraft-ui --store ROOT --screenshot FILE [--width W] [--height H] [--samples 1|4]
beamcraft-ui --synthetic COUNT --metrics FRAMES [--width W] [--height H] [--samples 1|4]
beamcraft-ui --store ROOT --perf-run PLAN [--samples 1|4]
```

- Install `beamcraft-usd-worker` beside `beamcraft-ui`. Model operations use its typed API.
  One verified store read supplies the view, grids, definitions and presets.
- Each distinct mesh is uploaded once and drawn with one instance per element placement.
  Attached read-only references in the [R01 translation-only display profile](../../docs/design/r01-readonly-reference.md#translation-only-viewport-path-issue-137)
  use the same path and contribute to camera fit; unsupported foreign transforms are explicit
  export-view refusals, not invisible or incorrectly placed geometry.
  Coordinates are millimetres, re-centred on the engineering bounds in f64 before f32 conversion.
  Once a scene is on the device the window keeps only its origin, framing and counts, not the
  expanded vertex buffers. A refresh of an unchanged snapshot builds, uploads and draws nothing,
  and meshes the device already holds (same digest) are not expanded or sent again; uploads never
  wait for the device on the UI thread.
- The window draws the 3D image every frame. A resize rebuilds the targets, never the shader or
  the pipeline. MSAA is 4x on a hardware adapter that supports it and 1x on a software (CPU)
  adapter; `--samples 1|4` overrides it.
- Controls, `Mouse` preset (the default): the left button is reserved for selection and never
  moves the camera, middle-button drag pans, Ctrl + middle-button drag orbits, the wheel zooms
  toward the cursor. `Trackpad (macOS)` preset (Details window, from the ribbon): primary drag orbits, Shift +
  primary drag or secondary drag pans, the wheel or a two-finger scroll or pinch zooms toward
  the cursor (the "Invert zoom" toggle flips the scroll direction for macOS natural scrolling;
  pinch and keys keep theirs). Both presets: `+` and `-` zoom from the keyboard, F fits, R
  reloads (`+`, `-`, F and R are ignored while a text field has the keyboard). A click selects,
  Esc clears the selection.
  Orbit drags move the front of the model with the pointer in both presets, rather than
  moving the viewpoint with the pointer.
- Live refresh: the window watches the store's committed revisions and reloads by itself when
  another process (the CLI, an agent) commits to the store it shows; `R` stays for a manual
  reload. The view is framed once, on the first scene with something in it (a default view
  saved with its own target opens on that target instead, as any view does); after that a
  reload (an inserted column, an undo, another process's commit) keeps the camera where the
  user left it, and Fit model frames the whole model on request.
- Native interface (egui/wgpu, entirely Rust, no HTML, JavaScript or WebView): cool neutral
  surfaces, one-point separators, compact Inter controls and cyan actions/selection replace the
  old cream panels, heavy outlines, decorative grids and hard shadows. The model library has a
  navigation sidebar, a compact model table and selected-model details with an icon-labeled Open
  action. Recent models has no duplicate header Open/New actions or search. Search (Ctrl+K)
  is available only in All models and never filters Recent models.
  Double-click or Enter opens a model. A model shows its `thumbnail.png`: the window saves the
  active view there whenever the model is left (window closed, another model opened, back to the
  library), so the library reads no geometry for it. A `thumbnail.png` a person put there (one
  without BeamCraft's PNG text marker) is shown and never replaced. A model with no picture yet
  gets a geometry thumbnail from the model worker on a background thread, cached for up to
  20 models, with an 8,192-triangle budget; failures and larger models show an explicit message
  and Retry, not a fabricated or incomplete preview. Uninspected rows retain generic symbols.
- The window controls are always the operating system's own: on macOS the traffic lights over a
  transparent title bar with a draggable header under them; on Windows and Linux the native title
  bar above the header. The model workspace has a project/save-state
  header and Publish for personal workspaces; Menu, Steel, Edit, View
  and Manage ribbon tabs; resizable project-browser and inspector panes; the native 3D viewport;
  and the compact selection/snap toolbar and status line. Views are listed in the browser.
  The viewport has no floating view tabs, zoom/fit buttons, orientation triad or display-mode
  caption; mouse/wheel navigation and keyboard shortcuts remain available.
  The browser reports the loaded engine
  snapshot, not invented drawings or views. Menu → New and Open create or open another model in
  the same window; Model library (Ctrl+K) returns to the library when launched from the start
  page. Ctrl+K searches supported commands in a native dialog.
  Plate and straight-member placement and the property panel use the model worker.
  Ribbon tools under development stay disabled.
- An orthographic elevation or section shows every level as a dashed line over the model and the
  grids, running a little past them on both sides, with its name and elevation at the right end;
  the view's grid switch shows and hides them with the grids.
- Manage > Levels lists the model's levels from the highest down, with their elevations. With no
  level selected, the form creates levels from a spacing expression read like a grid family's
  (`-1000 1000 6*3500`: the first elevation, then spacings) and optional comma-separated names;
  the rest of the names continue from the last one, or from `Level 1`, skipping names in use. A
  preview lists what Create makes, and the whole batch is one `create-levels`. A selected level is
  renamed, re-elevated or deleted through `update-level` and `delete-element`. With "Beams and
  columns on the level follow it" ticked (the default), a new elevation also moves the axis ends
  of straight beams and columns that lie at the old elevation (`--move-elements true`): a column
  placed up to the level stretches, a beam on it moves. They are matched by position, not by a
  stored binding (H01.2, #820). Every gesture is one revision and one undo unit. A level that
  elements use cannot be deleted. Level plans pick their level from the same list.
- Manage > Rectangular grid restores regular-grid creation in the inspector: U/V coordinate
  expressions, labels, optional line limits, XY origin and rotation. Create invokes the existing
  CLI; Cancel does not write. The pinned snapshot includes grid axes for display and framing.
  Upstream grid selection, properties, local-line editing, intersection snapping and deletion
  remain available in the inspector. Grid guides can be toggled from View.
- Model views (V12): View > Create view (an icon dropdown of every construction) builds plan,
  elevation, section, grid, level, part, assembly, face and camera views, by picking points or a
  face in the model where needed (the picks fill the plane, Apply creates the view); each view has
  its own plane, projection, visible height, depth, work area, render mode, grids, hidden kinds,
  colour, opacity and filter overrides (each filter shown or hidden, coloured and made
  transparent; the first matching filter decides). The view properties are in the right panel
  as a properties grid with a view preset picker and the filters table: clicking empty space in
  the viewport or a view in the browser shows them, and the free 3D view offers "Save as view".
  View > Filters edits the filters (rows of field, operator and value). The project browser is a
  tree of folders, as Revit's browser organised by folder: the default view on its own row,
  then the folders and the views by name, each view's kind (plan, elevation or section,
  inclined; 3D is a way of looking at any view, not a kind) shown by its icon; a search field, a filter menu (quick access, favourites, previews), drag to a folder or into the work area, and a context menu; a double click
  opens a view. A plan or an elevation makes its plane the working plane; the default view and
  an inclined view keep the model's working plane (set an inclined one in the Work plane section). 3D / plane (Ctrl+P, shown in its tooltip) toggles 3D and the view plane, and
  Ctrl+Tab cycles the open views. Views open as tabs in tab groups that split the work area: a
  tab dragged onto a group's edge splits it, dividers resize the groups, and the active tab takes
  selection, picking, snapping and tools. Windows: Open beside, Close inactive, Tab views, Tile
  views, Arrange (Tabs, Tile, Tile horizontal, Tile vertical, Maximize / restore). Filters and
  view presets also come from the environment's presets file, like the part presets; the
  user's own view presets are kept in `view-presets.json` in the configuration directory.
  On macOS a tab's close glyph sits first and shows under the pointer, as macOS tabs do;
  elsewhere it sits last. Views are display state beside the store and never change the model.
  See [model views](../../docs/design/v12-named-views.md).
- View retains all five render modes (Wireframe, Transparent, Grey, Shaded, Selected only)
  and the upstream remappable Ctrl+1 through Ctrl+5 shortcuts. Mode changes never reload the
  model. See [render modes](../../docs/design/v16-render-modes.md).
- Resizable windows use equal 40-by-28-point title-bar buttons with centered, thin line icons,
  a distinct restore glyph when maximized, neutral hover feedback and a red close hover.
  The compact welcome window retains equal 28-point minimize/close buttons without maximize.
- The property inspector pins Apply and Reset at the bottom. Apply validates and submits through
  the same property update as the CLI; Reset restores the last inspected values.
  Reload re-reads current properties. Levels are selected by name and elevation; assignment changes
  only the relationship, without moving the part. Quantities show unavailable/stale states explicitly.
  Command arguments, revision hashes and Preview/Commit steps are absent from normal object workflows.
- Theme is chosen on the welcome screen, not repeated in the library or model title bars:
  **System** (default), **Light**, **Dark**. System follows live OS theme changes. The preference
  persists in the user's settings file through the `session` crate, on a worker thread;
  `--config-dir` also scopes appearance when supplied to the start page. Load/save errors are
  visible with Retry. `BEAMCRAFT_THEME=light|dark` is a non-persistent override; the selector is
  disabled while it is active.
- The welcome window uses a compact content-sized layout and equal minimize/close controls,
  without maximize or a subtitle. Theme changes discard a mixed-style frame so backgrounds,
  inputs and dropdowns switch together without color animation; a fresh launch restores the
  saved preference automatically.
- New model uses `session::project::next_project_name` and numbered default names (`New Model`,
  `New Model 1`, etc.). Suggestions run off-thread and never overwrite a typed name; the
  model worker reserves the final name and applies the chosen environment template.
- The native Menu follows the prototype's dark 232-point navigation, section headings and
  flat 42-point command rows. New shows the model-creation form and Open lists recent models
  with Browse…, both inside the menu (Esc returns to the model); only windows started from the
  library offer them. Project properties is a read-only page of what the store's head records
  (name, folder, project ID, created and last-change times in UTC, state) and of the session
  (environment, author, units, the revision on screen); project information fields are not
  stored in models yet. Catalogs inspect actual model definitions, and unavailable settings/import/export/editor actions stay disabled instead
  of suggesting unsupported functionality. Inner pages (catalog lists, About) have ‹ Back; Esc
  goes back one level and, on a top-level page, returns to the model. See
  [the menu](../../docs/design/menu-backstage.md).
- The bottom-left corner of the status bar is the one place for messages, one at a time: a refusal,
  the running command, something wrong until it is mended, reading, the last outcome or the next step
  of the tool, and the selection. No panel shows a message of its own.
- The bottom toolbar has 20 compact 24-point entity controls and 13 snap/constraint controls,
  in separate dense rows on the left and right with small group separators. Glyphs are
  contributor-original Rust drawings. The eight upstream selection-class filters and nine
  engine snap kinds are wired to these controls; with every snap off nothing snaps.
  Reference and physical geometry are independent source masters. Grids is an additional
  reference-source gate. Endpoints/midpoints/intersections and Nearest are independent point
  kinds: grids ON with Nearest OFF permits only the selected discrete grid points. The same
  rule applies to member axes and physical edges. See [the switch matrix](../../docs/design/v11-construction-snaps.md).
  O or the orthogonal switch constrains construction to local X/Y/Z. Unsupported filters/constraints remain disabled with explanatory tooltips.
  Search stays available without displaying its keyboard shortcut.
- Interactive creation: choose Plate, Beam or Column, set thickness/profile/material/class,
  then pick points in the viewport. A member's second point creates it; a plate takes ordered
  contour vertices. Aim, type a length in mm and press Enter to add the next point in that 3D direction.
  Enter without a length, right-click, wheel-click, the first vertex, or Finish plate finishes the contour.
  Backspace removes a typed digit or draft vertex; Reverse direction explicitly changes contour winding.
  Esc, Cancel or a tool change discards unfinished points without writing. Invalid contours are
  refused by the engine and remain editable. Numeric coordinates remain available for precision.
  Free points use the working plane (world XY by default), while cursor snaps can pick spatial geometry.
  The engine infers a planar contour frame without changing the session plane or flattening vertices.
  Snaps include physical vertices/edges, midpoints, authored beam axes/centers and grid intersections;
  hidden grids are excluded, and exact targets take priority over nearest-line candidates.
  The contour outline, snap marker and member axis
  follow the same resolved point as the final click. Supported member body previews use the engine.
  Move and Copy work by two points, by rotation or by mirror; Array takes distances such as
  `2*5000 3000`. Their X, Y and Z are the axes of the work plane, shown in the corner of the view.
  Move/Copy/Delete also use direct modelling actions, while their existing verified command
  adapters remain internal. See [the design note](../../docs/design/v06-properties-interactive-creation.md).
- While the interactive window is up, the process stays silent. When it ends because the user
  quit, its last stdout line is one JSON object: `{"outcome":"window_closed","by":"user",
  "cause":"close_button"}` for the close button (or any close request the window saw) and
  `..."cause":"quit_command"` for Cmd+Q or a menu quit. A cause that could not be established
  prints `"cause":"unknown"` and never claims `"by":"user"`. A panic keeps its message and a
  non-zero exit status, a signal leaves no line at all, and `--screenshot`, `--metrics`,
  `--perf-run` and `--window-shot` print exactly their own replies instead (issue 849).
- `--metrics` renders offscreen without a window and prints one JSON object (adapter, scene size,
  upload, per-frame median and p95). `--synthetic` measures synthetic kernel plates for scale.
  `--screenshot FILE` renders one fitted frame the same way and writes `FILE` as a PNG (created
  new, never overwritten), printing one JSON summary; `--yaw RAD` and `--pitch RAD` point the
  fitted camera from another direction (pitch above the horizon, clamped to the orbit bounds),
  `--projection ortho` switches to the orthographic projection, `--zoom EXP` is the logarithmic
  zoom (frame lengths scale by e to its power: 1 is about a 2.7x close-up, a negative value
  zooms out, the accepted range is -10 to 10) and `--pan MM,MM` shifts the fitted target in
  screen-plane millimetres, +X to the right and +Y up. `--colour-set TEXT`
  names a built-in set (`Catalogue`, the default, or `Part classes`) or a `colour-sets.json`
  file holding exactly one set of its own, evaluated by the same path the window uses;
  `--background light|dark` (default `dark`) renders over a light paper tone instead of the
  dark clear colour, so a frame can match a drawing-style reference picture (issue 537).
  The project grids ride the screenshot like the window's: they are read from the same framed
  `export-view --with-grids true`, the camera fits the union of model and grids, and the
  window's own grid painter draws the lines and labels over the render through one headless
  egui pass (`grid_lines` in the reply counts them); `--grids false` leaves them out of both
  the picture and the fit (issue 543).
  `beamcraft screenshot-view --store ROOT --out FILE [--yaw RAD] [--pitch RAD] [--projection
  ortho] [--zoom EXP] [--pan MM,MM] [--colour-set TEXT] [--background light|dark]
  [--grids true|false]` drives this
  from the CLI, finding the UI binary next to its own executable.
- `--perf-run PLAN` opens the window, runs a scripted measurement in it and prints one JSON report:
  `PLAN` is a comma-separated list of `load`, `idle:S`, `ui:K` (frames without a viewport change),
  `orbit:K`, `reload:K`, `select:K` (clicks onto box elements), `cancel:K` (a click, Esc while its
  lookup runs, another click), `edit:K` (creates K plates in the store through the Create panel's
  command path) and `resize:K`. Each phase reports frames, 3D draws, submits, uploads and bytes,
  pipeline and target builds, selection errors, model work and refresh timings. On Linux, the
  report includes CPU time of the process and its children and the
  resident set size; the exit status is 1 when a phase failed. See `src/perf.rs` and
  [the issue 26 design note](../../docs/design/issue-26-viewport-performance.md).
- The UI font is the admitted Inter, read at run time from `assets/fonts/inter`; without it the
  window runs without text. `default_fonts` is never enabled.

Linux needs a Vulkan driver and the X11 or Wayland client libraries (including
`libxkbcommon-x11`) at run time; a missing window-system library is reported, not a crash.
