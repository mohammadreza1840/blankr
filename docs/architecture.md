# How the code is organised

Two small programs share three libraries. Each system's own interface toolkit draws the windows, so there is no bundled browser and no UI framework.

```
crates/
  core     Rules with no platform code: tabs and sessions, saving, file naming,
           file types, syntax highlighting, Markdown, zoom, colours, utility logic
  store    The panel's data: notes, clipboard history, settings, privacy rules (SQLite)
  ui       Small helpers over AppKit (macOS) and Win32 (Windows)
  editor   The app itself                        src/mac, src/win
  panel    Menu bar / system tray helper         src/mac, src/win
```

| Program | macOS | Windows |
|---|---|---|
| Editor | `Blankr.app` | `Blankr.exe` |
| Panel | `BlankrPanel.app`, inside `Blankr.app/Contents/Library/LoginItems` | `BlankrPanel.exe`, beside the editor |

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

Behaviour lives in `core` and `store` where it can be tested; the platform folders translate it into native controls. The two panel folders have the same file names, so a change to one shows where the other needs it.

## Appearance

Both programs follow the system's light or dark setting; neither stores a theme. The one choice, glass transparency, is a shared preference that the panel writes and then announces to the editor. How dense each tint is at each setting lives in `core/src/theme.rs`.

The system draws the blur itself (`ui/src/mac/glass.rs`, `ui/src/win/glass.rs`), so glass costs these programs nothing while nothing moves, and a solid window has no glass at all. On Windows it covers only the areas the programs draw themselves: ordinary Win32 text controls cannot draw over it.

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
