# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

penni is a subsonic music app for desktop and mobile, built with Rust, Tauri, and WASM. A single WASM client UI is served by an axum server that proxies a Subsonic server; the desktop app (Tauri) embeds that server in-process. The same build also targets a Raspberry Pi media player.

## Code style

Do not write comments (including doc comments). Keep code self-explanatory through naming and structure.

## Commands

Requires `cargo install tauri-cli wasm-pack` and (first build) `curl` on PATH. Cargo aliases are defined in `.cargo/config.toml`:

- `cargo setup` — interactive prompt that writes Subsonic credentials to `config.toml` (see Config below).
- `cargo build_app` — `tauri build`; produces the bundled desktop app.
- `cargo tauri dev` — run the desktop app in dev mode.
- `cargo serve` — run `penni-server` standalone on `http://127.0.0.1:3000` (serves the embedded client).
- `cargo pi_installer [-n|--dry-run]` — provision a Raspberry Pi from files in `raspberry_pi/`; run from repo root, uses `sudo`.

Standard cargo works too: `cargo build`, `cargo test`, `cargo clippy`. `default-members` is `penni-server`, `penni-client`, `penni-app`, so a bare `cargo build` skips `penni-tools`. To run a single test: `cargo test -p <crate> <test_name>`.

### Build-time behavior (important)

- **`penni-server/build.rs`** runs `wasm-pack build --release --target web` on the `penni-client` crate into `penni-client/dist/pkg/`, then downloads Ubuntu Nerd Font into `penni-client/dist/assets/`. Skipped if outputs already exist. Set `PENNI_BUILD_CLIENT=1` to force a client rebuild — **you must do this after changing client Rust code**, otherwise the stale embedded WASM is reused.
- **`penni-app/build.rs`** builds `penni-server` in release and generates `penni-app/icons/icon.png` from `penni-client/dist/icon.svg`.
- The compiled client (`penni-client/dist`) is embedded into the `penni-server` binary at compile time via `include_dir`, so the server ships as one self-contained executable.

### Runtime env vars (server)

- `DEV_MODE=on` — serve `penni-client/dist` from disk instead of the embedded copy (edit HTML/assets without recompiling the server). Default off.
- `BIND_ADDR` — e.g. `0.0.0.0:3000` to expose on the LAN (enables shared-session across devices). Default `127.0.0.1:3000`.
- `PENNI_SESSION_NAME` — display name advertised through `_penni._tcp.local.` by LAN-bound servers. Defaults to the machine hostname.
- `CONFIG_TOML` — override the config file path.
- `RUST_LOG` / tracing `EnvFilter` controls logging.

## Config

Subsonic credentials live in `config.toml` in the user config dir (`~/.config/penni/config.toml`, or `CONFIG_TOML`), **not** in the repo:

```toml
[subsonic]
url = "https://your-subsonic-server-url"
username = "your-username"
password = "your-password"
```

Read by `penni-server/src/config.rs`. Missing/invalid config surfaces as an error to the client rather than crashing.

## Architecture

Cargo workspace (edition 2024) with seven crates:

- **`penni-shared-state`** — the contract shared between server and WASM client. `SharedState` (playback position, playing, shuffle, volume, playlists, current track index) and the wire protocol in the `msg` module: `ClientMessage` (client→server commands) and `ServerEvent` (server→client, `State` snapshots and `Error`). Both are `#[serde(tag = "type", rename_all = "snake_case")]` JSON. `SharedState` fields like `playlists`/`track_index` are private — mutate only through its methods (`select_track`, `advance_track`, `select_playlist`, `set_playlists`). Compiles for both native and `wasm32` (`rand`-based shuffle is gated to non-wasm).

- **`penni-server`** — axum server; both a library (`start_server`/`ServerHandle`, consumed by the app) and a binary (`src/main.rs`). Key modules:
  - `state.rs` — **lock-free state via an actor**. `SharedState` lives in a single task (`spawn_state_actor`) that receives `Command`s over an mpsc channel and broadcasts `ServerEvent`s over a tokio `broadcast` channel. Nothing else touches the state directly. Background tasks: `spawn_position_ticker` (advances playback position) and `spawn_playlist_refresher` (refetches playlists from Subsonic).
  - `ws.rs` — `/ws` WebSocket handler: sends a state snapshot on connect, forwards `ClientMessage`s as `Command`s, streams `ServerEvent`s to the client.
  - `routes.rs` — router + `DevMode`. Endpoints: `/ws`, `/healthz`, `/api/stream/{track_id}`, `/api/cover/{cover_art_id}`, and static file serving.
  - `subsonic.rs` — typed Subsonic API client (playlists, stream/cover URL building).
  - `proxy.rs` — streams media/cover bytes from the upstream Subsonic server to the client (`/api/stream`, `/api/cover`), forwarding relevant headers.

- **`penni-client`** — the UI, compiled to WASM (`cdylib`, entry `#[wasm_bindgen(start)]` in `src/client.rs`). Talks to the server only over the `/ws` WebSocket and the `/api/*` proxy endpoints. Elm-style loop: `Msg`/`UiMsg` variants dispatched through an mpsc channel to an `App`. UI submodules under `src/ui/`: `dom.rs` (cached element handles), `events.rs`, `player.rs` (`HtmlAudioElement` control), `format.rs`. The lib target is named `penni_client`, so wasm-pack emits `pkg/penni_client.js` (imported by `penni-client/dist/index.html`); build it via `wasm-pack`/`penni-server/build.rs`.

- **`penni-app`** — Tauri v2 desktop/mobile shell (`src/main.rs`), ships the `penni` binary. Spins up a tokio runtime, starts an in-process `penni-server` on `127.0.0.1:3000`, and keeps the webview there while the client routes websocket and media requests to a selected shared session. Cleanly shuts the embedded server down on window/app close.
- **`tauri-plugin-penni-media`** — integrates Android background playback and media-session controls.
- **`tauri-plugin-penni-session`** — discovers `_penni._tcp.local.` sessions with mDNS on desktop and Android `NsdManager` on mobile.

- **`penni-tools`** — dev/ops binaries + a `copy_dir` helper lib. `setup.rs` (the `cargo setup` / installed `penni-config` credential wizard) and `pi_installer.rs` (Raspberry Pi provisioning using files in `raspberry_pi/`: systemd units, bluetooth/alsa configs, `config.txt`).

### Data flow

Client (WASM) ⇄ `/ws` (JSON `ClientMessage`/`ServerEvent`) ⇄ state actor. Audio/cover bytes flow Client → `/api/stream|cover` → server proxy → Subsonic. The server is the single source of truth for playback state, which is how playback stays synced across multiple devices on the same LAN (share-session).
