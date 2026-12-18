# Releasing, and signing the desktop apps

A release is made by pushing a tag `v<version>` that matches `Cargo.toml`
(`.github/workflows/release.yml`). The server, `voleryd`, the web app and the
desktop apps are built and added to the GitHub release. `voleryd` and the
update manifest are signed with Volery's own post-quantum release keys (see
[security.md](security.md)); that is separate from the operating-system code
signing below, which only decides whether macOS and Windows trust the download
at first launch.

## Code signing for the desktop apps

The workflow signs the desktop apps when the repository has the secrets below,
and builds them unsigned when it doesn't. Add them under **Settings → Secrets
and variables → Actions**. Nothing else needs changing.

**macOS** (an Apple Developer Program membership, US$99 a year):

| Secret | What |
|---|---|
| `APPLE_CERTIFICATE` | the "Developer ID Application" certificate exported as `.p12`, base64-encoded (`base64 -i cert.p12`) |
| `APPLE_CERTIFICATE_PASSWORD` | the password you chose when exporting it |
| `APPLE_SIGNING_IDENTITY` | e.g. `Developer ID Application: Your Name (TEAMID)` |
| `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | for notarization: your Apple ID, an app-specific password for it, and your team id. Without these the app is signed but not notarized, and Gatekeeper still warns |

**Windows** (a code-signing certificate from a certificate authority, as a `.pfx`):

| Secret | What |
|---|---|
| `WINDOWS_CERTIFICATE` | the `.pfx` file, base64-encoded |
| `WINDOWS_CERTIFICATE_PASSWORD` | its password |

SmartScreen also weighs reputation: a new certificate may still warn for a
while. An EV certificate removes that, but most EV certificates live on
hardware tokens and can't be used from a hosted runner; for those, use the
certificate authority's cloud signing service and replace the Windows step
with its tool.

When the secrets are in place the next tagged release is signed, and the notes
in [apps.md](apps.md) about "Open Anyway" and SmartScreen no longer apply to
it. The workflow prints which of the steps ran unsigned.
