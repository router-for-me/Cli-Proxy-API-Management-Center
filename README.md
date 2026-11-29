<div align="center">

<img src="./src/assets/brand/cpamc-icon.svg" alt="CLI Proxy API Management Center logo" width="128">

# CLI Proxy API Management Center

**Your proxy, at a glance. Your configuration, in control.**

A fast, GPU-rendered management UI for CLI Proxy API, written in Rust.<br>
Watch usage, traffic, and quotas, and manage providers and routing — from a single HTML file.

[![Backend: v8](https://img.shields.io/badge/Backend-v8-5865F2?style=flat-square)](https://github.com/router-for-me/CLIProxyAPI)
[![Rust 1.99.1](https://img.shields.io/badge/Rust-1.99.1-B7410E?style=flat-square&logo=rust)](rune-ui/rust-toolchain.toml)
[![Single-file build](https://img.shields.io/badge/Build-single_HTML-0F766E?style=flat-square)](#deployment)
[![License: MIT](https://img.shields.io/badge/License-MIT-64748B?style=flat-square)](LICENSE)

**English** · [简体中文](README_CN.md)

[Get started](#quick-start) · [Features](#features) · [Development](#development) · [Releases](https://github.com/router-for-me/Cli-Proxy-API-Management-Center/releases)

<br>

<img src="./docs/screenshots/usage.png" alt="Usage view: token, spend, request and latency totals above a stacked tokens-and-cost chart" width="900">

</div>

---

## One place to manage your instance

From everyday configuration to troubleshooting, keep the essentials close at hand.

| Observe | Connect | Control |
| --- | --- | --- |
| Follow usage, cost, live traffic, and quota headroom. | Manage providers, credentials, OAuth sign-ins, and proxy keys. | Tune routing pools, model aliases, and runtime configuration. |

**Single-file deployment** · **WebGPU rendering** · **Runs in the browser or as a native app**

> [!IMPORTANT]
> Requires **CLI Proxy API ≥ 8.0.0**; the latest v8 release is recommended. This repository is the management UI, not the proxy — it does not forward traffic. It uses the **v8 Management API** (`/v8/management`) and v8 configuration layout, with no v0 fallback. Plugin resources and custom extensions retain their backend-declared paths.

## A look around

<table>
  <tr>
    <td width="50%"><img src="./docs/screenshots/traffic.png" alt="Traffic view: live request log with a request's detail and raw log line"></td>
    <td width="50%"><img src="./docs/screenshots/quotas.png" alt="Accounts and quotas view: per-credential request health and quota windows"></td>
  </tr>
  <tr>
    <td><b>Traffic</b> — follow requests live, filter by status, and inspect any request's error and raw log line.</td>
    <td><b>Accounts &amp; quotas</b> — request health, plan, and remaining quota windows for every credential.</td>
  </tr>
  <tr>
    <td><img src="./docs/screenshots/routing.png" alt="Routing view: dispatch pipeline, pool weights, model aliases and exclusions"></td>
    <td><img src="./docs/screenshots/settings.png" alt="Settings view: configured providers and credentials with status and toggles"></td>
  </tr>
  <tr>
    <td><b>Routing</b> — see the dispatch pipeline, tune credential weights, and manage model aliases and exclusions.</td>
    <td><b>Settings</b> — providers, proxy keys, runtime config, models, plugins, and backups.</td>
  </tr>
  <tr>
    <td><img src="./docs/screenshots/light.png" alt="Usage view in the light theme"></td>
    <td align="center"><img src="./docs/screenshots/login.png" alt="Sign-in card with the management API address and management key" width="300"></td>
  </tr>
  <tr>
    <td><b>Light theme</b> — follows the system appearance, or switch manually.</td>
    <td><b>Sign in</b> — connect with your management key.</td>
  </tr>
</table>

## Quick start

The UI is bundled with [CLI Proxy API](https://github.com/router-for-me/CLIProxyAPI). No separate frontend deployment is needed for the standard setup.

1. Start your CLI Proxy API service.
2. Open `http://<host>:<api_port>/management.html`.
3. Enter your **management key** and connect.

The API address is detected from the page URL and can be changed manually.

> [!NOTE]
> The **management key** signs you into this UI. Client keys in `access.api-keys` authorize requests to the proxy — they are not interchangeable.

<details>
<summary><strong>Connection settings & remote access</strong></summary>

The UI accepts addresses such as `localhost:8317`, `https://example.com:8317`, or `http://example.com:8317/v8/management`; the management suffix is removed automatically.

Management requests use `Authorization: Bearer <MANAGEMENT_KEY>`. Remote access may require `management.allow-remote: true` on the server. See the [backend documentation](https://github.com/router-for-me/CLIProxyAPI) for authentication rules and server-side limits.

</details>

<details>
<summary><strong>Upgrading from v7</strong></summary>

Upgrade the backend first and back up `config.yaml`. The backend returns the v8 configuration layout on reads; a successful v8 configuration write migrates the stored file. The editor only writes v8 fields:

- `access.api-keys`: client keys for accessing the proxy.
- Top-level `api-keys`: upstream provider groups.

</details>

## Features

| Area | What you can do |
| --- | --- |
| **Usage** | Track tokens, estimated spend, requests, and latency over 24 hours to 90 days, grouped by client, provider, model, or account; export and import usage snapshots. |
| **Traffic** | Follow the live request log, filter by status or search, inspect a request's details and raw log line, export rows, and open error-log files. |
| **Accounts & quotas** | See request health, plan, and quota windows for every credential; refresh quotas, enable or disable credentials, and manage their models. |
| **Routing** | Pick a strategy (round robin, weighted, fill first), weight credential pools, and edit model aliases and exclusions, then apply the plan. |
| **Settings** | Add providers with OAuth, an API key, or an auth file; manage proxy keys, runtime config (structured or raw YAML), the model catalog, and plugins; export or import a workspace bundle. |
| **Quick actions** | Press <kbd>⌘K</kbd> / <kbd>Ctrl K</kbd> to jump anywhere or run an action. |
| **About** | Check the connection and backend version, switch theme, check for updates, or disconnect. |

The interface is rendered with [Rune](https://github.com/anomalyco/rune), a Rust GPU UI framework: WebGPU in the browser, with an automatic CPU fallback, or a native window on the desktop. The UI is currently in English.

## Deployment

The release artifact is a single **`management.html`**: the WebAssembly app, its JavaScript glue, and fonts are gzip-compressed and inlined, so the backend can serve it as one file.

To build it yourself you need:

- **Rust 1.99.1** with the `wasm32-unknown-unknown` target — `rustup` installs both from [`rune-ui/rust-toolchain.toml`](rune-ui/rust-toolchain.toml).
- The **`wasm-bindgen` CLI** at exactly the version in `rune-ui/Cargo.lock`.
- **Python 3.11+** (used by the build script to pack the single file).

```bash
cd rune-ui
rustup toolchain install
cargo install wasm-bindgen-cli --version 0.2.129 --locked
./web/build-web.sh
```

The output is **`rune-ui/dist-rune/management.html`**. The build also leaves a multi-file static site in `rune-ui/target/web`, which you can serve for testing:

```bash
python3 -m http.server 8000 -d target/web   # then open http://localhost:8000
```

> [!NOTE]
> WebGPU needs a secure context (HTTPS or `localhost`) and a supporting browser. Elsewhere — for example plain `http://` on a remote host — the UI explains why and offers to continue on its CPU renderer, which works everywhere but is slower.

<details>
<summary><strong>Build options & release details</strong></summary>

- `./web/build-web.sh --dev` builds faster with fewer optimizations; `--opt` also runs `wasm-opt -Oz` (needs binaryen); `--no-single` skips the single-file pack.
- Building with `--features webgl` lets Rune fall back to WebGL2 instead of the CPU, at the cost of a bigger download.
- Tags matching `vX.Y.Z` trigger [the release workflow](.github/workflows/release.yml), which runs `build-web.sh` and attaches `management.html` to the release.
- The UI version shown in the app comes from `CPAMC_UI_VERSION` at build time (the release tag), falling back to the crate version.

</details>

## Development

The app lives in [`rune-ui/`](rune-ui). The quickest loop is the native desktop build:

```bash
cd rune-ui
cargo run
```

To work on the web build, run `./web/build-web.sh --dev --no-single` and serve `target/web` as shown above.

**Built with** Rust · [Rune](https://github.com/anomalyco/rune) & rune-kit (wgpu) · wasm-bindgen · web-sys · reqwest · Tokio · Serde.

| Command (in `rune-ui/`) | Purpose |
| --- | --- |
| `cargo run` | Run the native desktop app |
| `cargo test` | Run the tests |
| `cargo clippy --all-targets` | Lint |
| `cargo fmt` | Format the code |
| `./web/build-web.sh` | Build the web app and the single-file `management.html` |
| `./web/build-web.sh --dev --no-single` | Quick web build into `target/web` |

<details>
<summary><strong>Screenshots & headless snapshots</strong></summary>

Debug builds can render any view headlessly with clean, redacted demo data — no backend or real credentials involved. This is how the screenshots above are made:

```bash
cd rune-ui
for scene in usage traffic quotas routing settings light; do
  cargo run -- --snap ../docs/screenshots/$scene.png --scene $scene --settle --size 1280x800 --scale 2
done
cargo run -- --snap ../docs/screenshots/login.png --scene login --settle --size 1280x800 --scale 2 --crop login-card
```

Run `cargo run -- --help` for every option.

</details>

Issues and PRs are welcome. Include reproduction steps, backend and UI versions, screenshots for UI changes, and verification results. See [AGENTS.md](AGENTS.md) for repository conventions.

## Security

Treat the management key as a secret. In the browser, **Remember on this device** saves the key in `localStorage` using reversible obfuscation — **not encryption**. The native app does not save it.

Use a trusted device or dedicated browser profile. Enable remote management only after evaluating the exposure of your server.

## Troubleshooting

<details>
<summary><strong>Connection or authentication problems</strong></summary>

- **Cannot connect / 401:** check the API address and management key. Remote connections may require remote management to be enabled.
- **Repeated authentication failures:** the server may temporarily block remote IPs.
- **"Outdated v0 backend detected":** the server does not speak the v8 Management API; upgrade CLI Proxy API to 8.0.0 or later.

</details>

<details>
<summary><strong>Slow rendering or a "WebGPU unavailable" notice</strong></summary>

- Open the UI over HTTPS or on `localhost`; browsers only enable WebGPU in a secure context.
- Use a current browser with WebGPU support and hardware acceleration turned on.
- Without WebGPU the UI still works on its CPU renderer, just more slowly.

</details>

<details>
<summary><strong>Unsupported or missing features</strong></summary>

- **Feature unsupported:** check the backend version and whether the relevant endpoint is enabled. Some capabilities, such as plugins, depend on backend support.
- **Model list unavailable:** querying `/v1/models` requires at least one proxy API key.

</details>

---

<div align="center">

[CLI Proxy API](https://github.com/router-for-me/CLIProxyAPI) · [Report an issue](https://github.com/router-for-me/Cli-Proxy-API-Management-Center/issues) · [MIT License](LICENSE)

</div>
