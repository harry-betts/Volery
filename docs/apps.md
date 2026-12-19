# Install the apps

You don't need an app: open your Volery address in any browser. The desktop and iOS apps are the same interface in their own window.

[Set up the server](getting-started.md) first. The apps connect to it.

## Linux

For x86_64. Download from the [latest release](https://github.com/harry-betts/Volery/releases/latest), then:

- **Debian, Ubuntu**: `sudo apt install ./Volery_*_amd64.deb`
- **Fedora**: `sudo dnf install ./Volery-*.x86_64.rpm`
- **Anything else**: `chmod +x Volery_*_amd64.AppImage` and run it.

To install the AppImage as an app that updates itself, run `scripts/install-desktop.sh --release` from a checkout (it puts it in `~/Applications` and adds a launcher). The `.deb` and `.rpm` belong to your package manager, and a copy built from a checkout updates by running the script again; only the AppImage can update itself from Settings.

Or build and install it from a checkout. You need Rust, Node, `wasm-bindgen` and WebKitGTK 4.1 with its headers (Arch: `webkit2gtk-4.1`; Debian or Ubuntu: `libwebkit2gtk-4.1-dev`; Fedora: `webkit2gtk4.1-devel`).

```bash
git clone https://github.com/harry-betts/Volery && cd Volery
scripts/install-desktop.sh
```

`scripts/install-desktop.sh --uninstall` removes it.

## macOS

For Apple Silicon. On an Intel Mac, use the website.

1. Download `Volery_*_aarch64.dmg` from the [latest release](https://github.com/harry-betts/Volery/releases/latest).
2. Open it and drag **Volery** to **Applications**.
3. Unless the release says it is signed (see [releasing.md](releasing.md)), the app isn't code-signed, so macOS blocks it the first time. Allow it in **System Settings → Privacy & Security → Open Anyway**. If macOS says the app is damaged, run:

   ```bash
   xattr -cr /Applications/Volery.app
   ```

## Windows

For x64.

1. Download `Volery_*_x64-setup.exe` from the [latest release](https://github.com/harry-betts/Volery/releases/latest) and run it.
2. Unless the release says it is signed, the installer isn't code-signed. If SmartScreen stops it, choose **More info → Run anyway**.

## iPhone and iPad

For iOS 16.4 and later. It isn't in the App Store, so you build it or sideload it. With a free Apple account, Apple makes you re-install it every 7 days.

**With a Mac**

1. Install Xcode, Rust, Node and `wasm-bindgen`.
2. Plug in your iPhone or iPad and run:

   ```bash
   git clone https://github.com/harry-betts/Volery && cd Volery
   scripts/build-ios.sh
   ```

3. In Xcode, choose your team under **Signing & Capabilities**, pick your device and press **Run**.

**Without a Mac**

1. Fork the repository on GitHub and enable workflows in the fork's **Actions** tab.
2. Choose **Actions → iOS → Run workflow**. It takes about half an hour.
3. Download **Volery-ipa** from the finished run and unzip it to get `Volery.ipa`.
4. Install the `.ipa` with [SideStore](https://sidestore.io) or [Sideloadly](https://sideloadly.io), which signs it with your Apple account.

## Sign in

1. Open the app and enter the address you open Volery at, for example `volery.example.com`.
2. Choose **Link this app**. It shows a code and a safety code.
3. Where you're already signed in as an admin, open **Settings → Browsers and apps → Link** and paste the code.
4. Check that the safety codes match, then choose **Codes match, link**.

You can also choose **Use a recovery key**.

## Update

Updating your server doesn't update the apps. **Settings → Version** shows which version an app is and whether it's the latest; **Check for updates** asks again. It asks GitHub for the newest release, and sends nothing else.

- **macOS, Windows, and the Linux AppImage**: when there's a new release the app shows **Update available**. Choose **Update to … and restart** under **Settings → Version**. An update is only installed if it's signed with Volery's release keys, including a post-quantum (Ed25519 + ML-DSA-65) signature. Those signatures are made by the release workflow, with keys kept as secrets of the GitHub repository: they protect you from a tampered download or mirror, but not from someone who takes over the repository itself. (Devices are different: a device that pinned a release key only installs what was signed offline.)
- **`.deb` and `.rpm`**: choose **Download** under **Settings → Version** and install the new package over the old one.
- **Built from a checkout**: `git pull` and run `scripts/install-desktop.sh` again.
- **iPhone and iPad**: build or sideload it again.

You stay signed in.

## Notifications

The desktop app notifies you when an agent finishes or needs your approval, while the app is open and not in front. Turn that off in **Settings**. The iOS app doesn't have notifications yet.
