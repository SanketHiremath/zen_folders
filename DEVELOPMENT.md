# Developing Zen Folders

Zen Folders is written in Rust on [GPUI](https://gpui.rs), Zed's GPU-accelerated UI framework.

## Requirements

- macOS 13+ on Apple Silicon
- A Rust toolchain (`rustup`)
- Xcode Command Line Tools. Full Xcode isn't needed: GPUI's Metal shaders are compiled at
  runtime (`runtime_shaders` feature).

## Build and run

```bash
cargo run -p zen-app --release            # run directly
scripts/bundle.sh release                 # build "target/release/Zen Folders.app"
open "target/release/Zen Folders.app"
```

`ZEN_STATE=/path/state.json` points the app at a separate state file, for testing or for
multiple profiles.

## Packaging

| Task | Command |
|---|---|
| Regenerate the app icon from `crates/zen-app/assets/appicon/AppIcon.svg` | `scripts/make-icon.sh` |
| Build the styled installer `target/dist/ZenFolders-<version>.dmg` (+ `.sha256`) | `DMGBUILD=/path/to/dmgbuild scripts/make-dmg.sh` |
| Build, checksum and sign a release (see *Updates*) | `scripts/release.sh` |

`make-dmg.sh` uses [dmgbuild](https://pypi.org/project/dmgbuild/) to lay out the installer
window. Install it once, for example
`python3 -m venv ~/.venvs/dmgbuild && ~/.venvs/dmgbuild/bin/pip install dmgbuild`. The version
comes from `[workspace.package]` in `Cargo.toml` and is written into the bundle's `Info.plist`,
the About box and the installer background.

The app is ad-hoc signed, not notarized with an Apple Developer ID.

## Updates

Zen Folders checks the latest GitHub release of `SanketHiremath/zen_folders` at launch and
daily, and announces newer versions with a **Download** link. A release only needs a
`v<version>` tag; attaching `ZenFolders-<version>.dmg` is recommended.

In-app installation is optional and needs a signing key:

1. `cargo run -p zen-update --bin zen-sign -- keygen` writes the private key to
   `~/.config/zen/update-signing.key` (keep it secret and back it up) and the public key to
   `packaging/update-public-key.txt` (commit this).
2. Bump `version` in `Cargo.toml` and run `scripts/release.sh`.
3. Attach the three files it lists (`.dmg`, `.dmg.sha256`, `.dmg.sig`) to a GitHub release
   tagged `v<version>`.

Each download must pass a SHA-256 check and an Ed25519 signature check against the embedded
public key before it's installed. The swap keeps a backup and rolls back on failure.
`ZEN_UPDATE_REPO=owner/repo` changes the repository, and `ZEN_UPDATE_REPO=""` turns checks off.

## Architecture

```
crates/
  zen-app      GPUI application (the only crate that depends on gpui)
  zen-core     Entries, chunked listing, natural sort, group/filter, history, paths, tags
  zen-ops      File-operation jobs: copy/move/trash/delete/rename/new/compress/extract,
               progress, conflicts, cancel, undo/redo
  zen-watch    FSEvents watcher with debounced per-entry diffs
  zen-search   Query syntax, filters, recursive search (ignore + grep-searcher), Spotlight
  zen-archive  Zip creation; zip/tar/gz/xz/bz2 extraction with path-traversal protection
  zen-trash    Trash listing, .DS_Store Put Back reader, restore targets
  zen-update   GitHub release check, download, SHA-256 + Ed25519 verify, stage, swap; zen-sign
  zen-preview  Preview classification, bounded text loading, syntax highlighting, metadata
  zen-devices  Volume enumeration, plug/unplug events, eject             (objc2 FFI)
  zen-mac      AppKit glue: Trash, icons, menus, drag-out, Quick Look, tags, Services,
               Share, titlebar                                         (objc2 FFI)
```

- `unsafe` code exists only in `zen-devices` and `zen-mac`, each block with a `SAFETY` note.
  All other crates use `#![forbid(unsafe_code)]`.
- `unwrap`/`expect` are denied by clippy outside tests.
- The UI thread never touches the disk: listing, file operations, folder sizes, eject and
  undo run on background threads and report back over channels.

## Translations

User-facing text goes through `tr`, `trf` or `trn` in `zen_core::i18n`, with the English text as
the key. Add each new string to `crates/zen-core/src/i18n.txt` as
`English|中文|日本語|Deutsch`. A test fails if a key used in the code is missing from the catalog
or a translation's placeholders don't match.

## What's new

`notes()` in `crates/zen-app/src/whats_new.rs` lists the changes shown once after an update
(and under **Zen Folders ▸ What's New…**). Rewrite it for each release, and add the new strings to
`i18n.txt`. Existing installs see it once per version; fresh installs don't.

## Tests

```bash
cargo test --workspace                                       # unit, integration and UI tests
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p zen-devices -- --ignored                       # attaches a real disk image and ejects it
cargo test -p zen-search -- --ignored                        # live Spotlight query
cargo test --release -p zen-core --test perf -- --ignored --nocapture
cargo test --release -p zen-preview --test perf -- --ignored --nocapture
cargo test --release -p zen-search --test perf -- --ignored --nocapture
```

The UI tests (`crates/zen-app/src/ui_tests.rs`) drive the real window headlessly with
simulated keyboard and mouse input. Native macOS pieces (the context menu, Quick Look panel,
share sheet, Services and drag-out) can't run headlessly and are checked by hand.

### Performance (release build, Apple Silicon)

| Measurement | Result |
|---|---|
| 100k-entry folder: first rows / full listing | 1.3 ms / 209 ms |
| Text preview of a 256 KB source file | 12–17 ms |
| Name search over 110k files: first results / done | 5.6 ms / 99 ms |
| Content search over 10k source files | 0.74 s |

## Known limitations

- Box (rubber-band) selection works in Details and List views, not yet in Icons view.
- Thumbnails appear in the Icons views only, not in Details or List.
- Hovering tag dots doesn't show tag names yet.
- No Finder Sync extension (needs Developer ID signing).
