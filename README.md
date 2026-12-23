# SSHDeck

**A MobaXterm/Termius-style SSH client you own** — split terminals, dual-pane SFTP with **server-to-server transfers**, port forwarding, and live host monitoring.

Two editions from one repo:

| | **Desktop** (Windows) | **Web** (Docker) |
|---|---|---|
| Install | [**Download SSHDeck v1.8.1**](https://github.com/ismailhossainops/sshdeck/releases/latest) — 2.4 MB installer, no admin needed | `docker compose up -d` → http://localhost:8022 |
| Stack | Rust + Tauri 2 (6.5 MB exe, ~29 MB RAM, 0.3 s cold start) | FastAPI + asyncssh + SQLite |
| Best for | Daily driver on your machine — native window, local terminals, splits | Team/self-hosted, reachable from any browser, multi-user |

![SSHDeck desktop — split SSH sessions with MultiExec and the live monitoring bar](docs/screenshot-desktop.png)

> Built for homelab / internal-network use. It stores credentials to your fleet — keep the web edition behind a VPN, never on the public internet.

---

## Features

Everything below is in **both** editions unless marked.

**Terminal**
- xterm.js terminals with tabs, 256-color, tmux/vim/nano friendly
- **Split panes** — split right/down, nestable; each split can be a **local shell (PowerShell/cmd/WSL) or any saved host** *(desktop)*
- **MultiExec** — type once, every split in the tab receives it; per-split opt-out *(desktop)*
- **Ping** — any IP, DNS name or saved host, many at once (Ctrl/Shift+click several in the host picker), from this PC or from one of your servers; live latency, average, min/max, loss and a graph of the last 60 *(desktop)*
- **Port scanner** — scan an IP, subnet or range from this PC, or *through* any saved host so internal networks only that server can reach are scannable with nothing installed on it; live host discovery, port presets, service banners (SSH version, HTTP server, Redis auth…), and one-click Open in browser / save as host / make a tunnel *(desktop)*
- **Open many hosts at once** — Ctrl+click / Shift+click hosts in the sidebar (or type a filter and press Ctrl+A), right-click → open them as a grid of splits (up to 9 per tab, optionally with MultiExec on), as separate tabs, or add them to the current tab *(desktop)*
- **Press Enter to reconnect** a dropped session in place — same tab, scrollback intact (perfect for reboots)
- Drag tabs to reorder with a live re-flow preview; middle-click closes a tab
- Moba-style copy/paste: select-to-copy, middle-click paste, Ctrl+Shift+C/V
- Font zoom (Ctrl+scroll / Ctrl+±), configurable scrollback (default 50 000 lines)
- Output highlighting — IPs, MACs, UP/DOWN keywords — auto-off inside full-screen apps, toggleable; never touches escape sequences, so shell-integration prompts (Ubuntu 26.04's systemd OSC 3008) stay invisible
- **Readable `ls` on shared folders** — world-writable folders (every 777 NFS share) show as black on grey instead of `ls`'s default blue on green, on every server with no `LS_COLORS` change *(desktop)*
- **Resizable splits** — drag the divider between panes; double-click to even them out *(desktop)*
- **Copy all** — one button copies the whole terminal, scrollback included *(desktop)*
- **Clear** — one button wipes the screen and scrollback, keeping your prompt (and anything half-typed on it); inside nano it offers (after a confirm) to empty the file — Ctrl+U puts it back, nothing is saved until Ctrl+O; refuses in vim/htop *(desktop)*
- **Find in output** (Ctrl+Shift+F or ⌕ Find) — searches the whole scrollback and marks every match; match case, whole word, regex; Enter / Shift+Enter to step. Run `kubectl get pods -A` once and type the pod name instead of re-running it through `grep` *(desktop)*
- Right-click a tab to **rename** it, or **duplicate** the session into a new tab *(desktop)*
- Cursor style: bar / block / underline × phase (VS Code expand) / blink / steady *(desktop)*
- Local terminal tabs *(desktop)*

**Monitoring bar** — agentless, over the same SSH connection
- CPU with 60-second sparkline, RAM meter
- **Every real disk**, not just `/` — data disks under `/mnt`, NFS shares, ZFS pools — each with its own meter; hover for device, used and free. Snaps, tmpfs, `/boot` and container/kubelet mounts are left out *(desktop)*
- The bar wraps onto extra rows instead of scrolling sideways when the window is narrow *(desktop)*
- Network up/down rates with a 60-second graph — counts **physical interfaces only**, so bridges and VM taps on a hypervisor aren't triple-counted
- **Disk I/O** read/write rates with a graph — whole disks only, so partitions, LVM and ZFS zvols aren't double-counted *(desktop)*
- Uptime, and logged-in users with per-user session counts (`ismail×2 devops`) — hover for the full `who` detail
- Survives a slow poll: a busy host missing a reply no longer freezes the bar for the session *(desktop)*

**Sessions**
- Unlimited saved hosts in **nested folders** (any depth), natural sorting (`base, 1, 2, … 10` — never `1, 10, 2`)
- **Filter by anything** — label, hostname/IP, or username. Type an IP you found in a log and the matching row shows that IP, so "which server is this?" is answered in place
- Drag hosts and folders between folders; right-click for rename / sub-folder / duplicate host / **move to folder** (searchable picker with full paths) *(desktop)*
- **Identities** — save a username+password once, pin it to any number of hosts, rotate in one place
- SSH key auth — private keys stored encrypted, never sent to the UI
- Deleting an identity/key never blocks: hosts fall back to password auth; deleting a folder asks whether to keep or delete the hosts inside
- Resizable sidebar, searchable host picker in the file manager

**Files (SFTP)**
- Dual-pane file manager, each pane on any host
- **Host-to-host transfer** — drag files/directories between panes; streamed by the app, never through your PC
- Multi-select (Ctrl/Shift+click), upload, download, mkdir, rename, chmod, recursive delete, live progress
- **Drop files or whole folders from Explorer** into a pane — nested directories are recreated *(desktop)*
- **Search** the current folder and below Windows-style (`.json`, `*.log`, part of a name) — server-side `find`, case-insensitive *(desktop)*
- **Sizes** — measure every folder in the current directory (`du`), sorted biggest first with a proportional bar; for hunting down what's filling a disk *(desktop)*
- Transfer queue with **pause / resume / cancel**, live rate and ETA; one transfer per host at a time so big copies don't seek against each other; resume picks up from where the destination got to *(desktop)*
- Release a pane's file session without touching open terminals

**Tunnels (port forwarding)**
- **Local (-L)** — reach a service on/behind a server from your machine
- **Remote (-R)** and **SOCKS5 (-D)** proxy *(desktop; web edition has local forwards)*
- Saved definitions, one-click start/stop, live status
- Desktop binds on your own machine — no container port ranges to configure

**Portability & theming**
- MobaXterm `.mobaconf` **import and export** (bookmarks + nested folders)
- Full backup **export/import**: one JSON with folders, hosts, identities and keys — moves your whole setup between editions/machines
- 5 built-in themes (`zeegly`, Dracula, Nord, One Dark, Gruvbox) + paste-your-own theme JSON *(desktop)*; theme JSON *(web)*
- Factory reset with type-to-confirm *(desktop)*; close-warnings for live sessions *(desktop)*
- Multi-user sign up / sign in *(web)*

**Diagnostics** *(desktop)*
- **Logs tab** — every part of the app reports here: connects, transfers (start, path chosen, bytes moved, the remote's own error message), SFTP operations, tunnels and the UI itself. Filter by level, search, copy, save to a file
- Running version shown in the title bar and stamped at the top of every log
- Experimental **accelerated transfers** (streamed exec channel with sampled zstd compression, sparse writes, resume) — **off by default**; SFTP is the reliable path and is used for everything unless you opt in

---

## Desktop edition (Windows)

**[Download the installer →](https://github.com/ismailhossainops/sshdeck/releases/latest)** (`SSHDeck_1.8.1_x64-setup.exe`, 2.4 MB)

Per-user install, no admin prompt, Start-menu + desktop shortcuts, uninstaller included.
Windows SmartScreen will warn on first run because the binary isn't code-signed — *More info → Run anyway*.

Data lives in `%APPDATA%\cloud.onnorokom.sshdeck` (SQLite + AES-GCM key). Coming from the web edition? Settings → **Restore backup** with a `sshdeck-backup.json` export.

### Build from source

```bash
cd rust/src-tauri
cargo build --release     # exe       → target/release/sshdeck-desktop.exe
cargo tauri build         # installer → target/release/bundle/nsis/
```
Needs Rust (MSVC toolchain), VS Build Tools C++ workload, and `cargo install tauri-cli --locked`.

## Web edition (Docker)

```bash
git clone https://github.com/ismailhossainops/sshdeck.git && cd sshdeck
docker compose up -d --build
```

Open http://localhost:8022, sign up, add hosts (or Settings → import your `.mobaconf`).

---

## Architecture

Two frontends, the same ideas, no shared runtime:

```
app/                      # web edition — FastAPI (modular monolith)
├── ssh_manager.py        #   pooled asyncssh connections: one per (user, host),
│                         #   shared by terminal, SFTP, stats and transfers
├── ws.py                 #   WebSockets: /ws/term (PTY) + /ws/stats (metrics)
├── db.py crypto.py auth.py mobaconf.py
└── routers/              #   one REST module per feature
    account · inventory · credentials · sftp · transfers · tunnels · portability
static/                   # no-build frontend: vanilla JS + xterm.js (vendored)

rust/                     # desktop edition — Tauri 2
├── src-tauri/src/
│   ├── ssh.rs            #   russh connections + pool; password → keyboard-interactive auth
│   ├── sftp.rs           #   russh-sftp browse/transfer with progress events
│   ├── tunnels.rs        #   local (-L), remote (-R), SOCKS5 (-D)
│   ├── export.rs         #   backup JSON + mobaconf import/export
│   └── db.rs crypto.rs portability.rs main.rs
└── ui/                   # same vanilla JS + xterm.js approach, embedded in the exe
```

**Why not microservices?** The SSH connection pool is the heart of the app — terminal, SFTP, stats and transfers all multiplex channels over the *same* connection per host. Splitting them into services would force one connection per service for zero gain. Feature-per-module gives the same isolation for development.

**Monitoring internals** — no agents: one command per tick reads `/proc/stat`, `/proc/meminfo`, `df` (all filesystems, with a 3 s timeout so a dead NFS mount can't stall it), `/proc/net/dev`, `/proc/uptime`, `who`; deltas and rates are computed app-side.

**Host-to-host transfers** — the app opens SFTP sessions to both hosts and pipes read→write in chunks. The UI only carries the *instruction*, not the bytes.

## Data & backup

| Edition | Location | Files |
|---|---|---|
| Web | `./data` next to `docker-compose.yml` | `sshdeck.db` + `secret.key` (Fernet) |
| Desktop | `%APPDATA%\cloud.onnorokom.sshdeck` | `sshdeck.db` + `secret.key` (AES-256-GCM) |

Back up both files **together** — the DB is unreadable without the key. For moving between machines or editions, prefer Settings → **Export backup (.json)**.

## Security notes

- Internal networks / VPN only. Put HTTPS in front of the web edition if it leaves localhost.
- Stored secrets are encrypted at rest; the key sits beside the DB, so protect the host.
- Web edition: signed session cookies, bcrypt password hashing.
- SSH host keys are **not yet verified** — acceptable on a LAN, TOFU verification is on the roadmap.

## Roadmap

- SSH host key verification (TOFU)
- Linux/macOS desktop builds via CI matrix
- Horizontal (Termius-style) session layout for large fleets
- `tar`-streamed transfer of directories with many small files
- Manual sort order for sessions, more built-in themes
- X11 forwarding on desktop via a user-installed X server (VcXsrv)
- TOTP two-factor login (web)

## License

MIT
