<p align="center">
  <img src="assets/logo.png" alt="ClipWire logo" width="220">
</p>
<h1 align="center">ClipWire</h1>
<p align="center"><strong>V0.1.27</strong></p>
<p align="center">
  <img src="https://img.shields.io/badge/platform-Linux-333333" alt="Platform: Linux">
  <img src="https://img.shields.io/badge/transport-TLS%201.3-006B54" alt="Transport: TLS 1.3">
  <img src="https://img.shields.io/badge/language-Rust-CE412B?logo=rust&amp;logoColor=white" alt="Language: Rust">
</p>

> Syncs the clipboard across machines over a TLS channel.

## 📖 Description

One machine runs the **server**, and one or more **paired clients** connect to it. Copy text on
any connected machine to make it available to paste on the others. Images and files are not synced.

## ✅ Requirements

- **Desktop:** A Linux graphical session on both machines. A compatible system tray is optional.
- **Clipboard backend:**
  - **Wayland:** `wl-clipboard` (`wl-paste` / `wl-copy`)
  - **X11:** `xclip`
  - Detection is automatic: `WAYLAND_DISPLAY` takes precedence over `DISPLAY`
- **Rust:** stable toolchain (build with `cargo`)
- **Network:** Clients must be able to reach the server's TCP port (`8484` by default). ClipWire
  does not require a VPN.

## 📦 Installation

### 🐧 Arch Linux

Once `clipwire-bin` is available in the AUR, install it with:

```bash
paru -S clipwire-bin
```

### 🛠️ Build from Source

```bash
git clone https://github.com/fredjunior54/clipwire.git
cd clipwire
cargo build --release --locked
```

The binary is at `target/release/clipwire`. To install it on your `PATH`:

```bash
cargo install --locked --path .
```

To add ClipWire to your application menu, make sure `clipwire` is on your desktop session's `PATH`
and install the launcher and icon (Bash):

```bash
install -Dm644 clipwire.desktop "${XDG_DATA_HOME:-$HOME/.local/share}/applications/clipwire.desktop"
install -Dm644 assets/icon.png "${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/512x512/apps/clipwire.png"
```

When installing from a binary archive, use the bundled `clipwire.png` instead of `assets/icon.png`.

## ▶️ Usage

Run `clipwire`. On first launch, use the **Device Mode** switch to choose **Client** or **Server**,
then select **Continue**.

1. On the **server**, choose a local listen address and port, then select **Start Server**.
   Select the **Tailscale** address to listen only there. The default port is **8484**. The same
   button becomes **Stop Server** while the server is running. The status bar shows the listen
   address, connection status, and errors such as a port already in use.
2. On the **client**, enter the server's IP address or hostname and port, then select **Pair**.
3. Compare the **four-digit code** shown in both windows. Select **Yes** on both devices only if the
   full codes match. The client saves the pairing and begins syncing automatically. Update both
   devices before creating a new pairing if one still shows an eight-digit code.

On later launches, the server starts on its saved address and port. The paired client reconnects
when the server is reachable without sending text already in its clipboard. To use the **Device Mode** switch again, stop the server or disconnect
from the current client session.

Closing the window with **X** hides it without stopping sync. ClipWire starts its tray service at
launch. If your desktop supports it, click the **ClipWire** tray icon to toggle the window, or use
**Show ClipWire** / **Hide ClipWire** in the tray menu. Without a tray, open ClipWire again from the
app launcher or run `clipwire` to reopen the same window. If neither the tray nor launcher activation
is available, the window stays visible. To stop syncing and exit, choose **Quit** in the window or
in the tray menu.

Use `clipwire --start-minimized` to start in the background with only the tray icon. If ClipWire is
already running, this option leaves its window as-is. If no tray is available, it opens the window
instead.

Select the information icon in the window header to open **About ClipWire** and find the version
and a link to the project page.

Use `clipwire --help` for the available options and `clipwire --version` (or `-V`) for the version:

```text
clipwire version 0.1.27
```

## ⚙️ Configuration

- **Listen address:** The default is all IPv4 interfaces (`0.0.0.0`). Choose a specific interface to
  restrict where the server listens. Both port fields start at `8484`.
- **Editable preferences:** `~/.config/clipwire/settings.json` (or
  `$XDG_CONFIG_HOME/clipwire/settings.json`) holds the device mode (`role`), server listen address
  and port (`listen`), and client pairing form defaults (`client_host` and `client_port`). Edit it
  with ClipWire closed. Existing `desktop-settings` preferences are migrated on first launch.
- **Private state:** The server's identity and pairing credentials stay in separate binary files.
  Editing `client_host` or `client_port` does not redirect an existing pairing. To change the
  paired server, remove the pairing and pair again.
- **Remove Pairing:** Use this on the client to disconnect and forget the server locally. It does
  not revoke the client's authorization on the server.
- **Revoke a client:** Stop the server, open **Paired Clients**, and revoke the matching client ID.
  The client shows its ID on its configuration screen. Start the server again; only the revoked
  client needs to pair again. The server's certificate does not change.
- **Reset:** Select **Reset** on the right side of the **Device Mode** card in either mode and
  confirm to stop that session, restore that mode's
  defaults, and return to device mode selection. A server reset deletes its identity and all client
  authorizations, so every client must pair again. A client reset forgets its saved server locally;
  it does not revoke authorization on the server. Reset does not delete the other mode's data.
- **Upgrading:** Existing TLS pairings still work. The desktop app replaces the `serve`, `pair`, and
  `connect` terminal commands. Update any scripts that call them.

## 🔄 How It Works

- Pairing and clipboard sync both run over **TLS 1.3**, with no plaintext fallback. ClipWire
  generates and stores its own server certificate. Comparing the code shown by both terminals
  verifies that they are on the same TLS session before the pairing is saved.
- On later connections, the client verifies the saved server certificate before sending its
  credential. The server checks the credential before sending or accepting clipboard updates.
- Each side polls its local clipboard every **300 ms**. The server applies incoming changes locally
  and forwards them to the other connected clients. Each peer remembers the last value to avoid
  sending an update back. Messages use a **`[big-endian u32 length][bincode payload]`** frame with a
  **16 MiB** payload limit. Oversized copies are skipped and shown in the status bar without
  disconnecting. If a clipboard command is missing, ClipWire names it in the status bar.
- The server allows up to **32 pending connections** during TLS, authentication, or pairing. It closes
  additional connections while those slots are full without interrupting existing sync sessions.
- The server keeps only the latest clipboard update waiting to be sent to each client. A slow client
  does not hold up the others, and the server closes its connection if a write times out.

## 🗂️ Project Structure

```text
.
├── AGENTS.md
├── Cargo.lock
├── Cargo.toml
├── assets/
│   ├── fonts/             # Desktop fonts and licenses
│   ├── icon.png           # Window and tray icon
│   └── logo.png           # README logo
├── LICENSE                # MIT license
├── clipwire.desktop       # Application menu launcher
├── scripts/
│   ├── bump-version.sh    # Bumps the patch version and syncs the README
│   └── deploy.sh          # Manually uploads the Linux x86_64 binary archive
└── src/
    ├── main.rs            # Desktop entry point, help, and version
    ├── desktop.rs         # egui screens, background jobs, and tray
    ├── desktop/
    │   └── style.rs       # Catppuccin Mocha theme and mode switch
    ├── pairing.rs         # Interactive pairing and client authentication
    ├── state.rs           # Local identity and pairing storage
    ├── tls.rs             # TLS transport and certificate pinning
    ├── protocol.rs        # Framing, serialization, and message size limit
    ├── server.rs          # Listener, peer registry, and broadcasting
    ├── client.rs          # Connection, local polling, and remote updates
    └── clipboard/
        ├── mod.rs         # Clipboard trait and backend detection
        ├── wayland.rs     # wl-paste / wl-copy
        └── x11.rs         # xclip
```

## 🛠️ Maintenance

- **Logs:** `clipwire` writes logs at `INFO` level and above to standard error.
- **Rebuild:** `cargo build --release --locked`
- **Quality checks:** `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`,
  and `cargo test --locked`.
- **Version:** `Cargo.toml` is the source of truth. The binary reads `CARGO_PKG_VERSION` at build time.
  See [`AGENTS.md`](AGENTS.md) for the release workflow.
- **Runtime:** ClipWire runs in your graphical session, not as a headless daemon.

### 📤 Binary Deployment

Maintainers can run `./scripts/deploy.sh` manually on Linux x86_64. Use Docker, an authenticated `gh`,
and the repository's SSH `origin`. If the tag for the version in `Cargo.toml` is missing on GitHub,
the script tags the published `main` commit and pushes the tag. It never moves an existing tag.
If there is no published release for the tag, publish one on GitHub and rerun the script.

The script builds from the tag and checks the executable in Debian 12 (glibc 2.36). It attaches
`clipwire-X.Y.Z-linux-x86_64.tar.gz`, which contains the executable, desktop launcher, icon, and
license notices. It skips the upload if that archive already exists. For systems with older glibc,
build from source.

## 📄 License

ClipWire is licensed under the [MIT License](LICENSE). The bundled fonts have
[separate licenses](assets/fonts/NERD-FONTS.txt).
