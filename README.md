# 🚀 clipwire

> Syncs the **clipboard** across machines over a simple TCP connection.

## 📖 Description

**clipwire** keeps the clipboard in sync across machines. One process runs as the **server**, and other
processes connect to it as **clients**. Each side polls its local clipboard every **300 ms**. When the
content changes, it sends the update over the network. The server applies incoming updates locally and
broadcasts them to the other clients.

The project does **not** encrypt traffic, authenticate peers, or transfer images or files. It syncs
**plain text** only and is intended for private networks, such as a Tailscale VPN.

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

**Server** (the machine that accepts connections):

```bash
clipwire --server --port 8484
```

**Client** (connecting to the server):

```bash
clipwire --join 192.168.1.26
```

With no arguments, **clipwire** prints its version followed by the help text:

```text
clipwire version 0.1.5

Sync clipboard across machines via TCP/IP
...
```

You can also check the version with `clipwire --version` (or `-V`).

### 🧰 Helper Script

`run.sh` waits **10 seconds** before starting a **client** that connects to `192.168.1.26`. This is
useful when launching it with your graphical session, before the display server is ready:

```bash
./run.sh
```

The script requires a built binary at `target/release/clipwire`.

## ⚙️ Configuration

| Flag            | Description                  | Default     |
| --------------- | ---------------------------- | ----------- |
| `--server`      | Starts in server mode        | Off         |
| `--join <ADDR>` | Connects to a server         | —           |
| `--bind <BIND>` | Listen address (server only) | `0.0.0.0`   |
| `--port <PORT>` | Port (server and client)     | `8484`      |

In client mode, `--join` accepts `host` (uses `--port`) or an explicit `host:port`.

## 🔄 How It Works

- Each message is framed as **`[big-endian u32 length][bincode payload]`**. The receiver limits the
  payload to **16 MiB** (`MAX_MESSAGE_SIZE`).
- There are two message types: `Hello { peer_id }` for the handshake and `ClipboardUpdate { content }`
  for text updates.
- The server keeps each peer's write half and broadcasts updates only to the other peers. It removes
  peers when writes to them fail.
- A cache of the last known clipboard content prevents **echoes**: applying a remote update does not
  send it back.

## 🗂️ Project Structure

```text
.
├── AGENTS.md
├── Cargo.toml
├── run.sh                 # Launches a client (joins 192.168.1.26)
├── scripts/
│   └── bump-version.sh    # Bumps the patch version and syncs the README
└── src/
    ├── main.rs            # Entry point: parses arguments and selects a mode
    ├── cli.rs             # CLI flags (clap)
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
