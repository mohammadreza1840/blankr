# How the code is organised

Two small programs share their libraries. Each system's own interface toolkit draws the windows, so there is no bundled browser and no UI framework.

```
crates/
  core       Rules with no platform code: tabs and sessions, saving, file naming,
             file types, syntax highlighting, Markdown, zoom, colours, utility logic
  store      The panel's data: notes, clipboard history, settings, privacy rules (SQLite)
  ui         Small helpers over AppKit (macOS) and Win32 (Windows); which product is running
  monitor    The System Monitor: reading the computer, history, and the page's layout
  recorder   The Recorder: screen and sound capture, encoding, files     src/mac.rs, src/win, src/audio
  editor     The text editor                      src/mac, src/win
  panel      The menu bar / tray panel, a library src/mac, src/win
  panel-app  blankr.'s own panel program: a few lines that run the library
```

| Program | macOS | Windows |
|---|---|---|
| Editor | `blankr.app` | `blankr.exe` |
| Panel | `blankr. panel.app`, inside `blankr.app/Contents/Library/LoginItems` | `blankrPanel.exe`, beside the editor |

## Two products

The [buddi](https://github.com/sabiqsabry/buddi) repository builds `crates/panel` at a pinned commit and ships it as an app of its own. `ui/src/product.rs` is the whole difference: name, app id, data folder, default shortcuts and whether there is an editor. Shared code asks `product()` rather than naming one. See [CLAUDE.md](../CLAUDE.md) for how changes reach both.

## Why two programs

The panel runs all the time, so it holds only what it needs. It uses little memory and no processor time while idle, and quitting the editor does not stop it. The programs talk through short system messages (distributed notifications on macOS, `WM_COPYDATA` on Windows) and share one preferences store.

## What draws what

| | macOS | Windows |
|---|---|---|
| Text editing | `NSTextView` | Rich Edit |
| Markdown preview | `WKWebView`, created only while visible | WebView2, created only while visible |
| Custom surfaces | AppKit drawing | Direct2D and DirectWrite |
| Glass | `NSGlassEffectView`, or `NSVisualEffectView` before macOS 26 | DWM system backdrop |
| Keep Awake | Power assertions | Power requests |
| Screen capture | ScreenCaptureKit | Windows Graphics Capture, scaled with Direct2D |
| Video encoding | AVAssetWriter (hardware H.264) | Media Foundation sink writer (hardware H.264 where present) |
| Microphone capture | AVCaptureSession | WASAPI, shared mode |
| Sound encoding | AVAudioFile (AAC) | Media Foundation sink writer (AAC) |
| Leaving the panel out of videos | The capture filter excludes the panel's process | `SetWindowDisplayAffinity` on its windows |
| Cleaning Mode | Event tap | Low-level keyboard and mouse hooks |

Behaviour lives in `core` and `store` where it can be tested; the platform folders translate it into native controls. The two panel folders have matching file names, so a change to one shows where the other needs it.

## Appearance

Two settings, shared by editor and panel and announced from whichever changes them: the theme (System, Light or Dark) and how much shows through. `core/src/theme.rs` holds both, with the one tint strength used over the whole window.

The system draws the blur itself (`ui/src/mac/glass.rs`, `ui/src/win/glass.rs`), so glass costs these programs nothing while nothing moves, and a solid window has no glass at all. Everything above the material is drawn without a fill of its own, so the glass looks the same everywhere.

## System Monitor

`monitor` reads the computer only when the panel asks, which it does every two seconds while the tab is on screen and never otherwise. Slow-changing values are read less often. The library also decides where every gauge, chart and line of text goes (`scene.rs`); each platform only paints those shapes, so both show the same page.

## Recorder

`recorder` is self-contained: it knows nothing about the panel. `lib.rs` holds what both systems share (sizes, file names, timing, safe delivery of files), `session.rs` the state a panel shows, and `text.rs` the wording. The panel adds only the tab, the area picker and the recording indicator.

A recording is written to **Recordings in progress** in the app's data folder in a form that stays readable if the program dies (a fragmented QuickTime file on macOS, a fragmented MP4 on Windows). When it ends, the pictures are copied, without encoding them again, into an ordinary MP4 that is moved to the Desktop under a name that doesn't exist yet. Only then is the unfinished file removed. Leftovers are saved at the next start. Nothing is held while nothing records: no stream, no encoder and no thread.

Sound (`audio.rs`) takes a simpler road. Each system's code hands over 16-bit, one-channel, 48 kHz samples, which shared code writes to a WAV file as they arrive: a WAV cut off by a crash only needs its header corrected. When the recording ends, the system's encoder makes an M4A from it, and the WAV is removed only after the M4A's length shows that all of it is there. The same code keeps the level bars the panel draws, which it reads only while they are on screen.

## Adding a utility to the "Other" tab

1. In `crates/core/src/tools/mod.rs`, add an `Id` and describe it: name, summary and any options. The tab builds its card from this.
2. Implement the `Tool` trait (`is_on`, `start`, `stop`) in `crates/panel/src/mac/tools/` and `crates/panel/src/win/tools/`.
3. Add it to `all()` in each `tools/mod.rs`.

A tool holds nothing until it is switched on, and the app calls `stop` when it quits.

## Safety rules for Cleaning Mode

Keep all of these when changing it: a time limit that always applies; a keyboard way out; ending on screen lock, sleep and quit; input handlers that die with the process; and a watchdog that exits the process if it stops responding.

## Testing

Builds with the `test-hooks` feature read `BLANKR_TEST_DIR` (and on macOS a separate bundle id), keep all data there, open without taking focus, and never block real input. Release builds contain none of this. `scripts/test-windows.ps1` drives the Windows app this way, including real recordings of a build machine's screen into a test folder; `cargo run -p blankr-recorder --example record` records on either system without the panel.

When testing the recorder on your own Mac, set `CFFIXED_USER_HOME` to a scratch folder and `BLANKR_TEST_DESKTOP_ONLY=1`, which records only the wallpaper and Dock. Test builds make a tone instead of opening the microphone; `BLANKR_TEST_MICROPHONE=denied` shows a refusal.

## Dependencies

Apple bindings (`objc2`), Microsoft bindings (`windows`, `webview2-com`), `rusqlite` (macOS uses the system SQLite; Windows builds it in), `serde` / `serde_json`, `pulldown-cmark` and `regex-lite`. Think twice before adding another.
