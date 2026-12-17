**English** · [Tiếng Việt](README.vi.md)

<p align="center"><img src="assets/readme/rocket.webp" width="100%" alt="Rocket — a grid of summer photos from the launch film"></p>

**Rocket** brings Locket to the Windows system tray and macOS menu bar. Click the rocket to see a friend’s latest photo, react or send a private reply.

[**Download Rocket v1.0.0**](https://github.com/rumi-chan/rocket/releases/latest) · [First steps](#first-steps) · [Build from source](#build-from-source) · [Report a bug](https://github.com/rumi-chan/rocket/issues)

> [!IMPORTANT]
> Rocket is an independent client unaffiliated with Locket Labs, Inc.

## First steps

You’ll need a Locket account and an internet connection. Download the ZIP for your computer and its matching `.sha256` file from [Releases](https://github.com/rumi-chan/rocket/releases). Verify the ZIP before extracting it.

- **Windows x64** · Extract [`Rocket-1.0.0-Windows-x64.zip`](https://github.com/rumi-chan/rocket/releases/download/v1.0.0/Rocket-1.0.0-Windows-x64.zip) and run `rocket.exe`. Check the taskbar’s hidden icons if you don’t see the rocket.
- **macOS 12+** · Extract [`Rocket-1.0.0-macOS-universal.zip`](https://github.com/rumi-chan/rocket/releases/download/v1.0.0/Rocket-1.0.0-macOS-universal.zip) and drag `Rocket.app` into Applications. This experimental Intel and Apple silicon build is ad hoc signed and lacks Apple notarization. Gatekeeper may block it.

<details>
<summary>Verify the download with SHA-256</summary>

In the download folder, run the command for your platform. If verification fails, download both files again from the same release.

**Windows · PowerShell** should return `True`.

```powershell
$zip = 'Rocket-1.0.0-Windows-x64.zip'
(Get-FileHash $zip -Algorithm SHA256).Hash -eq ((Get-Content "$zip.sha256") -split '\s+')[0]
```

**macOS · Terminal** should print `OK`.

```sh
shasum -a 256 -c Rocket-1.0.0-macOS-universal.zip.sha256
```

</details>

Open Rocket and sign in with your Locket email or phone number and password. Rocket reuses your saved session while it’s valid. Switch languages under **Settings → Language**.

**Click the rocket** to open the feed. Scroll through photos or switch to **Grid** to find an older post. Filter by friend, open a photo and reply. Click the icon again to hide the window. The feed keeps updating in the background. Right-click a photo to save or copy it.

## Share a photo

Choose a JPG, PNG or WebP file up to **10 MB** and **4096 px per side**. Crop it to a square, add a caption and pick the friends who’ll receive it. Rocket supports direct chats only and can’t upload videos.

**Windows and macOS** · Feed, grid, friend filters, profiles, reactions, direct messages and photo uploads.

**Windows only** · Webcam, in-app video playback, desktop widget, notifications, quick replies and launch at sign-in.

**On Windows**, enable **Desktop widget** and press **Win+D** to see a photo on your desktop. Drag the Rocket label to move it. Right-click the photo to resize the widget or choose a friend.

New photos update the feed, widget and tray badge silently. Windows notifications cover messages, reactions and friend requests.

## Privacy

Rocket stores the refresh token in Windows Credential Manager or macOS Keychain. It doesn’t save your password. **Stealth mode** suppresses photo views and message read receipts.

The widget and notifications are off by default. Anyone who can see your desktop can see the widget’s photos and captions. Message previews can appear on the lock screen.

Signing out may leave photos in `images/` and unencrypted profiles in `users-*.json` beside `config.toml`. Quit Rocket before removing these cache files. When [reporting a bug](https://github.com/rumi-chan/rocket/issues), include the version, OS and steps to reproduce. Leave out configuration files, tokens, private photos and unredacted logs.

## Build from source

Use **Rust 1.100+** from the repository root. [rocket](crates/rocket) handles the [cpui](https://cpui.io) interface, background work and OS integration. [locket-api](crates/locket-api) talks to Locket.

<details>
<summary>Firebase client settings for local builds</summary>

Set these variables before running Cargo or the packaging script. If the build lacks a key or project ID, Rocket prompts you to fill in the local configuration.

| Build variable | Field in `config.toml` |
| --- | --- |
| `ROCKET_FIREBASE_API_KEY` | `api_key` |
| `ROCKET_FIREBASE_PROJECT_ID` | `project_id` |
| `ROCKET_FIREBASE_IOS_BUNDLE_ID` | `ios_bundle_id` if required by the key |

- Windows · `%LOCALAPPDATA%\Rocket\config.toml`
- macOS · `~/Library/Application Support/Rocket/config.toml`

If both `api_key` and `project_id` are set, Rocket uses the entire Firebase configuration from the file. Otherwise it uses the embedded values and keeps them out of saved settings.

For macOS distribution, set the variables as repository secrets and select **release** when running the [macOS workflow](.github/workflows/macos.yml). Embedded values can be read from the binary. Use only client configuration. Never commit credentials or embed private keys, service accounts or user tokens.

</details>

<details>
<summary>Windows x64 · MSVC</summary>

Install the Rust MSVC toolchain, Visual Studio Build Tools with C++ and the Windows SDK.

```powershell
cargo test --locked --workspace
cargo build --locked --release -p rocket
```

Run `target\release\rocket.exe`. The build generates the icon from the [SVG assets](crates/rocket/assets).

</details>

<details>
<summary>macOS · Universal</summary>

Install Xcode Command Line Tools, Rust via rustup and `jq`.

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo test --locked --workspace
bash scripts/package-macos.sh
```

The [packaging script](scripts/package-macos.sh) writes the ZIP and checksum to `target/`.

</details>

### Checks before pushing

Run `cargo fmt --all -- --check` and `cargo test --locked --workspace`. The [secret scan](.github/workflows/secrets.yml) checks Git history on pushes and pull requests. Keep local configuration and generated binaries out of Git.

## License

Copyright © 2026 rumi.

Rocket is licensed under the [GNU Affero General Public License, version 3 only](LICENSE) (`AGPL-3.0-only`). Commercial use is permitted under the license. If you modify Rocket and users interact with your modified version remotely over a network, you must prominently offer those users access to its corresponding source code at no charge.
