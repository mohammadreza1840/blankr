# Releasing

1. Set the new version in the root `Cargo.toml` (`[workspace.package] version`) and run `cargo check` so `Cargo.lock` follows.
2. On macOS, raise the default build number in `scripts/build-macos.sh`.
3. If dependencies changed, run `scripts/third-party-notices.py`.
4. Commit, merge to `main`, then tag and push:

   ```bash
   git tag v2.0.0 && git push origin main v2.0.0
   ```

The **Release** workflow checks, tests and builds both platforms, then publishes a GitHub Release with:

| File | Use |
|---|---|
| `Blankr-macOS.dmg`, `Blankr-<version>-macOS.dmg` | macOS download |
| `Blankr-Windows-Setup.exe`, `Blankr-<version>-Windows-Setup.exe` | Windows installer |
| `Blankr-<version>-Windows-portable.zip` | Windows without installing |
| `SHA256SUMS.txt` | Checksums |

## The website

Link to the fixed names, which always point at the newest release:

```
https://github.com/sabiqsabry/blankr/releases/latest/download/Blankr-macOS.dmg
https://github.com/sabiqsabry/blankr/releases/latest/download/Blankr-Windows-Setup.exe
```

A new release then needs no website change.

## Signing

Builds are signed ad hoc on macOS and not signed on Windows, so each shows a warning on first launch (see the README). Removing the warnings needs an Apple Developer ID with notarisation, and a Windows code-signing certificate. Both would be added as steps in `ci.yml`, with the secrets stored in GitHub.

## Updating an installation

- macOS: drag the new app over the old one. It replaces the menu bar helper the next time it opens.
- Windows: run the new installer. It asks the running app to save and close first.

Notes, history and settings are kept.
