# Cobblestone Roadmap

Items are roughly ordered by priority. Product stays **MIT**. See [README](README.md), [NOTICE](NOTICE), [docs/plugin-bridge.md](docs/plugin-bridge.md).

**Current focus:** reliable everyday editing before expanding plugins and navigation.

---

## v0.1 — Foundation

- [x] Plain Markdown storage + `cobblestone-core`
- [x] CLI (`cb`), TUI (`-i`), `cb web`
- [x] Desktop scaffold (Dioxus)
- [x] Tags, full-text substring search, MIT license

---

## v0.2 — Polish & power user *(shipped core UX)*

- [x] Shared Dioxus UI (desktop + web WASM)
- [x] Nested file tree, CRUD, DnD, context menus
- [x] Info panel: tags, wikilinks, backlinks
- [x] CodeMirror source editing and optional Rust Live Preview beta
- [x] Attachments / `![[image]]` paste

- [x] Clickable `[[wikilinks]]` in Reading view
- [x] Open a backlink and highlight the first referencing passage
- [ ] Pinned notes; shell completions; TUI folder tree / mouse

---

## v0.3 — Desktop shell

- [x] Right info panel
- [x] Watch the active vault and refresh the desktop UI after external changes
- [ ] Graph view (force-directed)
- [ ] Split editor/preview
- [ ] Native menu / tray / notifications
- [ ] Custom CSS themes

---

## v0.4 — Web

- [ ] Editor polish on WASM (clipboard parity)
- [x] Search match highlights and excerpts
- [x] Nested folders
- [ ] PWA / offline SW

---

## v0.5–v0.7 — Time, sync, intelligence

- [ ] Due dates / agenda / daemon (overlaps Tasks)
- [ ] Git sync, export, encrypted notes
- [ ] Local LLM / semantic search / spaced repetition

---

## v0.8 — Plugin platform *(mostly shipped)*

First-party Rust plugins only (no foreign `main.js`). Copyleft upstream sources are never vendored.

| Decision | Choice |
|----------|--------|
| API | `cobblestone-plugin-api` + `compat` |
| Id/path map | `cobblestone-plugin-bridge` |
| Load v0 | Static builtins via `plugin-host` |
| Dynamic `.dylib` | Later milestone + license gate |

Shipped:

- [x] plugin-api / bridge / host
- [x] Plugins: `periodic-notes`, `tasks`, `quick-capture`, `dynamic-templates`, `omni-search`
- [x] CLI: `cb plugin`, `today`, `omni`, `project`
- [x] Desktop: ⌘P palette, Reading post-processors, projects modal, editor modes ⌘E

---

## Per-crate roadmap *(reconciled)*

### `cobblestone-core`

The store supports nested folders, attachments, tags, wikilinks and `note_graph`. It can move notes, folders and attachments to the vault’s Trash and restore them to their original paths. Project selection uses `ProjectsConfig`, `CB_DIR` and `projects.toml`.

**Next:**

1. Incremental search index hooks (invalidate via watcher)
2. Extend reviewed inbound link updates from single notes to folder renames and moves
3. Shared backup/restore API (lift from CLI)

### `cb` (CLI)

**Shipped:** ls/new/show/edit/rm/search, TUI, web, backup/restore, plugin + project commands.

The [local MCP server](README.md#local-mcp-server) supports note excerpts,
link inspection, revision-checked edits, previewed note moves and renames,
and opt-in Trash access. Deleted
notes can be restored from the client or the graphical app.

**Next:**

1. Folder CLI parity (`mkdir` / `mv` / tree)
2. Attachment CLI
3. TUI: folder tree + Omni/backend search
4. `plugin run` open `$EDITOR` like `today`
5. Shell completions; `--project` flag
6. Project-aware backup defaults

### `cobblestone-editor`

**Shipped:** block Live Preview, session TDD, embeds, desktop paste.

**Next:**

1. Source ↔ LP parity (IME, selection)
2. Navigation hooks for `[[wikilinks]]`
3. Tables / callouts / front matter (incremental)
4. WASM clipboard path
5. Optional LP post-processors

### `cobblestone-ui`

The shared UI includes the file tree, drag and drop, editor modes, command palette, projects and attachments. Open files appear in tabs. The magnifier opens vault search, and `⌘O` (macOS) or `Ctrl+O` (Windows and Linux) finds a file by name or path.

The sidebar remembers its width. New tabs offer quick actions, and the file
switcher shows recent notes first. The UI previews affected wikilinks before
renaming or moving a note.

**Next:** Graph view and plugin availability in the web interface.

### `cobblestone-desktop`

`launch_desktop` starts the UI and in-process plugin host. At startup, users can select a saved vault, open a folder or create the default vault.

**Next:** menu/tray, window state, deep links to running app — keep UI in `cobblestone-ui`.

### `cobblestone-plugin-api`

**Next:** settings-tab API, editor selection and cursor on `App`, and vault events.

### `cobblestone-plugin-bridge`

**Next:** read-only import of upstream plugin settings from `data.json`. Keep upstream identifiers in the bridge.

### `cobblestone-plugin-host`

**Next:** enable or disable plugins from desktop settings and invalidate cached metadata.

### Plugins

| Id | Next priorities |
|----|-----------------|
| `tasks` | [x] `tasks:toggle`; click in UI; recurrence on complete; query parity; index cache |
| `quick-capture` | `{{VALUE}}` prompt; SELECTION/CLIPBOARD; Multi menu; settings UI |
| `periodic-notes` | settings tab; weekly/monthly next/prev |
| `dynamic-templates` | picker; insert at caret + cursor marker in editor |
| `omni-search` | [x] desktop sidebar; persistent and incremental indexing |

---

## Active implementation queue

Completed reliability work: atomic saves and no-clobber moves, archive validation
before restore, per-session desktop draft recovery, and pre-save checks for
external changes. Desktop reloads the active clean note and offers conflict
recovery for drafts. The graphical app can send items to Trash and restore them,
the command palette supports keyboard navigation, and desktop can choose project
folders using the native picker. The failure paths have regression tests.

Desktop now watches the selected vault recursively and groups bursts of changes.
The tree and active search refresh even when no note is open. Changes to other
files update backlinks and attachment previews while preserving unsaved edits.

Reading view now follows aliases, headings and block identifiers within or
across notes. Backlinks highlight the first referencing passage. Search
highlights matches in titles, paths and excerpts on desktop and web.

Desktop, web and MCP now support reviewing link changes before moving or
renaming a single note. Each plan is checked against the vault before writing.

**Next:** Incremental search indexing. Reindex only files changed since the last scan, with project isolation.

Release checks: workspace tests, desktop and WASM Clippy, JavaScript editor-bridge tests, and a temporary-vault smoke test covering save/reopen, project switching, images, Unicode editing, and backup/restore. Keep destructive checks away from a user's real vault.

Atomic file replacement prevents partially written notes; it does not resolve simultaneous edits from independent applications. Multi-file restore validates the complete archive before publishing, but is not a rollback transaction if the disk fails during publication.

---

## Distribution

- [x] CI release packages, including a disk image for Apple Silicon
- [x] Optional Developer ID signing and notarization build workflow
- [ ] Verify a signed and notarized public release on a clean Mac
- [ ] Homebrew, AUR, Flatpak

### macOS Gatekeeper

Current builds are not notarized. After copying the app from the disk image to Applications, see [Apple's instructions for opening a trusted app](https://support.apple.com/en-us/102445) if Gatekeeper blocks the first launch.

---

## Ideas backlog

Mobile, browser clipper, CRDT sync, Vim bindings, YAML front-matter, licensed dynamic plugins.

---

Contributions welcome — open an issue to discuss ideas.
