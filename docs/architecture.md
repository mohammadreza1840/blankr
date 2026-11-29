# How the code is organised

Two small programs share their libraries. Each system's own interface toolkit draws the windows, so there is no bundled browser and no UI framework.

```
crates/
  core       Rules with no platform code: tabs and sessions, saving, file naming,
             file types, syntax highlighting, Markdown, zoom, colours, utility logic
  store      The panel's data: notes, clipboard history, settings, privacy rules (SQLite)
  ui         Small helpers over AppKit (macOS) and Win32 (Windows); which product is running
  monitor    The System Monitor: reading the computer, history, and the page's layout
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
| Cleaning Mode | Event tap | Low-level keyboard and mouse hooks |

Behaviour lives in `core` and `store` where it can be tested; the platform folders translate it into native controls. The two panel folders have matching file names, so a change to one shows where the other needs it.

## Appearance

Two settings, shared by editor and panel and announced from whichever changes them: the theme (System, Light or Dark) and how much shows through. `core/src/theme.rs` holds both, with the one tint strength used over the whole window.

The system draws the blur itself (`ui/src/mac/glass.rs`, `ui/src/win/glass.rs`), so glass costs these programs nothing while nothing moves, and a solid window has no glass at all. Everything above the material is drawn without a fill of its own, so the glass looks the same everywhere.

## System Monitor

`monitor` reads the computer only when the panel asks, which it does every two seconds while the tab is on screen and never otherwise. Slow-changing values are read less often. The library also decides where every gauge, chart and line of text goes (`scene.rs`); each platform only paints those shapes, so both show the same page.

## Adding a utility to the "Other" tab

1. In `crates/core/src/tools/mod.rs`, add an `Id` and describe it: name, summary and any options. The tab builds its card from this.
2. Implement the `Tool` trait (`is_on`, `start`, `stop`) in `crates/panel/src/mac/tools/` and `crates/panel/src/win/tools/`.
3. Add it to `all()` in each `tools/mod.rs`.

A tool holds nothing until it is switched on, and the app calls `stop` when it quits.

## Safety rules for Cleaning Mode

Keep all of these when changing it: a time limit that always applies; a keyboard way out; ending on screen lock, sleep and quit; input handlers that die with the process; and a watchdog that exits the process if it stops responding.

## Testing

Builds with the `test-hooks` feature read `BLANKR_TEST_DIR` (and on macOS a separate bundle id), keep all data there, open without taking focus, and never block real input. Release builds contain none of this. `scripts/test-windows.ps1` drives the Windows app this way.

## Dependencies

Apple bindings (`objc2`), Microsoft bindings (`windows`, `webview2-com`), `rusqlite` (macOS uses the system SQLite; Windows builds it in), `serde` / `serde_json`, `pulldown-cmark` and `regex-lite`. Think twice before adding another.
