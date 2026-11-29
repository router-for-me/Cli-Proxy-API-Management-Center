<div align="center">

<img src="./src/assets/brand/cpamc-icon.svg" alt="CLI Proxy API 管理中心标志" width="128">

# CLI Proxy API 管理中心

**运行状态，一目了然。服务配置，尽在掌握。**

为 CLI Proxy API 打造的高性能 GPU 渲染管理界面，使用 Rust 编写。<br>
用量、流量、配额、提供商与路由，一个 HTML 文件即可管理。

[![后端：v8](https://img.shields.io/badge/Backend-v8-5865F2?style=flat-square)](https://github.com/router-for-me/CLIProxyAPI)
[![Rust 1.99.1](https://img.shields.io/badge/Rust-1.99.1-B7410E?style=flat-square&logo=rust)](rune-ui/rust-toolchain.toml)
[![单文件构建](https://img.shields.io/badge/Build-single_HTML-0F766E?style=flat-square)](#部署)
[![许可证：MIT](https://img.shields.io/badge/License-MIT-64748B?style=flat-square)](LICENSE)

[English](README.md) · **简体中文**

[快速开始](#快速开始) · [功能一览](#功能一览) · [本地开发](#本地开发) · [下载发布版本](https://github.com/router-for-me/Cli-Proxy-API-Management-Center/releases)

<br>

<img src="./docs/screenshots/usage.png" alt="用量视图：令牌、费用、请求与延迟汇总，下方为令牌与费用堆叠图" width="900">

</div>

---

## 一个界面，掌握服务全貌

从日常配置到故障排查，让常用操作触手可及。

| 观察运行 | 接入模型 | 掌控配置 |
| --- | --- | --- |
| 查看用量、费用、实时流量与配额余量。 | 管理提供商、凭据、OAuth 登录与代理密钥。 | 调整路由池、模型别名与运行配置。 |

**单文件部署** · **WebGPU 渲染** · **浏览器或原生桌面应用均可运行**

> [!IMPORTANT]
> 需要 **CLI Proxy API ≥ 8.0.0**，推荐使用最新 v8 版本。本仓库仅包含管理界面，**不是代理本体，不参与流量转发**。仅使用 **v8 Management API**（`/v8/management`）与 v8 配置结构，不提供 v0 回退；插件资源与自定义扩展保留后端声明的路径。

## 界面一览

<table>
  <tr>
    <td width="50%"><img src="./docs/screenshots/traffic.png" alt="流量视图：实时请求日志，以及单个请求的详情与原始日志行"></td>
    <td width="50%"><img src="./docs/screenshots/quotas.png" alt="账户与配额视图：每个凭据的请求健康度与配额窗口"></td>
  </tr>
  <tr>
    <td><b>流量</b> — 实时跟踪请求，按状态筛选，查看任一请求的错误与原始日志行。</td>
    <td><b>账户与配额</b> — 每个凭据的请求健康度、套餐与剩余配额窗口。</td>
  </tr>
  <tr>
    <td><img src="./docs/screenshots/routing.png" alt="路由视图：分发流程、凭据池权重、模型别名与排除规则"></td>
    <td><img src="./docs/screenshots/settings.png" alt="设置视图：已配置的提供商与凭据，含状态与开关"></td>
  </tr>
  <tr>
    <td><b>路由</b> — 查看分发流程，调整凭据权重，管理模型别名与排除规则。</td>
    <td><b>设置</b> — 提供商、代理密钥、运行配置、模型、插件与备份。</td>
  </tr>
  <tr>
    <td><img src="./docs/screenshots/light.png" alt="浅色主题下的用量视图"></td>
    <td align="center"><img src="./docs/screenshots/login.png" alt="登录卡片：管理 API 地址与管理密钥" width="300"></td>
  </tr>
  <tr>
    <td><b>浅色主题</b> — 跟随系统外观，也可手动切换。</td>
    <td><b>登录</b> — 使用管理密钥连接。</td>
  </tr>
</table>

## 快速开始

[CLI Proxy API](https://github.com/router-for-me/CLIProxyAPI) 已内置 Web UI，常规使用无需单独部署前端。

1. 启动 CLI Proxy API 服务。
2. 打开 `http://<host>:<api_port>/management.html`。
3. 输入 **管理密钥** 并连接。

页面会根据当前 URL 自动识别 API 地址，也支持手动修改。

> [!NOTE]
> **管理密钥**用于登录本界面；`access.api-keys` 中的客户端密钥用于请求代理接口，两者不能混用。

<details>
<summary><strong>连接设置与远程访问</strong></summary>

支持 `localhost:8317`、`https://example.com:8317` 或 `http://example.com:8317/v8/management` 等地址格式；管理接口后缀会被自动移除。

管理请求使用 `Authorization: Bearer <MANAGEMENT_KEY>`。远程访问可能需要在服务端开启 `management.allow-remote: true`。完整鉴权规则与服务端限制请参考[后端文档](https://github.com/router-for-me/CLIProxyAPI)。

</details>

<details>
<summary><strong>从 v7 升级</strong></summary>

请先升级后端并备份 `config.yaml`。后端读取时返回 v8 配置结构，成功的 v8 配置写入会迁移磁盘文件。编辑器仅写入 v8 字段：

- `access.api-keys`：访问代理的客户端密钥。
- 顶层 `api-keys`：上游提供商分组。

</details>

## 功能一览

| 模块 | 你可以做什么 |
| --- | --- |
| **用量** | 按客户端、提供商、模型或账户分组，查看 24 小时至 90 天内的令牌、预估费用、请求数与延迟；导出与导入用量快照。 |
| **流量** | 实时跟踪请求日志，按状态筛选或搜索，查看请求详情与原始日志行，导出记录，打开错误日志文件。 |
| **账户与配额** | 查看每个凭据的请求健康度、套餐与配额窗口；刷新配额、启用或停用凭据、管理其模型。 |
| **路由** | 选择策略（轮询、加权、优先填满），设置凭据池权重，编辑模型别名与排除规则，然后应用路由方案。 |
| **设置** | 通过 OAuth、API Key 或认证文件添加提供商；管理代理密钥、运行配置（结构化或原始 YAML）、模型目录与插件；导出或导入工作区备份。 |
| **快捷操作** | 按 <kbd>⌘K</kbd> / <kbd>Ctrl K</kbd> 快速跳转或执行操作。 |
| **关于** | 查看连接与后端版本、切换主题、检查更新或断开连接。 |

界面使用 Rust GPU 界面框架 [Rune](https://github.com/anomalyco/rune) 渲染：在浏览器中使用 WebGPU（不可用时自动回退到 CPU 渲染），在桌面上则以原生窗口运行。界面目前仅提供英文。

## 部署

发布产物是单个 **`management.html`**：WebAssembly 应用、JavaScript 胶水代码与字体均经 gzip 压缩后内联，后端可直接作为单文件托管。

自行构建需要：

- **Rust 1.99.1** 及 `wasm32-unknown-unknown` 目标 — `rustup` 会根据 [`rune-ui/rust-toolchain.toml`](rune-ui/rust-toolchain.toml) 自动安装。
- 版本与 `rune-ui/Cargo.lock` 完全一致的 **`wasm-bindgen` CLI**。
- **Python 3.11+**（构建脚本用于打包单文件）。

```bash
cd rune-ui
rustup toolchain install
cargo install wasm-bindgen-cli --version 0.2.129 --locked
./web/build-web.sh
```

产物为 **`rune-ui/dist-rune/management.html`**。构建同时会在 `rune-ui/target/web` 生成多文件静态站点，可用于本地测试：

```bash
python3 -m http.server 8000 -d target/web   # 然后打开 http://localhost:8000
```

> [!NOTE]
> WebGPU 需要安全上下文（HTTPS 或 `localhost`）以及支持 WebGPU 的浏览器。其他情况下（例如通过 `http://` 访问远程主机），界面会说明原因，并允许改用 CPU 渲染继续运行；CPU 渲染随处可用，但速度较慢。

<details>
<summary><strong>构建选项与发布细节</strong></summary>

- `./web/build-web.sh --dev` 以较少优化加快构建；`--opt` 额外运行 `wasm-opt -Oz`（需要 binaryen）；`--no-single` 跳过单文件打包。
- 使用 `--features webgl` 构建时，Rune 会回退到 WebGL2 而不是 CPU，代价是下载体积更大。
- `vX.Y.Z` 格式的标签会触发[发布工作流](.github/workflows/release.yml)，运行 `build-web.sh` 并将 `management.html` 附加到发布版本。
- 应用内显示的 UI 版本在构建时取自 `CPAMC_UI_VERSION`（即发布标签），否则回退为 crate 版本。

</details>

## 本地开发

应用位于 [`rune-ui/`](rune-ui)。最快的开发方式是原生桌面构建：

```bash
cd rune-ui
cargo run
```

开发 Web 版本时，运行 `./web/build-web.sh --dev --no-single`，再按上文方式托管 `target/web`。

**技术栈**：Rust · [Rune](https://github.com/anomalyco/rune) 与 rune-kit（wgpu）· wasm-bindgen · web-sys · reqwest · Tokio · Serde。

| 命令（在 `rune-ui/` 中） | 用途 |
| --- | --- |
| `cargo run` | 运行原生桌面应用 |
| `cargo test` | 运行测试 |
| `cargo clippy --all-targets` | 代码检查 |
| `cargo fmt` | 格式化代码 |
| `./web/build-web.sh` | 构建 Web 应用与单文件 `management.html` |
| `./web/build-web.sh --dev --no-single` | 快速构建 Web 版本到 `target/web` |

<details>
<summary><strong>截图与无头快照</strong></summary>

Debug 构建可以使用内置的脱敏演示数据无头渲染任意视图，不涉及后端或真实凭据。上方截图即由此生成：

```bash
cd rune-ui
for scene in usage traffic quotas routing settings light; do
  cargo run -- --snap ../docs/screenshots/$scene.png --scene $scene --settle --size 1280x800 --scale 2
done
cargo run -- --snap ../docs/screenshots/login.png --scene login --settle --size 1280x800 --scale 2 --crop login-card
```

运行 `cargo run -- --help` 查看全部选项。

</details>

欢迎提交 Issue 与 PR。请附上复现步骤、后端与 UI 版本、界面改动截图和验证结果。仓库约定见 [AGENTS.md](AGENTS.md)。

## 安全提示

请妥善保管管理密钥。在浏览器中启用 **Remember on this device**（在此设备上记住）后，密钥会以可逆混淆形式保存在 `localStorage` 中，**这不是加密**。原生应用不会保存密钥。

建议使用可信设备或独立浏览器配置。开启远程管理前，请评估服务的暴露范围。

## 常见问题

<details>
<summary><strong>连接或鉴权失败</strong></summary>

- **无法连接 / 401**：检查 API 地址与管理密钥；远程连接可能需要服务端开启远程管理。
- **反复鉴权失败**：服务端可能临时封禁远程 IP。
- **提示 “Outdated v0 backend detected”**：服务端不支持 v8 Management API，请将 CLI Proxy API 升级到 8.0.0 或更高版本。

</details>

<details>
<summary><strong>渲染缓慢或提示 “WebGPU unavailable”</strong></summary>

- 通过 HTTPS 或 `localhost` 打开界面；浏览器仅在安全上下文中启用 WebGPU。
- 使用支持 WebGPU 且已开启硬件加速的新版浏览器。
- 没有 WebGPU 时界面仍可通过 CPU 渲染使用，只是速度较慢。

</details>

<details>
<summary><strong>功能不支持或缺失</strong></summary>

- **功能提示不支持**：检查后端版本与相关接口是否启用，部分能力（如插件）依赖后端支持。
- **无法获取模型列表**：查询 `/v1/models` 至少需要一个代理 API Key。

</details>

---

<div align="center">

[CLI Proxy API](https://github.com/router-for-me/CLIProxyAPI) · [提交问题](https://github.com/router-for-me/Cli-Proxy-API-Management-Center/issues) · [MIT 许可证](LICENSE)

</div>
