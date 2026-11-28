# Audiobook Multi-tool

A desktop audiobook renamer, metadata editor and M4B converter for **Linux and Windows**,
written in Rust with [Iced](https://iced.rs) 0.13. Media work is done by `ffmpeg` / `ffprobe`; book lookups use
the [audnex.us](https://audnex.us) API.

## Requirements

- Rust (stable)
- `ffmpeg`, `ffprobe` and `curl` (`ffplay`, also part of ffmpeg, for audio preview). The app
  looks for them next to its executable first (or in an `ffmpeg/bin` folder beside it), then on
  `PATH`.
- Linux: an XDG desktop portal for file dialogs
- The UI font (Noto Sans, SIL Open Font License, see `assets/fonts/`) is built into the app

```bash
cargo run --release -- [files or folders…]
```

Set `ABMT_TAB=rename|metadata|merge|convert` to choose the starting tab.

**Wayland note:** winit 0.30 (used by Iced 0.13) only supports file drag-and-drop on X11, so on
Linux the app runs through XWayland when it's available. Set `ABMT_WAYLAND=1` to force native
Wayland; drag-and-drop then won't work, but the add buttons will.

## Windows

The same code builds on Windows. Differences from Linux:

- **Setup:** install Rust from [rustup.rs](https://rustup.rs) (accept the Visual Studio C++ Build
  Tools it offers) and ffmpeg, e.g. `winget install Gyan.FFmpeg`. Windows 10/11 already include
  `curl`. Then `cargo build --release` gives `target\release\audiobook-multi-tool.exe`.
- **Installing:** copy the `.exe` anywhere and make a Start-menu shortcut. To ship it without
  requiring ffmpeg on `PATH`, put `ffmpeg.exe`, `ffprobe.exe` and `ffplay.exe` next to the `.exe`
  (or in an `ffmpeg\bin` folder beside it).
- **No console windows:** release builds are GUI apps, and ffmpeg/ffprobe/ffplay/curl run
  without flashing a console. (Debug builds keep a console for log output.)
- **Icon:** `build.rs` embeds `assets/icon.ico` into the `.exe` (needs the Windows SDK's resource
  compiler, which the Visual Studio Build Tools install; without it the build still works, just
  without the icon).
- **Pause:** Windows can't freeze a playing process cleanly, so pausing stops the preview player
  and resuming restarts it at the same position (a brief gap on resume).
- **File names:** the Rename tab also flags names Windows forbids (`\ : * ? " < > |`, `CON`,
  `NUL`, `COM1`…, a trailing dot or space), compares names without regard to letter case, and
  allows case-only renames such as `book.mp3` → `Book.mp3`.
- **Drag and drop** works natively (the XWayland workaround is Linux-only), as do the file dialogs.

To check the Windows build from Linux without a Windows machine:

```bash
rustup target add x86_64-pc-windows-gnu
```

```bash
cargo check --target x86_64-pc-windows-gnu --all-targets
```

## The file table

All tabs share one file table; its extra columns change with the tab.

- **Add:** the folder and `+` buttons, drag and drop of files or folders, or command-line paths.
  Folders are scanned recursively and sorted naturally ("Part 2" before "Part 10").
- **Select:** click a row; Ctrl-click toggles, Shift-click selects a range, Ctrl+A selects all,
  Esc clears. Clicking the only selected row again deselects it.
- **Every tool works on the selected rows, or on all rows when nothing is selected.**
- `−` / Delete removes the selected rows; the clear button empties the list.
- Click a column header to sort (click again to reverse). List order is the chapter order when merging.
- Drag the dividers between column headers to resize columns; double-click a divider to reset that
  tab's layout. Each tab remembers its own widths for the session.
- The Merge and Convert tabs show each file's current **Bitrate** (sortable).
- The Merge and Convert tabs have a play/pause button at the left of each row. One file plays at a
  time (through `ffplay`, part of ffmpeg); pausing suspends the player, and playback stops if the
  file is removed from the list.
- While a file plays, a transport bar appears just under the table, left of the small buttons: play/pause, elapsed
  time, a position slider (drag and release to seek), the total length and the file name.
  Clicking any other button, tab, field or row stops playback and hides the bar; only the playing
  row's play/pause button and the transport bar itself keep it going.
- Rows have a fixed height. Text too wide for its column is shortened with "…"; hover it to
  see the full text in a tooltip.

## File Rename

- **Replace** mode: Find/Replace with `?` and `*` wildcards, or tick **Regular expression**
  for PCRE-style patterns (via `fancy-regex`: lookahead/lookbehind, backreferences). In
  replacements use `$1`, `${name}` or `\1`.
- **Prefix / Suffix** mode adds text before and after.
- **Scope:** entire filename, name only, or extension only. Matching is case-insensitive unless
  **Case sensitive** is ticked.
- `%n`, `%0n`, `%00n`… insert a counter padded to 1, 2, 3… digits, starting at **Start number**
  and stepping by **Increment** (`%%` is a literal `%`).
- The **New name** column previews every change and flags conflicts. **Rename** asks for
  confirmation; **Undo Rename** reverts the last batch.

## Metadata

- The form shows the target files' values; fields whose values differ between files show
  "(multiple values)". Edited fields get a blue dot, and only edited fields are written.
- **ASIN lookup:** enter an ASIN, pick the Audible region, and click **Search** to fill the form
  from audnex.us. The cover is downloaded too; untick **Embed cover** to skip it, or use **Cover…**
  to choose your own image.
- **Lock** (padlock icon) blocks a field from being modified by edits, lookups and saves.
- **Save Metadata** writes to the target files (with confirmation for more than one file).
  The writes are lossless stream copies.

| Field | Tags written |
|---|---|
| Title | `album` (and `title` when saving to a single file) |
| Subtitle | `subtitle` |
| Authors | `artist`, `album_artist` |
| Narrators | `composer` |
| Series | `series` (+ `series-part` from a lookup) |
| Genres | `genre` |
| Publish Year | `date` |
| ASIN | `asin` |
| Description | `description` (+ `synopsis` in M4B/M4A) |

Covers in MP4/M4B files are also written through `lofty`, never as an ffmpeg picture stream:
on books longer than about 6.6 hours that stream's duration overflows and corrupts the chapter
track (late chapters wrap around to the start). This applies to metadata and chapter saves,
Convert and Merge.

ffmpeg can't store custom keys such as `asin`, `series` or `subtitle` in MP4/M4B files, so the
app writes those as iTunes freeform atoms (`----:com.apple.iTunes:ASIN`, the convention Mp3tag
and Audiobookshelf use) through the `lofty` crate, and keeps them when ffmpeg rewrites the file.

## Edit Chapters

Edits the chapters of one file at a time (pick it from **File:**; it follows your selection on
the other tabs). The table above lists the chapters, and their **Title** and **Duration** cells can
be edited in place.

- **Rename titles** with the same rule panel as File Rename (wildcards or PCRE regex, case
  sensitivity, `%n` numbering). The **New title** column previews it; **Apply Rule** updates the
  titles (selected chapters only, if any are selected) and then clears the rule.
- **Durations** accept `h:mm:ss.ms`, `m:ss` or seconds and are applied when you press Enter (or
  click elsewhere). Changing one shifts the chapters after it, and it is capped so the last chapter
  never runs past the end of the file.
- **Messy chapter lists are repaired on load:** chapters are put in time order, overlaps trimmed,
  zero-length and duplicate chapters removed, and anything past the end of the audio dropped or
  trimmed. The status line says what was fixed; save to keep it. Saving always writes a clean,
  ordered list.
- **No chapters?** `+` adds one covering the whole file; set its duration, then `+` again fills the
  remaining time. When there is no unassigned time, `+` splits the selected (or last) chapter in
  half. `−` removes the selected chapters (their time joins the neighbouring chapter), and the
  clear button removes them all. **Split every N min** replaces the chapters with equal parts.
- Each chapter row has a play/pause button that plays just that chapter (as currently edited),
  stopping at its end. The transport bar's slider spans the chapter; the click rule works as on the
  Merge and Convert tabs.
- Nothing is written until **Save Chapters**; **Revert** reloads them from the file. Saving is a
  lossless stream copy that keeps all other tags and the cover.
- Chapters can be stored in M4B/M4A/MP4, MP3, Ogg/Opus and MKA files. FLAC and WAV can't hold
  them through ffmpeg; convert those to M4B first.

## Merge to Chapterized M4B

Joins the target files in list order into one AAC `.m4b` with one chapter per file. Use the up
and down arrows to reorder the selected rows. Edit chapter titles directly in the table, or
generate them from title tags, filenames or "Chapter N". Book details can be filled by ASIN
lookup. You can also set the bitrate, channels and sample rate, and the cover (taken from the
files, an image, or none). A progress bar and Cancel are shown while it runs.

## Convert to M4B

Converts each target file to its own `.m4b`, keeping tags, chapters and (optionally) cover art.
Output goes next to the sources or into a chosen folder, and existing files are skipped unless
**Overwrite** is ticked. Runs 1–8 jobs in parallel. Each output is written to a temp file and
moved into place only on success.

## Icon

`assets/icon.png` (256 px) and `assets/icon-512.png` are the app icon; `icon.png` is compiled into
the binary as the window icon, so rebuild after changing it. They are the source files now (edited
by hand). `assets/icon.svg` and `assets/make_icons.py` produced the earlier version of the design
and are kept only for reference; regenerating from them would overwrite the current PNGs.

### App-menu launcher

The launcher is installed per user, not as part of the build:

- `~/.local/share/applications/AudiobookMultiTool.desktop`: runs `target/release/audiobook-multi-tool`,
  accepts dropped files and folders (`%F`), and sets `StartupWMClass=AudiobookMultiTool` to match the
  window's application ID.
- `~/.local/share/icons/hicolor/<size>/apps/AudiobookMultiTool.png`: the icon at 16–512 px
  (256 and 512 copied from `assets/`, the smaller sizes scaled down from `icon-512.png`). There is no
  scalable SVG installed: KDE prefers one over PNGs, and the SVG is the older design.

The ID has no dashes on purpose. When KDE can't find an icon name like `audiobook-tool`, it falls
back to shorter names (`audiobook`) within each theme, and Breeze ships an `audiobook` file-type
icon that would be shown instead.

After moving the project or changing the icon, update those files and refresh KDE's cache:

```bash
for sz in 16 22 24 32 48 64 128 256 512; do d=~/.local/share/icons/hicolor/${sz}x${sz}/apps; mkdir -p $d; magick assets/icon-512.png -filter Lanczos -resize ${sz}x${sz} $d/AudiobookMultiTool.png; done
```

```bash
kbuildsycoca6 --noincremental
```

To remove the launcher, delete them.

## Tests

```bash
cargo test                      # unit tests
cargo test -- --include-ignored # also ffmpeg round-trips and a live audnex.us lookup
```
