<p align="center">
  <img src="penni-client/dist/icon.svg" width="300" alt="penni logo">
</p>
<h1 align="center">
  penni
</h1>

penni is a subsonic music app for desktop and mobile, built with rust, tauri, and wasm.

a single wasm client is served by an [axum](https://github.com/tokio-rs/axum) server that proxies your subsonic server. the desktop app (tauri) embeds that server in-process, so it ships as one self-contained binary. on a raspberry pi the same server runs as a daemon behind a chromium kiosk, turning the pi into a standalone player and bluetooth speaker.

## features

- subsonic server support
- desktop + mobile ui (tauri)
- fast core in rust, ui compiled to wasm
- [gruvbox color scheme](https://github.com/morhetz/gruvbox) (more themes coming soon)
- local network shared session — playback state lives on the server, so multiple devices on the same network stay in sync
- raspberry pi media player with bluetooth speaker support

## screenshot

<p align="center">
  <img src="screenshot.png" width="600" alt="macOS screenshot">
</p>

## installation

install the build tools (rust toolchain assumed):

```bash
cargo install tauri-cli wasm-pack
```

`wasm-pack` compiles the client to wasm at build time; `tauri-cli` is only needed for `cargo tauri dev` / `cargo build_app`.

### subsonic configuration

credentials live in `config.toml` in your user config directory (`~/.config/penni/config.toml`), not in the repo. run the interactive setup:

```bash
cargo setup
```

it prefills any existing values, so you can re-run it to change credentials. on a provisioned raspberry pi the same tool is installed as `penni-config` (run it over SSH; it restarts the server automatically). or create the file manually:

```toml
[subsonic]
url = "https://your-subsonic-server-url"
username = "your-username"
password = "your-password"
```

### build & run

build the desktop app:

```bash
cargo build_app        # tauri build; produces the bundled desktop app
```

run in dev mode:

```bash
cargo tauri dev        # desktop app with a live webview
cargo serve            # run the server alone on http://127.0.0.1:3000
```

> [!NOTE]
> the compiled client is embedded into the server binary at build time. after changing client rust code, rebuild with `PENNI_BUILD_CLIENT=1` set, otherwise the stale embedded wasm is reused.

## configuration

runtime behaviour is controlled by environment variables (server) and the config file:

| variable | default | purpose |
| --- | --- | --- |
| `BIND_ADDR` | `127.0.0.1:3000` | set to `0.0.0.0:3000` to expose on the LAN and enable shared sessions across devices |
| `PENNI_SESSION_NAME` | machine hostname | display name advertised for a LAN-bound shared session |
| `DEV_MODE` | off | `on` serves `penni-client/dist` from disk instead of the embedded copy (edit assets without recompiling) |
| `CONFIG_TOML` | `~/.config/penni/config.toml` | override the config file path |
| `PENNI_BUILD_CLIENT` | off | force a wasm client rebuild during `cargo build` |
| `RUST_LOG` | — | tracing filter, e.g. `RUST_LOG=debug` |

## architecture

cargo workspace (edition 2024) with seven crates:

- **`penni-shared-state`** — the contract shared by server and client: playback state (`SharedState`) and the json wire protocol (`ClientMessage` / `ServerEvent`). compiles for both native and wasm.
- **`penni-server`** — axum server; a library consumed by the app and a standalone binary. state lives in a single lock-free actor task; clients talk to it over the `/ws` websocket. `/api/stream` and `/api/cover` proxy media bytes from subsonic.
- **`penni-client`** — the ui, compiled to wasm. talks to the server only over `/ws` and the `/api/*` proxy endpoints.
- **`penni-app`** — tauri v2 desktop/mobile shell (ships the `penni` binary). keeps the webview on its loopback server while routing websocket and media requests to an explicitly selected LAN session.
- **`tauri-plugin-penni-media`** — android background playback and media-session integration.
- **`tauri-plugin-penni-session`** — desktop mdns and android native network-service discovery for `_penni._tcp.local.` sessions.
- **`penni-tools`** — dev/ops binaries: `cargo setup` (credential wizard) and `cargo pi_installer` (raspberry pi provisioning).

```
client (wasm) ⇄ /ws (json) ⇄ state actor        ← single source of truth
      └─────── /api/stream|cover ──────► subsonic (proxied media bytes)
```

## raspberry pi

provision a raspberry pi as a standalone player and bluetooth speaker.

**requirements:** raspberry pi os **desktop** (the kiosk needs the labwc session; pi os lite has no desktop), on a pi 4 / 5.

on a fresh pi, clone the repo and run the bootstrap script — it installs the rust toolchain, then provisions everything:

```bash
sudo apt install -y git
git clone https://github.com/<you>/penni && cd penni
./raspberry_pi/install.sh              # add --dry-run to preview
```

if rust is already installed you can skip the bootstrap and run the installer directly:

```bash
cargo pi_installer                     # uses sudo; -n / --dry-run to preview
```

on the pi, penni runs as the server plus a chromium kiosk rather than the tauri app — the ui is a web app, so this skips compiling the entire gtk/webkit stack and makes the build dramatically faster. the installer:

- installs pipewire + bluetooth (a2dp sink with aac / sbc-xq codecs) and the boot config
- builds `penni-server` to `/usr/local/bin/penni-server` and runs it as a systemd service (`penni-server.service`, as the invoking user)
- installs a chromium kiosk (`penni-kiosk.desktop`) that opens penni fullscreen on boot

the server binds to `0.0.0.0:3000`, advertises its shared session over mdns, and remains directly reachable at `http://<pi-ip>:3000`. playback stays synced across every joined device. the pi additionally advertises itself as a bluetooth speaker named **penni** that phones and computers can pair with.

reboot when the installer finishes.

## android

the tauri app also builds for android, where it runs as a standalone player (it embeds `penni-server` and plays audio in the webview) or, when a penni player is on the LAN, joins its shared session as a controller.

with the android toolchain installed, build a signed release apk with one command:

```bash
cargo apk                  # -> penni-release.apk
cargo apk -- --install     # also installs it to a connected device
```

see [ANDROID.md](ANDROID.md) for the (minimal) toolchain setup, on-device credential entry, and troubleshooting.

## license

MIT
