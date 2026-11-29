# Zen Folders

Open-source, Windows-style file explorer for Mac.

A Windows 11 File Explorer–style file manager for macOS, written in Rust on
[GPUI](https://gpui.rs) (Zed's GPU-accelerated UI framework).

**Version 1.2.2**

## Install

Download or build `ZenFolders-1.2.2.dmg`, open it, and drag **Zen Folders** onto **Applications**.

The build is ad-hoc signed, not notarized with an Apple Developer ID, so the first launch
needs right-click → **Open** → **Open** (or System Settings → Privacy & Security → *Open
Anyway*).

```bash
scripts/make-dmg.sh      # → target/dist/ZenFolders-<version>.dmg (+ .sha256)
```

## Build & run

```bash
cargo run -p zen-app --release      # run directly
scripts/bundle.sh release           # build "target/release/Zen Folders.app"
open "target/release/Zen Folders.app"
```

The app icon comes from `crates/zen-app/assets/appicon/AppIcon.svg`. `scripts/make-icon.sh`
regenerates `AppIcon.icns` with a transparent background, rendered by
`scripts/render-icon.swift`. The version comes from `[workspace.package]` in `Cargo.toml`
and is written into the bundle's `Info.plist` and the About box.

Requires a Rust toolchain and the Xcode Command Line Tools. Full Xcode is not needed:
GPUI's Metal shaders are compiled at runtime (`runtime_shaders` feature).

On first use, macOS may ask for access to Desktop, Documents, Downloads or removable
volumes. For system-wide browsing, grant **Full Disk Access** in System Settings →
Privacy & Security. When a folder is blocked, Zen shows a button that opens that pane.

## Milestone 1 features

- **Window:** tabs on top (⌘T / ⌘W / ⌘⇧T, drag to reorder, restored on relaunch), a
  nav row (back, forward, up, refresh), a breadcrumb address bar with a dropdown of
  sibling folders per segment, ⌘L for typed paths (`~` works), and a search box that
  filters the current folder.
- **Command bar:** New ▾ (folder, text document), Cut, Copy, Paste, Rename, Delete,
  Sort ▾ (column, direction, group by), View ▾ (Large / Medium / Small icons, List,
  Details, hidden items, file extensions), Properties, and a ⋯ menu.
- **Navigation pane:** Quick access pins (pin or unpin from the right-click menu; drop
  files onto a pin), and This Mac with every mounted volume, its capacity bar and an
  eject button. USB sticks, SD cards and disk images appear and disappear live.
- **Views:** Details (click a header to sort, drag the dividers to resize columns, drag
  a header to reorder columns, optional grouping), List, and Icons in three sizes, all with native macOS file icons.
  The This Mac page shows drive tiles. Lists are virtualized, so 100k-entry folders
  scroll smoothly.
- **Selection:** click, ⇧-click for a range, ⌘-click to toggle, rubber-band (drag from
  empty space or row whitespace; hold ⌘ to add), arrow keys, Home and End, ⌘A, and
  type-ahead to jump by name.
- **Right-click menus** are native macOS menus (NSMenu), with shortcuts and checkmarks.
- **File operations:** copy, cut, paste (interoperates with Finder's clipboard), drag
  and drop (same volume moves, another volume copies, ⌥ forces copy; drops from Finder
  work; dragging past the window edge hands the files to macOS so they can be dropped in
  Finder, Mail or any other app), Trash (Finder's Put Back keeps working), permanent delete with confirmation,
  inline rename (F2; commits on Enter or click-away), new folder (rename starts
  straight away), and undo/redo (⌘Z / ⌘⇧Z).
- **Progress:** each operation gets a card with a speed graph, percentage, items, speed,
  ETA, and pause and cancel buttons.
- **Conflicts:** Replace (merge for folders), Skip, or Keep both, with "Do this for all
  conflicts". If some items fail, a summary lists them with a Retry button.
- **Properties (⌘I):** type, location, size (calculated in the background), created and
  modified dates.
- **Live updates:** folders refresh in place through FSEvents. If a folder is deleted or
  its drive is unplugged, its tab falls back to This Mac.
- **Appearance:** light and dark themes follow the macOS setting.

## v1.1.0–1.2.0: split view and resizable navigation pane

(1.2.0 turned split view into Chrome-style grouped tabs.)

- **Split view, Chrome-style:** drag a tab over the right third of the window (a "Drop
  to open side by side" zone appears), or press **⌘\\**. The two tabs are **grouped into one
  pill** in the tab strip and shown side by side.
  - Clicking either half of the group shows the split and focuses that side. Clicking any other
    tab shows it full width while the group stays intact; click the group again to return to
    the split.
  - You can have several groups.
  - Reordering tabs keeps each group together.
  - **Separate views** (right-click a tab, ⌘\\, or × on the right pane) ungroups the pair.
    Closing one tab of a group leaves the other as a normal tab.
  - Each pane has a slim location header, the focused pane is outlined, **Tab** switches panes,
    and the divider is draggable. Groups and their ratios are remembered.
- **Moving files between panes:** drag and drop (same disk moves, another disk copies, ⌥
  forces a copy), or **Copy to other pane (F5)** and **Move to other pane (F6)** from the
  right-click or ⋯ menu. Undo works as usual. Outside split view F5 still refreshes.
- **Resizable navigation pane:** drag its right edge (160–420 px); double-click the edge to
  reset. Icons view reflows to whatever width it gets.

## Milestone 6 features: integration and updates

- **Open in Zen Folders from anywhere:**
  - Finder right-click → *Quick Actions / Services* → **Open in Zen Folders** (you can give it a
    shortcut in System Settings → Keyboard → Shortcuts → Services)
  - *Open With → Zen* on folders
  - `open -a Zen ~/Projects`, `zen <path>` on the command line, and `zen://open?path=/some/folder`
    links
  - Folders open in a tab (an existing tab is reused); files open their folder with the files
    selected.
- **Share:** right-click → **Share…** or the Share button opens the macOS share sheet
  (AirDrop, Mail, Messages, Notes, …).
- **Update notifications:** checks this project's GitHub Releases
  (`SanketHiremath/zen_folders`) at launch and daily, and with **Check for Updates…** in the
  Zen Folders menu. When a newer version exists, a banner offers *Release notes · Download ·
  Later · Skip this version*, and Download opens the release page. Nothing is downloaded or
  installed by the app in this mode.
- **Optional in-app install:** once a signing key is set up (below) and a release includes
  the signed files, the banner offers *Install and relaunch* instead. Each download must pass
  a SHA-256 check and an **Ed25519 signature** check against the public key built into the
  app, and the swap keeps a backup and rolls back on failure.

### Setting up updates

1. Create the GitHub repository (public).
2. `cargo run -p zen-update --bin zen-sign -- keygen`: writes the private key to
   `~/.config/zen/update-signing.key` (keep it safe and back it up) and the public key to
   `packaging/update-public-key.txt` (commit this).
3. Build releases with `ZEN_UPDATE_REPO=owner/repo`, bump `version` in `Cargo.toml`, and run
   `scripts/release.sh`. Attach the three files it lists to a GitHub release tagged `v<version>`.

Without a key, releases are still announced (notify-only). Set `ZEN_UPDATE_REPO=""` at build time
to turn update checks off entirely.

## Milestone 4 features: archives, tags, Trash

- **Compress to ZIP file** (right-click, or the ⋯ menu): a clean, cross-platform zip
  with no `__MACOSX` folders, created next to the items with rename started. **Extract
  all** unpacks into a folder named after the archive, or straight into its single
  top folder, so you never get `x/x/`. **Extract here** is also offered. Handles zip,
  tar, tar.gz/tgz, tar.xz/txz, tar.bz2/tbz2 and gz, with progress, pause, cancel and
  undo. Archives that try to write outside their folder ("zip-slip") are blocked.
- **Finder tags:** coloured dots in every view, a Tags section in the right-click menu
  (the 7 colours plus custom tags, applied across the selection), a Tags section in the
  navigation pane (each tag lists every file with it, through Spotlight), and a
  `tag:red` / `tag:"Client X"` search filter. Tags are written through the macOS API,
  so Finder stays in sync.
- **Trash (Recycle Bin):** in the navigation pane with its item count. Columns include
  **Original location** (from Finder's Put Back records) and **Date deleted**, newest
  first. The command bar offers Restore, Restore all, Delete permanently and Empty Trash
  (with confirmation). Double-clicking previews with Quick Look. Restoring recreates
  missing folders and keeps both on a name conflict; items whose origin is unknown ask
  for a folder. macOS requires **Full Disk Access** to list the Trash; the view links to
  the setting.

## Milestone 3 features: search

- **Type in the search box (⌘F)** to search the current folder and all its subfolders.
  Results stream in and the address bar reads "Search results in *folder*". On **This
  Mac** the search covers the whole disk through Spotlight. Esc, Back or clearing the box
  returns to the folder with its old selection.
- **Results** keep every view, sort, group, Quick Look, drag-drop and right-click action.
  Details view adds a sortable **Folder** column. Files with the same name in different
  folders stay distinct, and opening a folder result navigates into it.
- **Names by default. Contents on request:** `content:"gpio_init"`, or *Search file
  contents* in the options menu. Content search uses ripgrep's engine, results show a
  match-count badge, and the preview pane lists the matching lines with the term
  highlighted.
- **Filters,** from the options button next to the search box or typed:
  `kind:image|video|audio|document|code|archive|folder`, `ext:c,h`,
  `size:>10MB|<1KB|empty|small|large|huge`, `modified:today|thisweek|thismonth|thisyear|>2026-01-01`,
  and `*`/`?` wildcards in names. The menu edits the query text, so the two stay in sync.
- **No junk results:** `.gitignore` is respected, and hidden files are skipped unless
  *Hidden items* is on. Spotlight results leave out `/System`, `/Library` and
  `~/Library`. `ignored:yes` includes everything.

## Milestone 2 features

- **Preview pane (⇧⌘P):** syntax-highlighted text and code (first 200 lines, with line
  numbers) for C/H, Rust, Python, JSON, YAML, Markdown, shell, Makefile, Kconfig and
  more, plus Quick Look thumbnails for images (including HEIC and RAW), PDFs, Office and
  iWork files, video, fonts and 3D models. Folders show their item count and size;
  multi-selection shows a summary.
- **Details pane (⌥⇧⌘P):** Spotlight metadata grouped into General, Media (dimensions,
  camera, lens, aperture, exposure, ISO, duration, codecs, bitrate, sample rate),
  Document (pages, title, authors) and Origin (download URL). Image dimensions still
  show on unindexed drives.
- One right-hand pane at a time, as in Windows. The divider is draggable, and the
  pane and its width are remembered. Toggle it from View ▾, the View menu or the
  status bar.
- **Quick Look (Space):** the system panel on the current selection; arrow keys step
  through the files. While you're typing a name to jump to it, Space counts as part of
  the name.
- The pane updates 120 ms after the selection settles and caches recent previews, so
  holding ↓ stays smooth.

### Keyboard

| Action | Key |
|---|---|
| Copy / Cut / Paste | ⌘C / ⌘X / ⌘V |
| Undo / Redo | ⌘Z / ⌘⇧Z |
| Rename | F2 |
| Move to Trash | Forward-delete (fn+⌫), ⌘⌫ |
| Delete permanently | ⇧Del, ⌘⌥⌫ |
| Open | ↩, ⌘↓, double-click |
| Up one level | ⌫, ⌘↑, ⌥↑ |
| Back / Forward | ⌘[ / ⌘], ⌥← / ⌥→ |
| Address bar / Search | ⌘L / ⌘F |
| Refresh | F5, ⌘R |
| New folder | ⇧⌘N |
| Tabs | ⌘T, ⌘W, ⌘⇧T, ⌃⇥ / ⌃⇧⇥ |
| Views | ⌘1 icons, ⌘2 list, ⌘3 details |
| Hidden items | ⇧⌘. |
| Split view / switch pane | ⌘\\ / Tab |
| Copy / move to other pane | F5 / F6 (while split) |
| Properties | ⌘I |

## Architecture

```
crates/
  zen-app      GPUI binary. The only crate that depends on gpui.
  zen-core     Entries, chunked listing, natural sort, group/filter, history, paths   (no unsafe)
  zen-ops      Job engine: copy/move/trash/delete/rename/new, progress, conflicts,
               cancel, undo/redo                                                      (no unsafe)
  zen-watch    FSEvents watcher → debounced per-entry diffs                           (no unsafe)
  zen-search   Query syntax, filters, recursive search (ignore + grep-searcher),
               Spotlight via mdfind                                                   (no unsafe)
  zen-archive  Zip creation, zip/tar/gz/xz/bz2 extraction, slip protection          (no unsafe)
  zen-trash    Trash listing, .DS_Store Put Back reader, restore targets              (no unsafe)
  zen-update   GitHub release check, download, SHA-256 + Ed25519 verify, stage, swap;
               zen-sign tool                                                         (no unsafe)
  zen-preview  Preview classification, bounded text loading, syntect highlighting,
               Details metadata formatting, LRU cache                                 (no unsafe)
  zen-devices  Volume enumeration, plug/unplug events, eject                          (objc2 FFI)
  zen-mac      Trash, icons, open-with, pasteboard, NSMenu, drag-out, Quick Look
               thumbnails + panel, Spotlight metadata                                 (objc2 FFI)
```

`unsafe` exists only in `zen-devices` and `zen-mac`, each block with a `SAFETY` note.
The other crates use `#![forbid(unsafe_code)]`. `unwrap`/`expect` are denied by clippy
outside tests. The UI thread never touches the disk: listing, file operations, folder
sizes, eject and undo all run on background threads and report back over channels.

## Tests & measurements

```bash
cargo test --workspace                                            # 142 tests, incl. 38 end-to-end UI tests
cargo test -p zen-devices -- --ignored                            # attaches a real disk image, ejects it
cargo test --release -p zen-core --test perf -- --ignored --nocapture
cargo test --release -p zen-preview --test perf -- --ignored --nocapture
cargo test --release -p zen-search --test perf -- --ignored --nocapture
cargo test -p zen-search -- --ignored                             # live Spotlight query
cargo clippy --workspace --all-targets -- -D warnings
```

Measured on Apple Silicon with a release build:

| Metric | Target | Measured |
|---|---|---|
| 100k-entry folder, first chunk | < 30 ms | 1.3 ms |
| 100k-entry folder, full listing (+ natural sort) | < 400 ms | 209 ms (289 ms) |
| Text preview, 256 KB C file (read + highlight) | < 30 ms | 12–17 ms |
| Name search, 110k-file tree with .gitignore: first results / done | < 100 ms / < 1.5 s | 5.6 ms / 99 ms |
| Content search, 10k source files | < 2 s | 0.74 s |
| Memory, idle (physical footprint) | < 80 MB | 49–120 MB, of which Zen's own heap is ~18 MB* |
| Memory, 100k-entry folder open | < 150 MB | 82 MB |

\* Most of the footprint is Metal/IOSurface window buffers, which change with window size
and Stage Manager state. The same build measured 72, 75 and 120 MB in three runs.

`ZEN_STATE=/path/state.json` points the app at a separate state file, for testing or
for multiple profiles.

The UI tests (`crates/zen-app/src/ui_tests.rs`) drive the real window headlessly with
simulated keys and mouse events: navigation, history, type-ahead, mouse selection,
rubber-band selection, inline rename, undo, search, live updates, delete confirmation,
drag-to-move, tabs, the address bar, and column reordering.

## Known gaps

- Rubber-band selection works in Details and List views, not yet in Icons view.
- The native right-click menu, drag-out to other apps and the Quick Look panel can't run
  in the headless tests, so they need checking by hand. Quick Look's data source is set
  directly, not through the responder chain, so macOS may log a harmless warning. Set `ZEN_GPUI_MENUS=1` to fall back to the
  GPUI-drawn menu.
- Hovering tag dots doesn't show tag names yet. In the Trash, sorting by Original
  location orders by the trashed name, not the original path.
- Whether Original location appears for things deleted in Finder depends on Finder's
  `.DS_Store` format matching the documented one; the parser is tested against fixtures
  because the test process can't read the real Trash.
- Not done: a Finder Sync extension (needs Developer ID signing), and Developer ID signing
  and notarization themselves.
- Planned for later milestones: batch rename, extra columns, folder tree, settings, network
  drives, and MTP phones.

## License

Apache License 2.0 — see [LICENSE](LICENSE).
