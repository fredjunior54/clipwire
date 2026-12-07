<p align="center">
  <img src="assets/logo.png" alt="ClipWire logo" width="220">
</p>
<h1 align="center">ClipWire</h1>
<p align="center"><strong>V0.1.10</strong></p>
<p align="center">
  <img src="https://img.shields.io/badge/platform-Linux-333333" alt="Platform: Linux">
  <img src="https://img.shields.io/badge/transport-TLS%201.3-006B54" alt="Transport: TLS 1.3">
  <img src="https://img.shields.io/badge/language-Rust-CE412B?logo=rust&amp;logoColor=white" alt="Language: Rust">
  <a href="https://github.com/fredjunior54/clipwire/releases/latest"><img src="https://img.shields.io/github/v/release/fredjunior54/clipwire" alt="Latest GitHub release"></a>
</p>

> Sync plain-text clipboards across Linux machines over **TLS 1.3**.

## 📖 Description

One machine runs the **server**, and one or more **paired clients** connect to it. Copy text on
any connected machine to make it available to paste on the others. Images and files are not synced.

## ✅ Requirements

- **Clipboard sync:** A Linux graphical session on each machine running `serve` or `connect`.
  The `pair` command does not need a clipboard backend.
- **Clipboard backend:**
  - **Wayland:** `wl-clipboard` (`wl-paste` / `wl-copy`)
  - **X11:** `xclip`
  - Detection is automatic: `WAYLAND_DISPLAY` takes precedence over `DISPLAY`
- **Rust:** stable toolchain (build with `cargo`)
- **Network:** Clients must be able to reach the server's TCP port (`8484` by default). ClipWire
  does not require a VPN.

## 📦 Installation

```bash
git clone https://github.com/fredjunior54/clipwire.git
cd clipwire
cargo build --release --locked
```

The binary is at `target/release/clipwire`. To install it on your `PATH`:

```bash
cargo install --locked --path .
```

## ▶️ Usage

Start the **server** in an interactive terminal:

```bash
clipwire serve
```

On the **client**, open an interactive terminal and run the following with the server's IP address
or hostname. Replace `192.168.1.26` with your server's address:

```bash
clipwire pair 192.168.1.26
```

Both terminals display an **eight-digit code**. Compare them and type `yes` in **both** terminals
only if the codes match. If they differ, decline and do not connect. Confirmations expire after 90
seconds. Pairing saves the server on the client but does not start clipboard sync.

Start syncing on the client:

```bash
clipwire connect
```

Pair once per client. On later runs, start the server with `clipwire serve` and connect each client
with `clipwire connect`. The server can accept clients that are already paired without an interactive
terminal, but it still needs access to the local clipboard.

With no arguments, **clipwire** prints its version followed by the help text:

```text
clipwire version 0.1.10

Sync clipboard across machines via TCP/IP
...
```

You can also check the version with `clipwire --version` (or `-V`).

### 🧰 Helper Script

`run.sh` waits **10 seconds** before connecting to the saved server. This is useful when launching
with your graphical session, before the display server is ready:

```bash
./run.sh
```

The script requires a completed pairing and a built binary at `target/release/clipwire`.

## ⚙️ Configuration

- **Server listen address:** `clipwire serve --listen 192.168.1.26:8484` restricts the listener to a
  specific local address. The default is `0.0.0.0:8484`.
- **Pairing address:** `clipwire pair <HOST>` uses port `8484`. Use `HOST:PORT` (or `[IPv6]:PORT`) to
  specify a different port.
- **Saved state:** Clipwire stores its server identity, paired client authorizations, and the client's
  saved pairing in `$XDG_CONFIG_HOME/clipwire` (defaults to `~/.config/clipwire`). Keep this directory
  private. Each client saves one server; a successful new pairing replaces the previous selection.
- **Upgrading:** Older plaintext clients and flags (`--server`, `--join`, `--bind`, and `--port`) are
  not supported. Upgrade both ends and pair before connecting. If the server certificate changes,
  `connect` refuses the connection; pair again only after confirming the expected change.

## 🔄 How It Works

- Pairing and clipboard sync both run over **TLS 1.3**, with no plaintext fallback. ClipWire
  generates and stores its own server certificate. Comparing the code shown by both terminals
  verifies that they are on the same TLS session before the pairing is saved.
- On later connections, the client verifies the saved server certificate before sending its
  credential. The server checks the credential before sending or accepting clipboard updates.
- Each side polls its local clipboard every **300 ms**. The server applies incoming changes locally
  and forwards them to the other connected clients. Each peer remembers the last value to avoid
  sending an update back. Messages use a **`[big-endian u32 length][bincode payload]`** frame with a
  **16 MiB** payload limit.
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
│   └── logo.png           # README logo
├── run.sh                 # Connects to the saved server
├── scripts/
│   └── bump-version.sh    # Bumps the patch version and syncs the README
└── src/
    ├── main.rs            # Entry point and command dispatch
    ├── cli.rs             # CLI commands and options (clap)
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
- **No daemon:** keep the process running in the foreground or under your session manager.

## 📄 License

Personal use.
