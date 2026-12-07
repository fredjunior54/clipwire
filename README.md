<p align="center">
  <img src="assets/logo.png" alt="ClipWire logo" width="220">
</p>
<h1 align="center">ClipWire</h1>
<p align="center"><strong>V0.1.7</strong></p>
<p align="center">
  <img src="https://img.shields.io/badge/platform-Linux-333333" alt="Platform: Linux">
  <img src="https://img.shields.io/badge/transport-TLS%201.3-006B54" alt="Transport: TLS 1.3">
</p>

> Syncs the **clipboard** across machines over a simple TCP connection.

## 📖 Description

**clipwire** keeps the clipboard in sync across machines. One process runs as the **server**, and other
processes connect to it as **clients**. Each side polls its local clipboard every **300 ms**. When the
content changes, it sends the update over the network. The server applies incoming updates locally and
broadcasts them to the other clients.

Traffic is **encrypted and authenticated** after pairing. Clipwire syncs **plain text** only, not
images or files. Run it on a trusted LAN or private network, such as a Tailscale VPN.

## ✅ Requirements

- **OS:** Linux with a display server
- **Clipboard backend:**
  - **Wayland:** `wl-clipboard` (`wl-paste` / `wl-copy`)
  - **X11:** `xclip`
  - Detection is automatic: `WAYLAND_DISPLAY` takes precedence over `DISPLAY`
- **Rust:** stable toolchain (build with `cargo`)
- **Port:** `8484/TCP` (configurable) must be reachable between machines

## 📦 Installation

```bash
git clone git@github.com:fredjunior54/clipwire.git
cd clipwire
cargo build --release
```

The binary is at `target/release/clipwire`. To install it on your `PATH`:

```bash
cargo install --path .
```

## ▶️ Usage

Start the **server** in an interactive terminal:

```bash
clipwire serve
```

On the **client**, start pairing using the server's address:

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

Pair once per client. On later runs, use `clipwire serve` and `clipwire connect` without pairing again.

With no arguments, **clipwire** prints its version followed by the help text:

```text
clipwire version 0.1.7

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

- **TLS 1.3** protects all network traffic. Clipwire generates its own server certificate, so there is
  no certificate authority to configure. The comparison code comes from the TLS session itself, not
  a number sent by the server. A server without an interactive terminal accepts existing clients but
  does not accept new pairings.
- After pairing, the client verifies the saved server certificate before sending its client
  credential. The server authenticates the client before exchanging clipboard data. Pairing requests
  never access the clipboard.
- Clipboard messages use a **`[big-endian u32 length][bincode payload]`** frame with a **16 MiB**
  payload limit. The server forwards accepted updates to the other connected clients, and each peer
  remembers the last clipboard value to avoid echoes.

## 🗂️ Project Structure

```text
.
├── AGENTS.md
├── Cargo.toml
├── run.sh                 # Connects to the saved server
├── scripts/
│   └── bump-version.sh    # Bumps the patch version and syncs the README
└── src/
    ├── main.rs            # Entry point: parses arguments and selects a mode
    ├── cli.rs             # CLI flags (clap)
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

- **Logs:** `clipwire` uses `tracing` with an `INFO` level filter.
- **Rebuild:** `cargo build --release`
- **Quality checks:** `cargo fmt --check` and `cargo clippy --locked --all-targets -- -D warnings`
- **Version:** `Cargo.toml` is the source of truth. The binary reads `CARGO_PKG_VERSION` at build time.
  See [`AGENTS.md`](AGENTS.md) for the release workflow.
- **No daemon:** keep the process running in the foreground or under your session manager.

## 📄 License

Personal use.
