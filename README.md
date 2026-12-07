# 🚀 clipwire

> Sincroniza a **área de transferência** entre máquinas através de uma conexão TCP simples.

## 📖 Descrição

O **clipwire** mantém o clipboard de várias máquinas em sincronia: um processo roda em modo **servidor**,
outros rodam em modo **cliente** conectando nele. Cada lado faz *polling* do clipboard local a cada **300 ms**;
quando o conteúdo muda, ele é enviado pela rede e aplicado nos demais peers (o servidor também aplica
localmente e faz o *broadcast* para os outros clientes).

O projeto **não** criptografa o tráfego, **não** faz autenticação e **não** transfere imagens ou arquivos —
apenas **texto simples**. Foi pensado para rodar em redes privadas (ex.: VPN Tailscale).

## ✅ Requisitos

- **SO:** Linux com servidor gráfico
- **Backend do clipboard:**
  - **Wayland:** `wl-clipboard` (`wl-paste` / `wl-copy`)
  - **X11:** `xclip`
  - A detecção é automática: `WAYLAND_DISPLAY` tem prioridade, senão `DISPLAY`
- **Rust:** toolchain estável (build com `cargo`)
- **Porta:** `8484/TCP` (configurável) liberada entre as máquinas

## 📦 Instalação

```bash
git clone ssh://git@gitea.pvtlab.online:222/antrax/clipwire.git
cd clipwire
cargo build --release
```

O binário fica em `target/release/clipwire`. Para instalar no `PATH`:

```bash
cargo install --path .
```

## ▶️ Uso

**Servidor** (a máquina que recebe as conexões):

```bash
clipwire --server --port 8484
```

**Cliente** (conectando no servidor):

```bash
clipwire --join 192.168.1.26
```

Sem argumentos, o **clipwire** exibe a versão seguida do help:

```text
clipwire version 0.1.3

Sync clipboard across machines via TCP/IP
...
```

A versão também pode ser consultada com `clipwire --version` (ou `-V`).

### 🧰 Script auxiliar

O `run.sh` sobe um **cliente** em `192.168.1.26` após **10 segundos** de espera — útil para iniciar junto
com a sessão gráfica, quando o servidor de display ainda não está pronto:

```bash
./run.sh
```

O script exige que o binário já exista em `target/release/clipwire`.

## ⚙️ Configuração

| Flag            | Descrição                     | Padrão     |
| --------------- | ----------------------------- | ---------- |
| `--server`      | Inicia em modo servidor       | desativado |
| `--join <ADDR>` | Conecta em um servidor        | —          |
| `--bind <BIND>` | Endereço de escuta (servidor) | `0.0.0.0`  |
| `--port <PORT>` | Porta (servidor e cliente)    | `8484`     |

Em modo cliente, `--join` aceita `host` (usa `--port`) ou `host:porta` explícito.

## 🔄 Como funciona

- Cada mensagem é embrulhada em um frame: **`[u32 big-endian com o tamanho][payload bincode]`**,
  com limite de **16 MiB** por mensagem (`MAX_MESSAGE_SIZE`).
- Dois tipos de mensagem: `Hello { peer_id }` no handshake e `ClipboardUpdate { content }` para o texto.
- O servidor guarda o *write half* de cada peer e faz o **broadcast** apenas para os demais,
  descartando peers cujas escritas falharem.
- Um cache do último conteúdo conhecido evita **eco**: aplicar uma atualização remota não a reenvia de volta.

## 🗂️ Estrutura

```text
.
├── Cargo.toml
├── run.sh                 # cliente de conveniência (join 192.168.1.26)
└── src/
    ├── main.rs            # entrada: parse do CLI e seleção de modo
    ├── cli.rs             # flags (clap)
    ├── protocol.rs        # framing, serialização e limite de tamanho
    ├── server.rs          # listener, registro de peers e broadcast
    ├── client.rs          # conexão, polling local e aplicação remota
    └── clipboard/
        ├── mod.rs         # trait Clipboard + detecção de backend
        ├── wayland.rs     # wl-paste / wl-copy
        └── x11.rs         # xclip
```

## 🛠️ Manutenção

- **Logs:** o `clipwire` usa `tracing` e escreve no `stderr` (INFO por padrão).
- **Rebuild:** `cargo build --release`
- **Qualidade:** `cargo fmt` e `cargo clippy --all-targets -- -D warnings`
- **Versão:** vem do `Cargo.toml` (`CARGO_PKG_VERSION`), então basta editar o campo `version`.
- **Sem daemon:** o processo precisa ficar rodando em primeiro plano ou sob seu gerenciador de sessão.

## 📄 Licença

Uso pessoal.
