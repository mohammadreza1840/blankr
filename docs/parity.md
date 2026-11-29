# What is tested

Status of each feature in the Rust version. Update this when something is verified.

- **Unit** — covered by `cargo test` (runs on both platforms in CI).
- **Mac** — exercised on a Mac with a separate test copy of the app.
- **Win CI** — exercised by `scripts/test-windows.ps1` on a Windows build machine.
- **Hands-on** — needs a person at a real computer; not yet done.

## Carried over from the Swift app

| Feature | Unit | Mac | Win CI | Hands-on still needed |
|---|---|---|---|---|
| Tabs, rename, restore on launch | ✓ | ✓ | opens, saves session | Windows |
| Auto-save to file or Desktop, never overwriting | ✓ | ✓ | | Windows |
| Rich text (.rtf), checklists, numbered lists | ✓ | ✓ | | Windows |
| Markdown preview and source | ✓ | ✓ | screenshot | Windows |
| Syntax highlighting, read-only code | ✓ | ✓ | screenshot | Windows |
| Find and replace | | | | Both; pinch zoom too |
| Zoom and reading zoom | ✓ | ✓ | | Moving between screens |
| Line numbers, copy line breaks | ✓ | shown | | Both |
| Light and dark follow the system, live | | ✓ (forced in the test copy) | ✓ (setting switched) | Changing the real Mac setting |
| Open With, opening files from a second launch | ✓ | ✓ | ✓ | |
| Reading the Swift app's saved session and preferences | ✓ | ✓ (on a copy of real data) | n/a | First launch of the installed app |

## New in this version

| Feature | Unit | Mac | Win CI | Hands-on still needed |
|---|---|---|---|---|
| Panel stays open until its icon is clicked | | partly | | Switching windows on both |
| Quick Notes | ✓ | ✓ | typing is saved | |
| Clipboard history: text, images, files | ✓ | ✓ (private clipboard) | ✓ | Real apps |
| Skipping private copies, secrets, excluded apps | ✓ | ✓ | private mark and token | Password managers |
| Search, pins, limits, retention, clearing | ✓ | ✓ | | |
| Paste straight into the previous app | | | | Both |
| Global shortcuts | ✓ (wording) | registration | | Pressing them, both |
| Open at login | | ✓ | | Signing in again, both |
| Glass: slider, both programs, saved | ✓ (tint levels) | ✓ | saved, solid colors | Appearance on a real Windows 11 PC and an older Mac |
| Keep Awake | | ✓ (assertion listed) | ✓ (request listed) | Screen saver and sleep, both |
| Cleaning Mode | ✓ (exit rules) | dry run | dry run | **Real keyboard and pointer, both** |
| Windows installer: install, update, uninstall | | n/a | ✓ | SmartScreen on a real PC |

The "Win CI" column describes what the script checks. It counts only once the workflow has passed on GitHub.

## Known differences on Windows

- Dragging selected text to move it inside the editor is off, so that dropped files open as tabs.
- Glass shows behind the title bar, tabs and toolbars only, and needs Windows 11 22H2 or later.
- The Markdown preview needs the Microsoft Edge WebView2 runtime (included with Windows 11 and most Windows 10 PCs). Without it a message says how to get it, and the pencil button still shows the source.
