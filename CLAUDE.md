# Working on blankr.

## Two products, one shared codebase

| | blankr. (this repository) | buddi (`github.com/sabiqsabry/buddi`) |
|---|---|---|
| What it is | Text editor with the productivity panel inside | The panel on its own |
| Editor | Yes | No |
| Panel: Quick Notes, Clipboard History, System Monitor, Other | Yes | Yes |
| Name, icon, app id, version, releases | Its own | Its own |
| App id | `com.blankr.app` | `com.buddi.app` |

**Names.** Write **blankr.** in lowercase with the full stop, and **buddi** in lowercase without one, everywhere people can read them: interface, settings, app metadata, installers, documentation and releases. Code identifiers (crate names, `BlankrPanelWindow`, the `%APPDATA%\Blankr` data folder, `com.blankr.app`) keep their old spelling; changing them would break upgrades.

## The rule that keeps them together

The panel's code lives **only here** (`crates/core`, `store`, `ui`, `monitor`, `panel`). buddi is a thin product that builds `crates/panel` from this repository at a pinned commit.

Every panel feature, fix, improvement or optimisation reaches both products:

1. Make the change here. Never name a product in shared code: ask `blankr_ui::product()` for names, ids, folders and whether there is an editor. Anything both programs could clash over (window titles, registry values, shortcuts, data) must come from `Product`.
2. Check it here, then commit and push.
3. In buddi, run `scripts/update-shared.sh <that commit>`, test, update its docs, commit and push.
4. Report both. A panel change is not finished until buddi has it.

Editor features stay in `crates/editor` and never reach buddi. The products have separate versions, branding, build settings and releases.

## Checks

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
BLANKR_TEST_HOOKS=1 BLANKR_BUNDLE_ID=com.blankr.test scripts/build-macos.sh   # test copy
scripts/build-macos.sh --universal --dmg                                      # release
```

Windows is built and driven by `.github/workflows/ci.yml` (`scripts/test-windows.ps1`). buddi runs the same script with its own parameters, so keep it able to test a panel on its own.

## Safety

- Test a Mac copy under a separate bundle id. Never change the system appearance, start a real event tap or keyboard hook, take focus or cover the user's work on their computer.
- Test hooks (`test-hooks` feature) must never ship.
- Never delete or overwrite people's notes, history or settings. Uninstallers keep them.
- The old Swift and C# files (`Blankr/`, `Blankr.xcodeproj/`, `BlankrWindows/`, `project.yml`, `scripts/build-release-dmg.sh`, `.github/workflows/stable-dmg.yml`) stay until the owner confirms the Rust app works.

## More

[Architecture](docs/architecture.md) · [What is tested](docs/parity.md) · [Releasing](docs/releasing.md)
