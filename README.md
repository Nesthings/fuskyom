# FUSKYOM — ("fuck streaming keep your own music") 
## cmus-like terminal music player with cover art support 

[![CI](https://github.com/Nesthings/fuskyom/actions/workflows/ci.yml/badge.svg)](https://github.com/Nesthings/fuskyom/actions/workflows/ci.yml)
[![Release](https://github.com/Nesthings/fuskyom/actions/workflows/release.yml/badge.svg)](https://github.com/Nesthings/fuskyom/actions/workflows/release.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)

A terminal music player inspired by [cmus](https://cmus.github.io/), written
in Rust, that uses [chafa](https://hpjansson.org/chafa/) to draw the album
cover directly in the terminal with colored Unicode/ANSI blocks.

## Visualize album covers embedded in your music

  <img width="1366" height="768" alt="Screenshot_2026-07-08_09-56-31" src="https://github.com/user-attachments/assets/35d0e045-799e-4ac3-8bfa-c1a902100787" />
  <img width="1365" height="692" alt="Screenshot_2026-07-08_09-53-17" src="https://github.com/user-attachments/assets/a58bfec0-a7db-4782-a9f2-a2af8a1468ed" />
  <img width="1365" height="692" alt="Screenshot_2026-07-08_09-54-56" src="https://github.com/user-attachments/assets/0a9b5a41-3067-4db5-9fb8-d4689114fe29" />
  <img width="1365" height="692" alt="Screenshot_2026-07-08_09-55-18" src="https://github.com/user-attachments/assets/344c4b99-516d-45f3-b092-2262f7de3b4f" />


## Explore your library

  <img width="1270" height="767" alt="Screenshot_2026-07-08_13-04-48" src="https://github.com/user-attachments/assets/c0bc342b-1f68-45a0-aea0-a895cd40df18" />
  <img width="956" height="530" alt="Screenshot_2026-07-08_09-59-17" src="https://github.com/user-attachments/assets/a44986b5-f346-43e1-8743-1da3c716539b" />

  
## Type to search feature

<img width="937" height="519" alt="image" src="https://github.com/user-attachments/assets/cbe284b1-ed8f-47f3-a405-ef47d1d203ca" />

## What's new

- **CRT mode (`fuskyom --crt`)** — a built-in retro front-end (own window,
  no terminal needed) with 9 CRT presets, curvature, scanlines, phosphor
  bloom/persistence, chromatic aberration, noise, flicker and vignette.
  See [CRT mode](#crt-mode---crt) below.
- **CRT styles** — IBM 3278, Apple II, Commodore 64, IBM 5151, Macintosh,
  DEC VT100, Trinitron, Futuristic and Off, plus a live curvature slider.
  Everything is adjustable from the floating **CRT** panel (and via
  `--style` / `--curvature`).
- **Fullscreen** — `F11` (or the panel button, or `--fullscreen`) toggles
  borderless fullscreen in CRT mode.
- **English by default, Spanish optional** — every screen and the CRT panel
  are in English; switch to Español live from `9 → Options → Language`.
- **Clearer Settings** — a fixed hint line in (`9`) explains navigation:
  `Tab / ← →` change module, `↑ ↓` select, `Enter` apply/toggle, `a/d`
  add/remove folder. Temporary status messages (theme applied, volume, …)
  now disappear after 4 s.
- **`/` to search** — the footer now says `/ to search` so the filter is easy
  to discover; typing filters entries live, `Enter` plays the result.
- **No more console window on Windows (CRT)** — `fuskyom-crt.exe` is a GUI
  subsystem binary in release; launch it directly (or via a shortcut) and
  only the CRT window opens. `fuskyom.exe --crt` detaches and lets you close
  PowerShell.
- **Windows reliability fixes** — full repaint on view switch/resize and `F5`
  forces a redraw in the terminal UI; the CRT front-end uses ConPTY with
  proper child handles (fixes a black screen), and falls back to DejaVu glyphs
  for emoji icons (folders/tracks show as ▣ / ♪ instead of disappearing).
- **Complete Windows support** — see the install instructions below.
- **Songs randomizer** — switch between album, global or disabled randomization.
- **Settings menu** (`9`) — default music directories, 7 color themes
  (Default, Dracula, Gruvbox, Nord, Neon, Catppuccin, Tokyo Night), the wave
  visualizer, and the language.
- **Multiple default music directories** — configure one or more folders once
  from Settings; fuskyom launches straight into your library from then on.
  Without a path it uses your default system music folder.
- **The browser remembers where you were** — going up/down between
  directories, or hopping over to Now Playing/Settings and back, no longer
  resets you to the top of the list.
- **Wider format support** — WAV, AIFF/AIF joined MP3/FLAC/OGG.
- **Wave visualizer** — toggle on/off from Settings, switch between Bar Chart,
  Sparkline and Oscilloscope, matching the active color theme.

<img width="1270" height="757" alt="image" src="https://github.com/user-attachments/assets/5d808e0e-67f2-442a-99ac-3b0417496531" />

<img width="1270" height="757" alt="image" src="https://github.com/user-attachments/assets/6c2da340-a877-4f65-a5a7-36f0107df653" />

<img width="1270" height="757" alt="image" src="https://github.com/user-attachments/assets/52fb33c7-7023-43d5-9eb8-1defc6b34d79" />

## Architecture

Just like cmus, audio playback runs on its **own thread**, completely
separate from the UI thread (`src/player.rs`). They communicate over channels
(`std::sync::mpsc`), never through shared memory directly — so audio never
glitches because of a slow render (rendering with chafa can take a few
milliseconds).

- `src/player.rs` — audio thread: opens the device with `rodio`, decodes
  with `symphonia`/`claxon`/`lewton` depending on the format, exposes
  Play/Pause/Stop/Seek/Volume through commands.
- `src/library.rs` — directory browser (only folders and audio files, like
  cmus's browser).
- `src/art.rs` — extracts the embedded cover art from the file with `lofty`,
  pipes it to `chafa` as a subprocess via stdin, and caches the result (ANSI
  → ratatui `Text` via `ansi-to-tui`) so chafa isn't re-invoked on every
  frame.
- `src/app.rs` — application state and key handling.
- `src/ui.rs` — draws all views with `ratatui`.
- `src/i18n.rs` — tiny English/Spanish localization layer (`language.txt`).
- `crates/fuskyom-crt/` — optional CRT front-end: `portable-pty` + `vt100` +
  `fontdue` + `eframe`, CPU post-processing (`render.rs`) and diagnostics
  (`%TEMP%\\fuskyom-crt.log`).

## Requirements

### Linux (any distro)

1. **Install Rust via rustup** — this step is the same regardless of distro,
   and it's the recommended way on all of them, not just Ubuntu:
   ```bash
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   source "$HOME/.cargo/env"
   ```
2. **Verify it's actually the rustup toolchain being picked up**, not a
   leftover system one:
   ```bash
   which cargo   # must print something under $HOME/.cargo/bin, not /usr/bin
   cargo --version
   ```
   On Ubuntu/Debian-based distros specifically, `apt`'s `rustc`/`cargo`
   packages ship an old toolchain (`1.75`) that's too old for some
   dependencies here (`~1.85+` needed) and can shadow rustup's. If `which
   cargo` still points at `/usr/bin/cargo`, remove the distro package so
   there's no ambiguity:
   ```bash
   sudo apt remove --purge cargo rustc
   hash -r
   which cargo
   ```
   Arch and Fedora's `rustc`/`cargo` packages track upstream releases
   closely enough that this usually isn't an issue, but the check above is
   still worth running once.
3. **Install chafa and the ALSA dev headers** (chafa renders the album art
   at runtime; the ALSA headers are needed at build time to compile the
   audio backend):

   | Distro                  | Command                                              |
   |--------------------------|------------------------------------------------------|
   | Debian / Ubuntu / Pop!_OS | `sudo apt install chafa libasound2-dev pkg-config`   |
   | Arch / Manjaro           | `sudo pacman -S chafa alsa-lib pkgconf`               |
   | Fedora                  | `sudo dnf install chafa alsa-lib-devel pkgconf-pkg-config` |

### macOS

1. **Install Rust via rustup**:
   ```bash
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   source "$HOME/.cargo/env"
   ```
2. **Install chafa and Xcode command line tools** (the latter provides the
   linker/build tools cargo needs) via [Homebrew](https://brew.sh):
   ```bash
   xcode-select --install
   brew install chafa
   ```

### Windows

**Install Rust:**
```powershell
winget install Rustlang.Rustup
```
(or download rustup-init.exe from https://rustup.rs)

**Install chafa:**
```powershell
winget install hpjansson.Chafa
```
alternative: scoop install chafa

**C++ compilation tools (required by Rust linker in Windows)**
```powershell
winget install Microsoft.VisualStudio.2022.BuildTools
```
**during the instalaton, mark the following workload: "Desktop development with C++"**

## Compile and run

```powershell
git clone https://github.com/Nesthings/fuskyom.git
cd fuskyom
cargo build --release --workspace
.\target\release\fuskyom.exe "C:\Users\YourUser\Music"
# optional: CRT window (no console needed if you run fuskyom-crt.exe directly)
.\target\release\fuskyom.exe --crt "C:\Users\YourUser\Music"
```
**Recomended terminal: Windows Terminal (comes as default in Windows 11, or you can download through Microsoft Store)**
cmd.exe classic and old PowerShell not always renderice correctly Unicode/colors.

## CRT mode (`--crt`)

`fuskyom --crt` opens fuskyom in its own window with a CRT front-end inspired
by cool-retro-term: curved screen, scanlines, phosphor bloom and persistence,
chromatic aberration, noise, flicker and vignette. It is original MIT code
(no Qt, no code from cool-retro-term).

![CRT mode — Now Playing](docs/crt/crt-now-playing.jpg)

![CRT styles: IBM 3278, Apple II, Commodore 64, IBM 5151, Macintosh, DEC VT100, Trinitron, Futuristic](docs/crt/crt-styles.jpg)

- **Build**: `cargo build --release --workspace` produces `fuskyom` and
  `fuskyom-crt` in `target/release/`. `--crt` looks for `fuskyom-crt` next to
  its own executable (works for `cargo run`/`cargo build` output; install both
  together otherwise).
- **Styles**: choose from the floating **CRT** panel's *Style* dropdown —
  IBM 3278 (amber), Apple II (green), Commodore 64, IBM 5151, Macintosh,
  DEC VT100, Trinitron (color), Futuristic, or Off. The *curvature* slider
  lives in the same panel. Both persist in `crt_style.txt` and
  `crt_curvature.txt` inside your fuskyom config directory. They are **not**
  duplicated in `9 → Options` — only the CRT panel changes them.
- **Other CRT sliders**: scanlines, bloom, chroma, noise, flicker, vignette,
  phosphor persistence, tint strength and brightness, plus phosphor presets
  (amber / green / white / color) and font size. CLI equivalents:
  `--style "Apple II"`, `--curvature 0.08`, `--phosphor green`, `--no-crt`.
- **Panel shortcuts**: `F10` shows/hides the CRT panel (if you close it with
  the X, a small `CRT (F10)` button stays at the top left); `F11` (or the
  panel button, or `--fullscreen`) toggles borderless fullscreen.
- **Keyboard**: text, Enter, Backspace, Tab, Esc, arrows, Home/End,
  PgUp/PgDn, Ins/Del, F1–F12 and Ctrl+letter are forwarded to fuskyom.
  Mouse, paste, IME and terminal selection/copy are not implemented yet.
- **Language**: the panel follows fuskyom's language setting (English by
  default; switch to Español from `9 → Options → Language`).
- **Headless screenshot**: `fuskyom-crt --headless --out shot.png --cols 112
  --rows 34 --wait 2 --keys "\r" --bin ./target/release/fuskyom -- "music/dir"`
  renders one frame without opening a window (great for CI/tests).
- **Windows**: the child is spawned in a ConPTY with proper standard handles;
  `fuskyom-crt.exe` is built as a GUI-subsystem binary in release, so you can
  run it directly (shortcut or double-click) with **no console window** — it
  finds `fuskyom.exe` next to it and uses the folders saved in Settings when
  no path is passed. `fuskyom.exe --crt` also detaches and lets you close the
  console. If anything goes wrong, a diagnostic window appears and details
  are written to `%TEMP%\fuskyom-crt.log` and `%TEMP%\fuskyom-stderr.log`.
- **Performance**: the CRT post-process currently runs on the CPU
  (multithreaded): ~35–40 ms/frame at 671×693 on the development machine.
  A future step is moving it to a WGSL/wgpu shader with a GPU glyph atlas.
- **License**: MIT, same as fuskyom.

![Settings in CRT mode](docs/crt/crt-settings.jpg)

## Install on Linux without compiling (latest Release binary)

Every time a `vX.Y.Z` tag is published, GitHub Actions builds ready-to-run
binaries for Linux, macOS and Windows (both `fuskyom` and the CRT front-end
`fuskyom-crt`) and uploads them to the repo's **Releases** section.

```bash
# Linux x86_64
curl -L -o fuskyom.tar.gz \
  https://github.com/Nesthings/fuskyom/releases/latest/download/fuskyom-linux-x86_64.tar.gz
tar xzf fuskyom.tar.gz
sudo apt install chafa   # runtime dependency, not bundled in
./fuskyom-linux-x86_64/fuskyom [Your music path]
```

## Build from source

```bash
cargo build --release --workspace
./target/release/fuskyom [Your music path]        # terminal UI
./target/release/fuskyom --crt [Your music path]  # CRT window
# or with no argument: it tries your default music folder, falling back to $HOME
```

`--workspace` also builds the CRT front-end (`crates/fuskyom-crt`). On a
minimal Linux install the GUI front-end may need `libxkbcommon-dev` and
`libgl1-mesa-dev` (or your distro's equivalents) at build time.

Supported formats: **MP3, FLAC, OGG/Vorbis, WAV, AIFF/AIF, AAC/ALAC** (via
Symphonia).

## Keybindings (Browser)

| Key               | Action                                       |
|-------------------|-----------------------------------------------|
| `j` / `↓`         | move selection down                           |
| `k` / `↑`         | move selection up                             |
| `/`               | manual search tool                            |
| `Enter`           | enter folder / play file                      |
| `Backspace`/`h`   | go up a directory (Browser view)              |
| `/`               | open/close filter-by-name search box          |
| `q`               | quit fuskyom                                  |

## Keybindings (player)

| Key               | Action                                       |
|-------------------|-----------------------------------------------|
| `Space`           | pause / resume                                |
| `s`               | stop                                          |
| `n`               | next track in queue                           |
| `p`               | previous track                                |
| `d`               | toggle between randomizer options             |
| `+` / `-`         | volume up / down                              |
| `,` / `.`         | seek back / forward 5s                        |
| `r`               | toggle repeat queue                           |
| `/`               | open/close filter-by-name search box          |
| `1` / `2` / `Tab` | Browser / Now Playing / toggle between views  |
| `q`               | quit fuskyom                                  |

Pressing `/` opens a search box above the file list; typing filters entries
by name live, `↑`/`↓` still move between matches, `Enter` plays the
highlighted result and closes the box, and pressing `/` again (or `Esc`)
closes it and restores the full list — so typed characters never leak into
playback commands while you're filtering.

When you play a file, `fuskyom` builds the queue from every audio file in
that same folder starting at the track you picked — just like cmus, so
`n`/`p` walk through the whole album.


## Keybindings (settings menu)

Settings shows a permanent hint line:
`Tab / ← →: change module · ↑ ↓: select · Enter: apply or toggle · a/d: add/remove folder`.

| Key                    | Action                                            |
|------------------------|---------------------------------------------------|
| `Tab` / `←` / `→`      | switch module (Directories / Themes / Options)    |
| `j` / `↓`, `k` / `↑`   | move selection in the focused module              |
| `Enter`                | apply theme, toggle visualizer, cycle CRT style, bump CRT curvature, toggle Language |
| `a`                    | add a music directory (Directories)               |
| `d` / `Delete`         | remove selected directory (Directories)           |
| `r`                    | reload configuration and rescan                   |
| `1` / `2` / `9`        | Browser / Now Playing / back to Browser           |
| `q`                    | quit fuskyom                                      |

Status messages such as "Theme applied and saved" fade back to the default
footer (which includes `/ to search`) after 4 seconds.


## Publishing a new Release

The `.github/workflows/release.yml` workflow only triggers on tags shaped
like `vX.Y.Z`:

```bash
git tag v0.1.0
git push origin v0.1.0
```

That kicks off the GitHub Actions build for Linux and macOS, packages each
binary together with the README and LICENSE, and publishes them
automatically to the repo's **Releases** section (with release notes
generated from the commit history).

## Development

On every `push`/pull request to `main`, `.github/workflows/ci.yml` runs
formatting (`cargo fmt --check`), lints (`cargo clippy -D warnings`), build,
and tests — so any PR that breaks something gets caught before merging.

```bash
cargo fmt              # format
cargo clippy            # check lints locally before pushing
cargo check             # fast compile check, no final binary
```

## Notes on chafa

If a file has no embedded cover art, the "Now Playing" view says so instead
of showing art. If `chafa` isn't installed, that's also reported right there
instead of failing silently.

The art size is recalculated (and chafa re-invoked) if you resize the
terminal; the result is cached per (track, width, height) so it isn't
re-rendered on every UI frame.
