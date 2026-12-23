# Cobblestone

## Sharpen your thinking.

**The open-source knowledge base and note manager for your private thoughts.**

> Your notes are yours. Cobblestone stores everything locally as plain Markdown files — on your device, in your directory, under your control.

Use it as a **personal knowledge base**, a **todo list**, a **daily journal**, or a fast place to capture thoughts.

**Release:** Cobblestone 0.1.0. See [ROADMAP.md](ROADMAP.md) for ongoing work.

---

## Quick start — desktop

**Install on Apple Silicon:** download `cobblestone-macos-aarch64.dmg` from [GitHub Releases](https://github.com/gribanoid/cobblestone/releases) when available, open it, and drag Cobblestone to Applications. No Apple Account or Terminal commands are needed. The build is not notarized. If macOS blocks the first launch, follow [Apple's instructions for opening a trusted app](https://support.apple.com/en-us/102445).

The desktop app uses Rust and **Dioxus** to display the interface in the system webview. The webview runs the bundled CodeMirror editor and JavaScript that handles browser events.

On launch, choose a saved vault, create the default vault in `~/Documents/CobblestoneVault`, or open a folder of Markdown files using the system folder picker or its absolute path. The last opened vault appears first. Set `CB_DIR` to open a specific vault directly.

```bash
git clone https://github.com/gribanoid/cobblestone
cd cobblestone
```

**Prerequisites (one-time):**

```bash
rustc --version      # current stable Rust
xcode-select --install   # macOS only, if needed
# Ubuntu desktop build dependencies
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev \
  librsvg2-dev libssl-dev libxdo-dev patchelf
make deps            # cargo fetch + dioxus-cli
```

**Run / build:**

```bash
make desktop         # run the native Dioxus desktop app
make desktop-build   # release app and assets: target/dx/cobblestone/release/
make macos-bundle    # macOS application: target/macos/Cobblestone.app
make macos-dmg       # macOS disk image: target/macos/cobblestone-macos-<arch>.dmg
```

### Branches and releases

Push development work to `develop` and target it with pull requests. Reserve `master` for releases. CI runs on pull requests and pushes to both branches.

To release, merge the tested changes from `develop` into `master` and push a `vMAJOR.MINOR.PATCH` tag on the release commit. GitHub Actions checks that the tagged commit belongs to the history of `master` and that the tag matches the Cargo workspace version. Once all checks pass, it publishes the macOS, Linux and Windows packages with `SHA256SUMS` to [GitHub Releases](https://github.com/gribanoid/cobblestone/releases).

Extract the complete Linux or Windows archive before running Cobblestone so the executable can find its assets. The Linux package is built on Ubuntu 24.04.

**Notarized macOS build:** the publisher can provide a Developer ID Application signing identity and a [notarytool keychain profile](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow) to produce a DMG that Gatekeeper can verify.

```bash
MACOS_SIGN_IDENTITY='Developer ID Application: Your Name (TEAMID)' \
MACOS_NOTARY_PROFILE='cobblestone-notary' make macos-dmg
```

Contributors can run the same [Makefile](Makefile) targets from any editor or terminal. Run `make help` to list the targets.

**CI checks**

Run `make ci` locally for formatting, Clippy, tests and Rust documentation. GitHub Actions also builds the web bundle, checks dependencies and runs AddressSanitizer.

| Check | Tool |
|-------|------|
| Format | `cargo fmt --check` |
| Lints | `cargo clippy -D warnings` (desktop + wasm) |
| Web bundle | `make web-build` (HTML, WASM and stylesheets) |
| Tests | `make test` (Rust workspace, MCP stdio, editor and reading view, requires Node.js 22+) |
| Docs | `make doc` (rustdoc with `-D warnings`) |
| Advisories | `cargo deny` |
| Memory bugs (core) | AddressSanitizer on nightly |

### Learn Rust with Cobblestone

Start in [`cobblestone-core`](crates/core/src/lib.rs). Read `Store::with_root`, `Store::create` and `Store::read` alongside the tests in the same file. `PathBuf` owns the vault path, `&str` borrows a note's name or contents, and `Result` lets the caller handle I/O errors.

```bash
cargo test -p cobblestone-core --locked nested_note_roundtrip
```

In a local exercise, extend that test to create two notes and check that creating the same name again returns an error. Use the existing temporary vault so you can run it against an empty directory each time.

Next, follow `cb ls` from the `Command` enum and its `match` in [`crates/cli/src/main.rs`](crates/cli/src/main.rs) into the store. Compare the same storage call from the browser API in [`crates/cli/src/web.rs`](crates/cli/src/web.rs) and the desktop backend in [`crates/ui/src/backend/direct.rs`](crates/ui/src/backend/direct.rs).

For an example of a closure, follow `update_note` in [the MCP write tools](crates/cli/src/mcp/write.rs) to `Store::replace_if`. The server supplies a function that compares revisions. The store calls it at most once with the current Markdown, which is why the argument is `impl FnOnce(&str) -> bool`. Compare it with [`Store::trash_note_if`](crates/core/src/trash.rs). Run `cargo test -p cobblestone-core --locked conditional_` to see how a rejected change leaves the original file intact.

To see how Cargo features combine across dependencies, run `cargo tree -p cb --locked -e features -i tokio`. The CLI requests `macros`, `net`, and `rt-multi-thread`. The feature tree also shows what Axum and the static file server enable.

---

## Why Cobblestone?

| | Cobblestone |
|---|---|
| **Storage** | Plain `.md` files in your selected vault (nested folders supported) |
| **Privacy** | Notes stay on disk. Optional MCP clients can access a vault you select and may send content to their provider. |
| **Interfaces** | Native desktop app · Browser UI · Terminal CLI · Local MCP server |
| **License** | MIT |
| **Lock-in** | None — edit files with any text editor |
| **Cost** | Free, always |

---

## Graphical UI

Desktop and browser share the same **Dioxus** UI (`cobblestone-ui`). Desktop calls `cobblestone-core` in-process; the browser UI is WASM and talks to REST `/api/*` served by `cb web`.

**Features:**

- Open files in tabs. **+** opens a blank tab with **New note**, **Go to file** and **Command palette**. **Go to file** lists recent notes first.
- **New note** asks for a name and a folder. Enter accepts the typed name or the suggested unused name and puts the cursor in the body. Escape cancels without creating a file. Right-click a folder to start there.
- The folder button shows the file tree. The magnifier opens vault search with highlighted matches and excerpts. Use **…** to sort files or expand and collapse folders. On narrow sidebars, **New folder** also lives in **…**.
- The file tree keeps each item on one line. Hover over a clipped title to see its full path. Drag the sidebar divider or focus it and use the arrow keys. Double-click or press Enter to reset the saved width.
- Folders — create, rename, move, delete (with confirmation)
- Notes — create, rename, move, delete; drag-and-drop in the tree
- Context menus (right-click on notes and folders)
- Search, edit/preview toggle, autosave
- Dark/light theme
- Info panel — tags, metadata, outgoing wikilinks, backlinks (clickable)

CodeMirror is the default Markdown editor on desktop and web. Settings let you
choose line numbers, line wrapping, tab width, or the Rust Live Preview beta.
Use `Ctrl+E` / `⌘E` to switch between editing and reading.

To follow an Enter keypress in Live Preview, start with [bridge.js](crates/editor/src/bridge.js). It reads the selection from the text field and sends the cursor positions to [component.rs](crates/editor/src/component.rs). The [Rust editing code](crates/editor/src/edit.rs) uses those positions to split the Markdown line.

The desktop app watches the selected vault, including its subfolders. When
another editor or a sync tool changes files, Cobblestone updates the file tree,
search results, backlinks and attachment previews. It reloads the active note
if it has no unsaved edits. If the file changes or disappears while you edit,
your draft stays open so you can save a copy or reload from disk.

The desktop app journals unsaved edits in `.cobblestone/recovery` inside the
vault. After an interrupted session it recovers the draft. If the original
changed or was deleted, recovery creates a separate note. The web app warns
before leaving a page with unsaved edits.

The desktop **Projects** dialog can choose an existing folder using the system
picker or a manually entered path. In the graphical app, deleted notes, folders
and attachments go to the project's Trash. Open it from the command palette or
**Settings → Projects** to restore items to their original paths. The CLI
command `cb rm` still deletes permanently after confirmation.

To rebuild the bundled CodeMirror asset after changing its source, run
`npm ci` and `npm run build` in `crates/ui/codemirror`. Cargo uses the checked-in
bundle directly.

In Reading view, follow `[[Plan#Dates|deadline]]` to a heading, or `[[#Dates]]`
to a heading in the current note. To link directly to a paragraph, end it with
a space and a block identifier such as `^task`, then use `[[Plan#^task]]`.
Put the identifier on a separate line after a blank line to target a whole list or quote.

Links resolve by vault-relative path, title, then filename. Use a full path such
as `[[work/Plan.md#Dates]]` if multiple notes share a name. The info panel
skips image embeds and code examples. Click a backlink to open its source in
Reading view and highlight the first passage that references the current note.

When renaming or moving a single note, review any wikilinks that would lose
their target. You can update them, keep the old links or cancel the operation.
In the title field, press Enter or leave the field to submit, or press Escape
to restore the old title. Body edits are saved separately. Link updates keep
aliases, headings and block references and skip ambiguous links, embeds and
code. Moving an entire folder leaves its links unchanged.

| Shortcut | Action |
|----------|--------|
| `Ctrl+S` / `⌘S` | Save current note |
| `Ctrl+P` / `⌘P` | Open the command palette. Use arrows and Enter to run a command. |
| `Ctrl+N` / `⌘N` | Open the new note dialog |
| `Ctrl+O` / `⌘O` | Find a file by title, filename, or folder path |
| `Enter` in file search | Open the selected result in the current tab |
| `Ctrl+Enter` / `⌘Enter` in file search | Open the result in a new tab |
| `Shift+Enter` in file search | Create a note from the entered name or path |
| `Ctrl+Shift+F` / `⌘⇧F` | Open and focus vault search |
| `Tab` (in CodeMirror) | Indent using the configured width |

### Web — `cb web`

```bash
make deps            # once
make web-build       # build WASM UI into crates/ui/dist-web
make web             # or: cargo run -p cb -- web
```

Open `http://127.0.0.1:3000` if the browser doesn't open automatically.

---

## Storage format

Notes are plain UTF-8 Markdown — readable and editable with any tool:

```
~/Documents/CobblestoneVault/
  Shopping List.md
  ideas/
    project-alpha.md
  journal/
    2026-05-27.md
```

- **Title** — first `# Heading` in the file
- **Note ID** — the path relative to the vault, without `.md`. New notes keep the title’s case and spaces, so `ideas/My Note.md` has the ID `ideas/My Note`.
- **Tags** — `#hashtag` in body text (not in headings)
- **Wikilinks** — `[[Other Note]]` for cross-references (resolved in the info panel)
- **Sync** — works with Git, Syncthing, rsync, or any file sync tool

### Example note

```markdown
# Shopping List

*Created: 2026-05-27*

- [ ] Milk
- [ ] Bread
- [x] Coffee  #groceries

Related: [[Meal Planning]]
```

---

## Architecture

```
cobblestone/
  Makefile
  crates/
    core/          # cobblestone-core — storage, search, tree, wikilink graph
    markdown/      # cobblestone-markdown — shared wikilink parsing and resolution
    cli/           # cb binary (clap · ratatui · axum web server)
    ui/            # cobblestone-ui — shared Dioxus UI (desktop + WASM web)
    desktop-app/   # cobblestone-desktop — native Dioxus window + DirectStore
```

All interfaces read and write the same Markdown files. The graphical UI uses a `VaultBackend` trait — `DirectStore` on desktop, HTTP client to `/api/*` in the browser — over the same `Store` methods (`list_tree`, `note_graph`, folder CRUD, etc.).

---

## CLI — `cb`

Terminal interface for scripting, SSH, and quick shell access.

```bash
cargo install --path crates/cli
```

```bash
# Basic usage
cb                        # list all notes (recursive, flat)
cb new "Shopping List"    # create a note (opens $EDITOR)
cb show "Shopping List"   # pretty-print the note to stdout
cb show ideas/project     # nested notes use path-style slugs
cb edit "Shopping List"   # open the note in $EDITOR
cb rm "Shopping List"     # delete the note (asks for confirmation)
cb search "rust async"    # full-text search across all notes
cb backup                 # zip vault → ~/Documents/CobblestoneVault-backups/
cb backup -o ./vault.zip  # custom output path (or a directory)
cb restore ./vault.zip    # restore; aborts on conflicts
cb restore ./vault.zip -f # restore and overwrite conflicting files

# Directory listing
cb ls                     # same as cb — lists all notes
cb ls ideas/              # list files and folders in a subdirectory

# Web UI
cb web                    # opens http://127.0.0.1:3000
cb web --port 8080        # custom port
```

Notes in subfolders appear in `cb ls` and search with their full slug (e.g. `ideas/project-alpha`).

### Local MCP server

The CLI can serve one existing vault over standard input and output. Build
with `cargo build -p cb --release --locked` and configure your MCP client to
launch the resulting `target/release/cb` binary (`cb.exe` on Windows).
The desktop app can stay closed. The server opens no network port and
ignores the default vault, `CB_DIR` and desktop project switches.

Choose the access level when starting the server. Existing clients with
`--allow-write` keep their current access to live notes.

| Flags after `cb mcp --vault /path/to/Notes` | Access |
|---|---|
| None | List, search, read, inspect links and preview note changes |
| `--allow-write` | Also create, replace, patch and append |
| `--allow-write --allow-move` | Also rename or move individual notes and optionally update links to them |
| `--allow-write --allow-delete` | Also move notes to the vault Trash, list deleted notes and restore them |

For clients that accept an `mcpServers` configuration, replace both absolute paths.
This example enables edits and Trash. Add `--allow-move` to enable renames and moves independently of Trash.

```json
{
  "mcpServers": {
    "cobblestone": {
      "command": "/absolute/path/to/cb",
      "args": ["mcp", "--vault", "/absolute/path/to/Notes", "--allow-write", "--allow-delete"]
    }
  }
}
```

Restart the server after changing the flags. Only connect a client you trust.
Its model provider may receive the notes returned by tools. With Trash access,
the client can also restore notes previously deleted in the desktop app.
Use a separate folder to share a smaller set of notes.

| Tool | Arguments | Behavior |
|---|---|---|
| `list_notes` | Optional `offset`, `limit` | Lists relative paths and titles in path order, 30 per page by default, up to 100. |
| `search_notes` | `query`, optional `offset`, `limit` | Matches paths, titles and body text without regard to case. |
| `read_note` | `path`, optional `start_line`, `limit` | Returns full Markdown by default. For excerpts, lines start at 1 and the default is 100 lines, up to 500. A null `next_line` marks the end. |
| `get_note_links` | `path`, optional `offset`, `limit` | Returns resolved `outgoing` links and `backlinks` as separate pages in path order. |
| `preview_note_change` | `path` and either `title` or `folder` | Returns the destination, proposed link edits grouped by file and a plan revision. Use an empty folder string for the vault root. |
| `apply_note_change` | Same arguments as the preview, plus `expected_revision` and `update_links` | Applies the rename or move. Pass `true` to update the reviewed links or `false` to leave them unchanged. Returns the new path and note revision. |
| `create_note` | `path`, `content` | Creates a note and any missing parent folders. Fails if the note already exists. |
| `update_note` | `path`, `content`, `expected_revision` | Replaces the full Markdown only if the revision still matches. |
| `patch_note` | `path`, `old_text`, `new_text`, `expected_revision` | Replaces exactly one case-sensitive match. Include surrounding text to disambiguate repeated passages. |
| `append_note` | `path`, `content`, `expected_revision` | Adds the supplied text verbatim. Include any newlines you need. |
| `delete_note` | `path`, `expected_revision` | Moves a single note to Trash and returns its `trash_id`, original path and deletion time. |
| `list_trash` | Optional `offset`, `limit` | Lists deleted notes newest first. The `deleted_at` field is Unix time in milliseconds. |
| `restore_note` | `trash_id` | Restores a note to its original path. If that path is occupied, both versions stay in place. |

Use paths like `Work/Plan.md`. Read before editing or deleting and pass the
returned `revision` as `expected_revision`. Even an excerpt carries the
revision of the entire note. Use `patch_note` for edits to a passage.
On conflict, read again and reconcile the changes. The server serializes
its own requests and checks the file just before replacing or moving it.
Other applications can still write concurrently.

For a rename or move, use the **plan revision** from `preview_note_change`
as `expected_revision`. Repeat the preview if a file involved in the plan
has changed. Cobblestone stages the edits before applying them and attempts
to roll them back on failure. A multi-file change is not atomic across
external editors or a disk failure.

Before removing a note, inspect `get_note_links` for references that may
break. Deleting leaves links in other notes untouched. To undo a deletion,
pass its `trash_id` to `restore_note` or open **Settings → Projects → Trash**
in the app. Each deletion has a separate ID, even for the same path.
MCP cannot permanently delete files, manage attachments or folders in
Trash, run shell commands or switch vaults.

### Interactive TUI — `cb -i`

Flat list of all notes (newest first) with live preview. Folder tree navigation is on the [roadmap](ROADMAP.md).

```
┌── Notes (3) ──────┬── Shopping List ─────────────────────────────────┐
│ > Shopping List   │                                                   │
│   2026-05-27      │  # Shopping List                                  │
│                   │                                                   │
│   Project Ideas   │  - [ ] Milk                                       │
│   2026-05-26      │  - [ ] Bread                                      │
│                   │  - [x] Coffee                                     │
│   Daily Journal   │                                                   │
│   2026-05-25      │  *Last updated: 2026-05-27*                       │
└───────────────────┴───────────────────────────────────────────────────┘
 q:quit  n:new  e:edit  D:delete  /:search  j/k:navigate  ^D/^U:scroll
```

| Key | Action |
|-----|--------|
| `j` / `↓` | Move down |
| `k` / `↑` | Move up |
| `n` | Create new note |
| `e` | Edit selected note in `$EDITOR` |
| `D` | Delete note (with confirmation) |
| `/` | Live search / filter |
| `^D` / `^U` | Scroll preview pane |
| `q` | Quit |

---

## Plugins & licensing

Cobblestone ships a **first-party Rust** plugin API (`cobblestone-plugin-api`). It does **not** load foreign JavaScript community plugins. Built-ins include Tasks, Quick Capture, Periodic Notes, Dynamic Templates, and Omni search.

See [NOTICE](NOTICE) for upstream references and their licenses, [plugin targets](docs/plugin-targets.md) for supported behavior, and the [roadmap](ROADMAP.md) for planned work.

---

## License

MIT License — see [LICENSE](LICENSE) and [NOTICE](NOTICE).
