# AGENTS.md

Guidance for coding agents working on Waypoint, a GPUI desktop editor for
Eurobot robot paths. See `README.md` for what the app does from a user's point
of view.

## Commands

```sh
cargo build                      # debug build
cargo run -- path/to/project.json
cargo test                       # unit tests + headless UI tests (~1 s)
cargo clippy --all-targets       # must be warning-free
```

Every commit must build, pass `cargo test`, and be clippy-clean.

## Architecture

```
src/
  main.rs          app start: fonts, assets, key bindings, window
  theme.rs         neutral light/dark palette (Theme global), fonts, RADIUS
  assets.rs        embedded icons (Icon enum) + shipped templates, served by the AssetSource
build.rs           embeds every file in assets/templates/ (generates TEMPLATE_FILES)
  titlebar.rs      window frame: the toolbar doubles as the title bar; CSD controls/resize
  mac.rs           macOS fix: forwards right/middle-button drags to gpui's view
  geom/            pure geometry, no gpui
    vec.rs         Vec2 (serialised as [x, y]), Pose, wrap_angle
    path.rs        Path, Segment(Kind): Straight | Turn | Hermite; sampling; auto turns
    shape.rs       Shape: Rect | Circle | Polygon (convex)
    footprint.rs   Robot footprint and in-place sweep radius
    collision.rs   SAT clearance vs walls/obstacles → Report
    snap.rs        region snap: robot contact outlines (Minkowski) + point/edge snap
  model/           documents and files, no gpui
    map.rs         Map, Obstacle, Region, RegionColor, Origin
    project.rs     Doc (map + robot + paths, the undo unit), Project JSON file
    history.rs     snapshot undo/redo
    template.rs    shipped (assets/templates, embedded) + user templates
    mod.rs         config_dir()
  export/          Exporter trait + EXPORTERS list; json.rs (segments with parameters),
                   capek.rs (Rust drive calls and waypoint routes for ../capek)
  ui/
    background.rs  renders SVG backgrounds at a bounded size (resvg)
    canvas.rs      View/Xform (world↔screen), handles & hit-testing, painting
    dock.rs        dock Layout (panels per side, widths, splits), persisted
    fields.rs      inline field editor (Field enum, Edit, key handling)
    widgets.rs     chip/button/icon_button/badge/tooltip helpers
    workspace.rs   root view: state, actions, key bindings, toolbar, status, render
    workspace/
      mouse.rs     canvas input: selection, pending actions, drags, previews
      inspector.rs field values (number/set_number), per-selection sections
      panels.rs    Selected / Outline / Robot / Environment / Project panels, docks, template menu
      files.rs     open/save/export/templates (async file dialogs)
      tests.rs     headless gpui interaction tests
```

Data flow: `Workspace` owns a `Doc`. Edits go through `edit_doc` (one undo
step) or, while dragging, `begin_drag_edit`/`end_drag_edit` around in-place
mutation plus `refresh`. `changed`/`refresh` re-run `Path::fix_auto_turns`,
clamp the selection and bump `revision`; `ensure_analysis` caches sampling and
the collision report per revision. Rendering clones what the canvas needs into
a `Frame` and paints it in a gpui `canvas` element.

Dock panels are sized from measurements of the previous frame
(`panels::Metrics`: each panel's content height, each dock's height; a hidden
`canvas` reports them and notifies on change). `dock::allocate` gives every
panel its content height, shares spare height by the panels' `shares`, and when
the dock is too short lets panels that need less than their fair share keep
their whole content while the others scroll. Until measured, panels fall back
to content size growing by share.

Interaction has **no modes**: `pending: Option<Pending>` holds a one-shot
action (draw path / shape / measure). With `None`, the canvas selects and
drags. Keep it that way; don't reintroduce tool modes.

## Conventions

- Units: millimetres and radians, angles counter-clockwise from +x, origin in a
  table corner. `Map::origin` only changes how the table is *displayed* (y up
  or down); the geometry is always the same.
- A pose is the robot's rotation centre; `theta` is the body heading. On a
  reverse segment the direction of travel is `theta + π` (`travel_heading` /
  `body_heading` in `geom/path.rs`).
- `geom` and `model` must not depend on gpui. Put tests next to the code
  (`#[cfg(test)] mod tests`).
- File formats are serde JSON. `Vec2` serialises as `[x, y]`; shapes and
  segment kinds are internally tagged (`"type"`) and flattened into their
  parent. Changing them changes the project and export formats: bump the
  version and note it as a breaking change.
- Paths, obstacles and regions have a `hidden` flag (saved only when true,
  stripped from the export). Hidden items are skipped when painting and
  hit-testing on the canvas, but still count in the collision analysis.
- Obstacles and regions have a `snap` flag (default on, saved only when off):
  region snap uses every item with it on, hidden or not
  (`Workspace::snap_targets`, regions first, then obstacles).
- UI style: neutral zinc palette with a single blue accent (`theme.rs`), 1px
  borders, `RADIUS` corners, sentence case, Lucide icons with tooltips on
  icon-only buttons. Use `Theme` tokens, never hard-coded colours (region
  colours in `canvas::region_color` are the exception).
- Buttons in the toolbar must stop mouse-down propagation (the widgets do this
  through `pressable`), or pressing them starts a window drag.
- Commits follow Conventional Commits (`feat(scope): …`, `fix: …`,
  `refactor(…)!:` plus a `BREAKING CHANGE:` footer). Commit in small,
  functional steps.

## Testing the UI

`src/ui/workspace/tests.rs` drives the real `Workspace` on gpui's headless test
platform (dev-dependency `gpui` with `test-support`). It simulates clicks,
drags and keystrokes at table coordinates through `at()`, `click()`, `drag()`.
Add a test there for new interactions. Press shortcuts with
`secondary-…` (`Cmd` on macOS, `Ctrl` elsewhere), like the bindings: `ctrl-z`
fails on the macOS CI runner. Tests never touch the user's config:
`Layout::load/save` are no-ops under `cfg(test)` and `templates_dir` is `None`.

Visual check on Linux: GNOME blocks input injection, but screenshots work
through XWayland:

```sh
WAYLAND_DISPLAY= ./target/debug/waypoint project.json &
id=$(for w in $(xprop -root _NET_CLIENT_LIST | grep -o '0x[0-9a-f]*'); do
  xprop -id $w WM_NAME | grep -q '"Waypoint"' && echo $w; done)
import -window "$id" shot.png     # ImageMagick
```

To see a state that needs input (an open menu, the draw bar), temporarily
change the initial value in `Workspace::new`, take the screenshot, and revert.

## Gotchas

- **Git LFS.** Fonts (`*.ttf`) and `assets/templates/*.svg` are LFS files
  (`.gitattributes`). Without `git lfs` installed a clone gets pointer files,
  and the build embeds those instead of the assets (fonts fail to load, the
  shipped-template test fails). CI checks out with `lfs: true`.
- **gpui 0.2.2 from crates.io.** APIs differ from Zed's main branch: check the
  source in `~/.cargo/registry/src/*/gpui-0.2.2` rather than guessing.
- **Shipped templates** are every `.json` in `assets/templates/`, embedded by
  `build.rs`; `default.json` is the startup/new-project template. A relative
  `background` in one refers to an image shipped beside it and becomes
  `asset:templates/<file>` (`map::ASSET_PREFIX`), loaded through the
  `AssetSource` rather than from disk. UI tests reset `doc` to
  `Doc::default()`, so they don't depend on the template's contents.
- **SVG backgrounds** must not go through gpui's `img()`: it rasterises SVGs at
  intrinsic size × 2, and a table in millimetres becomes a ~22 000 px bitmap
  that the GPU clamps at 8192 px (most of the table smears). `ui::background`
  renders them at `MAX_SIDE` px on a background task with the app's embedded
  fonts (loading system fonts took ~10 s); `Workspace::ensure_svg_background`
  caches the result per background. Keep `resvg` on gpui's version (0.45).
- **libc pin.** `Cargo.toml` pins `libc < 0.2.190` because gpui's
  `xattr 0.2.3` uses `libc::ENOATTR`, which newer libc removed on Linux. Drop it
  when gpui is updated.
- **Right/middle drags on macOS.** gpui 0.2.2's `GPUIView` only registers
  `mouseDragged:`, so right/middle drags (panning) never produce mouse moves.
  `mac::forward_other_button_drags` adds `rightMouseDragged:` and
  `otherMouseDragged:` with the same handler at start-up. Headless tests don't
  go through the platform layer, so they can't catch this.
- **Window decorations.** `main.rs` requests `WindowDecorations::Client`, so the
  toolbar is always the title bar on Linux (`titlebar.rs`). Don't drop it:
  gpui defaults to server-side decorations, and on GNOME Wayland (no
  xdg-decoration support) it still reports `Decorations::Server`, so no title
  bar would be drawn at all. Test with both `cargo run` (Wayland) and
  `WAYLAND_DISPLAY= cargo run` (X11).
- **No system fonts.** On Linux gpui's text system loads every system font at
  start-up (seconds with thousands installed), so `main.rs` hides them while
  `Application::new` runs (`without_system_fonts`). Every text must therefore
  use an embedded font: the workspace root sets `FONT_SANS`, and views with
  their own root (tooltips) must set it too, or gpui panics resolving
  `.SystemUIFont`.
- `svg()` icons don't inherit the text colour: pass it to `widgets::icon`.
- Rust 2024 `impl Trait` returns capture all lifetimes. Render helpers that
  take `&self` and `cx` return `impl IntoElement + use<>` so several can be
  built in one `render`.
- Fonts are static TTF instances (GPUI's Linux text stack handles variable
  fonts poorly), subset to Latin/Cyrillic. Their OFL licences and the Lucide
  licence must ship with releases (see `release.yml`).
