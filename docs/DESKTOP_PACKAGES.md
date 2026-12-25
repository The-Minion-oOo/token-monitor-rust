# Desktop packages

Verify each download against the SHA-256 file supplied with the same build. A publisher signature is a separate check. The routine workflow packages the Windows ZIP and Linux AppImage without a publisher signature and signs the Mac bundles ad hoc for testing.

## Open a preview

- **Windows.** Extract the full x64 ZIP to a folder you control. Keep Tokscale beside the desktop executable. A per-user location such as `%LOCALAPPDATA%\Programs\Token Monitor Rust` also works. [Windows setup](WINDOWS_PORTABLE.md)
- **macOS.** Extract the ZIP for Apple silicon or Intel and move **Token Monitor Rust.app** to your Applications folder. Open the app from there. [Mac builds](DESKTOP_GUIDE.md#build-the-macos-app)
- **Linux.** Place the AppImage in a folder you control, such as `~/Applications`, and make it executable. Open it with your file manager or run it directly. The hosted checks can also launch an extracted copy. [Linux builds](DESKTOP_GUIDE.md#build-the-linux-app)

## Keep a rollback copy

Quit the app before copying its profile. On macOS the default is `~/Library/Application Support/Token Monitor Rust`. On Linux the default is `~/.local/state/token-monitor-rust` unless you set `XDG_STATE_HOME`. Keep the earlier app package and its profile copy together. If you return to it, keep the newer profile in another folder and restore the earlier profile to its original location. [Windows upgrade and recovery](WINDOWS_PORTABLE.md#upgrade-from-an-earlier-preview)

## Prepare a publisher-signed build

- **Windows.** Run `scripts/packaging/windows-portable.ps1` with `-SigningThumbprint` set to the code-signing certificate thumbprint. Use `-SignTool` to point to the Windows SDK tool if it is missing from PATH. The build timestamps and verifies both staged executables before making the ZIP. [Microsoft SignTool](https://learn.microsoft.com/en-us/windows/win32/seccrypto/signtool)
- **macOS.** Set `TOKEN_MONITOR_MAC_SIGN_IDENTITY` to a Developer ID Application identity and `TOKEN_MONITOR_MAC_NOTARY_PROFILE` to the configured notarytool keychain profile. The build signs the desktop app, its bundled scanner, and the widget components. It verifies and staples the accepted ticket before making the final ZIP. [Apple notarization workflow](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow)
- **Linux.** Set `TOKEN_MONITOR_LINUX_SIGN_KEY` to the full OpenPGP signing key fingerprint before building the AppImage. Distribute the `.asc` alongside the signed build. Verify it against the AppImage using a keyring that trusts the publisher’s key. [AppImage signing guidance](https://docs.appimage.org/packaging-guide/optional/signatures.html)
