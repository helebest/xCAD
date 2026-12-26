# xCAD — 新一代高性能网页端 CAD 读图与协同批注系统

**xCAD** 是一套自主研发、100% 原创知识产权与开源合规的轻量级企业私有云 CAD 在线读图、精准测量与多角色协同审图系统，同时提供零框架依赖的前端嵌入式 SDK（`@xcad/sdk`）与标准化业务集成 OpenAPI。

## 核心特性与技术亮点

- **100 MB 大图秒级渐进流式加载（`XCF v1`）**：独创自适应双级流式容器协议——常规图纸单流直出秒开；超大图纸（百万图元 / 100 MB DWG）后端优先提取 `LOD0` 主干概览包 `< 300 ms` 下发亮屏，随后按二维 Hilbert 空间瓦片渐进流式补齐细节。
- **Rust 高性能原生后端 + 同源前端 WASM 引擎**：
  - 服务端采用 **Rust (`Axum` + `Tokio` + 纯 Rust 原生解析沙箱 + `Rayon`)**，零 GC 停顿承载 DWG/DXF 与专业建筑/工业实体解析、高密填充防爆裁剪及 `64 MiB` Pack 分卷并发直读直写；
  - 核心几何与空间索引库 `xcad-core` 同源编译为后端原生库与 **`< 150 KB` 前端 WebAssembly Worker**，实现百万图元 **`< 0.05 ms`** 七级解析对象捕捉（OSnap）。
- **WebGL2 (`#version 300 es`) 硬件保序与真矢量渲染**：基于 `DEPTH24_STENCIL8` 24 位硬件深度实现精确 `DRAWORDER` 与 **`0.00 ms` 零重传图层显隐切换**，支持 GPU 实例化物理线宽（LWT）、千万米级大地坐标双精度防抖动、多视口 Stencil 裁剪及跨比例/旋转双 FBO 叠图对比。
- **全流程工程审图与开放集成闭环**：支持多图纸页签与宫格总览切换、8 类双精度真尺度测量、16 类夹点可编辑批注、跨版本实体漂移自动检测、批注安全写回 CAD 图纸（R2000 `.dwg` 回读自检 + 标准 `.dxf`）、图框自动识别批量打印、轻量 RBAC 与带有效期分享链接，以及三期 2D/3D 双引擎扩展架构。

## 跨平台环境要求与快速启动（Windows / macOS / Linux）

### 前置依赖

- **Rust 工具链**：`stable`（自动读取 [rust-toolchain.toml](rust-toolchain.toml)），需包含 `rustfmt`、`clippy` 与 `wasm32-unknown-unknown` target
- **WASM 工具**：`wasm-bindgen-cli`（建议额外安装 `wasm-opt` 以获得最优 `< 150 KiB` 产物体积）
- **测试运行器**：`cargo-nextest`
- **Node.js & 包管理器**：Node.js `>= 22`（推荐 `24.x`）与 `pnpm >= 10`

### 常用开发与验证命令

```bash
# 1. 安装前端依赖
pnpm install

# 2. 编译共享 Rust WASM 核心并校验产物体积 < 150 KiB
pnpm build:wasm

# 3. 启动前后端联合开发环境
#    - xcad-server: http://127.0.0.1:8090
#    - @xcad/web:   http://127.0.0.1:5173
pnpm dev

# 4. 运行全仓格式化检查、Clippy 零警告、Rust/Web 单元测试与类型检查
pnpm verify:test

# 5. 运行 Verify 质量门禁脚本自检
pnpm test:gates
```

### Security Defaults & Server Environment Variables

`xcad-server` fails closed by default for production deployments (note the breaking changes from earlier open defaults):

- **Authentication (`XCAD_AUTH_MODE`, `XCAD_AUTH_SECRET`)**: Defaults to `bearer` and refuses to start unless `XCAD_AUTH_SECRET` (`>= 16` bytes) is provided. For local development, `pnpm dev` automatically passes `XCAD_AUTH_MODE=open` on loopback `127.0.0.1:8090`; bare `xcad-server` refuses `XCAD_AUTH_MODE=open` on non-loopback addresses unless `XCAD_ALLOW_INSECURE_OPEN=1` is also set (when exposing `open` mode on `0.0.0.0` / LAN, also configure `XCAD_ALLOWED_HOSTS` for non-loopback `Host` headers). Even in `open` mode, `X-XCad-User-Role: admin` (and WebSocket `hello.user.role: "admin"`) is never granted and is clamped to `reviewer`.
- **Host Validation, Reverse Proxies & CORS (`XCAD_CORS_ALLOWED_ORIGINS`, `XCAD_EMBED_ALLOWED_ORIGINS`, `XCAD_ALLOWED_HOSTS`, `XCAD_PUBLIC_ORIGIN`)**:
  - **CORS & Cross-Origin Protection**: Non-public API endpoints (`/api/v1/*`, `/openapi/v1/*`) never emit `Access-Control-Allow-Origin: *`. Configure explicit trusted origins via `XCAD_CORS_ALLOWED_ORIGINS` (or `XCAD_EMBED_ALLOWED_ORIGINS`); `Timing-Allow-Origin` is scoped identically on cross-origin/cross-site requests. Cross-origin state-changing requests (`POST`/`PUT`/`PATCH`/`DELETE`) and `/ws/v1/collab` WebSocket upgrades from disallowed origins are rejected with `403 Forbidden`. Wildcard CORS is limited to public read-only endpoints (`/healthz`, `/api/v1/health`, `/statics/XCadSDK.js`, `/openapi/v1/openapi.json`) and valid capability-signed conversion artifact downloads (`?exp=&sig=` in `bearer` mode).
  - **Host-Header Validation (DNS Rebinding Protection)**: Enforced automatically in `XCAD_AUTH_MODE=open` (allowing bound loopback/listener authorities, configured origin authorities, and `XCAD_ALLOWED_HOSTS`, rejecting missing or unknown `Host` headers with `403 forbidden_host`) and in `bearer` mode **only when `XCAD_ALLOWED_HOSTS` is explicitly configured**.
  - **Reverse-Proxy Setup (Nginx / Caddy / ALB)**: A default `bearer`-mode server bound to `127.0.0.1:8090` behind a TLS-terminating reverse proxy (`proxy_pass http://127.0.0.1:8090; proxy_set_header Host $host;`) works out of the box without setting `XCAD_ALLOWED_HOSTS` (with or without `X-Forwarded-Proto`). For strictest reverse-proxy hardening, set `XCAD_PUBLIC_ORIGIN=https://cad.example.com` (takes precedence over `X-Forwarded-Proto` / `Forwarded` for scheme checks) and optionally `XCAD_ALLOWED_HOSTS=cad.example.com`. The shipped `deploy/nginx/nginx-https.conf.example` template enforces **TLS 1.3 only** (refusing TLS 1.2) and prefers hybrid post-quantum **`X25519MLKEM768`** key exchange (`"X25519MLKEM768 / X25519:secp256r1:secp384r1"`, requiring Nginx `>= 1.19.4` / `>= 1.25.1` for `http2 on;` built with OpenSSL `>= 3.5`), matching the outbound webhook and OIDC SSO TLS policy.
- **Outbound Webhook SSRF & TLS (`XCAD_OPENAPI_ALLOWED_HOSTS`, `XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY`)**: Private/loopback/non-global webhook targets (RFC 1918, loopback, ULA, CGNAT, NAT64/SIIT/6to4/Teredo, benchmarking/doc ranges) are **blocked by default** (`XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY=0`). Allow specific internal webhook endpoints via `XCAD_OPENAPI_ALLOWED_HOSTS=webhook.internal:8443,10.0.0.5:8095` (optional port pinning; host-only entries allow all ports for that host) or opt in with `XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY=1`. Link-local and cloud IMDS ranges (`169.254.0.0/16`, `100.100.100.200`, `fd00:ec2::254`) are permanently blocked. Outbound HTTPS webhooks require **TLS 1.3 only** (TLS 1.2 disabled) via `aws-lc-rs`, prefer hybrid post-quantum **`X25519MLKEM768`** key exchange (`[X25519MLKEM768, X25519, SECP256R1, SECP384R1]`), and block `https://` -> `http://` redirect downgrades.
- **Built-in OIDC SSO Backchannel TLS (`XCAD_SSO_TOKEN_URL`, `XCAD_SSO_USERINFO_URL`, `XCAD_SSO_CA_CERT_PATH`)**: Outbound HTTPS calls to enterprise IAM token and userinfo endpoints share the same strict outbound TLS policy: **TLS 1.3 only** (TLS 1.2 disabled) via `aws-lc-rs` with hybrid post-quantum **`X25519MLKEM768`** preferred first (`[X25519MLKEM768, X25519, SECP256R1, SECP384R1]`), trusting `webpki-roots` plus an optional private CA PEM configured via `XCAD_SSO_CA_CERT_PATH`. Enterprise IdP token and userinfo endpoints **must support TLS 1.3**.

### 正式发行包与 Docker 私有化部署

**xCAD** 支持通过单进程 `xcad-server`（All-in-One `:8090` 托管 `@xcad/web`、`/statics/XCadSDK.js`、`/api/v1/*`、`/openapi/v1/*` 与 `/ws/v1/collab`）交付给客户远程服务器或无外网内网环境，内置离线 `.gz` 静态预压缩与非 root 安全容器运行基线（`uid=10001`、`--healthcheck`）。

```bash
# 1. 统一同步与校验全仓版本（Cargo.toml + 全部 package.json + Git Release Tag）
pnpm release:version 0.1.0
node scripts/bump-version.mjs --check

# 2. 构建跨平台免依赖正式发行包（Linux x86_64/arm64 .tar.gz & Windows x86_64 .zip）
pnpm release:package:host   # 仅构建当前宿主机平台包
pnpm release:package        # Windows x64 + Docker Buildx 产出全三端包；Linux/macOS 产出 Linux 双架构包（附 SHA256SUMS.txt）

# 3. 导出企业无外网离线 Docker 部署包（含镜像 tar.gz 与一键 deploy.sh / deploy.ps1）
pnpm release:docker

# 4. 在线 Docker Compose 一键构建并启动
cp .env.example .env
docker compose up -d --build
```

同一份发行包与镜像通过 `.env` 无缝覆盖 **`2 种运行模式 × 2 种鉴权模式`** 四象限：

- **独立模式 × `open`（默认开箱）**：浏览器直开 `http://<服务器IP>:8090` 即可使用（监听 `0.0.0.0` 时配合 `XCAD_ALLOW_INSECURE_OPEN=1`，域名访问严格走 `XCAD_ALLOWED_HOSTS` 防 DNS Rebinding）。
- **集成模式 × `open` / `bearer`**：配置 `XCAD_CORS_ALLOWED_ORIGINS` 与 `XCAD_EMBED_ALLOWED_ORIGINS`，生产环境启用 `XCAD_AUTH_MODE=bearer` + `XCAD_AUTH_SECRET` 签发 `v2.` HMAC-SHA256 Token 接入 `XCadSDK.js`、`iframe` 与 `/openapi/v1/*`。
- **独立模式 × `bearer`（企业 IAM 单点登录 SSO）**：双模支持 **内置 OAuth2 / OIDC 授权码 + PKCE 直连**（在 `.env` 通过 `XCAD_SSO_CAPABILITY_MAP` 与 `XCAD_SSO_CAPABILITIES_CLAIM` 直配权限能力清单映射；后端 HTTPS Token/UserInfo 端点强制 **TLS 1.3**，支持通过 `XCAD_SSO_CA_CERT_PATH` 追加私有 CA）与 **轻量外部 SSO 桥接**（`XCAD_SSO_LOGIN_URL` / `XCAD_SSO_LOGOUT_URL`）。

完整部署、升级、数据热备、Nginx HTTPS 反代与 SSO 配置步骤请参阅 [docs/xcad_deployment_guide.md](docs/xcad_deployment_guide.md)。

### 分支与 Pull Request 规范

本仓库已通过 `.githooks/`（`pnpm install` 自动配置 `git config core.hooksPath .githooks`）与 `.verify/commit_gate.mjs` 启用 `main` 分支强保护：禁止直接在 `main` 分支提交或直接推送至 `main`。所有修改请在独立特性分支（如 `feat/*`、`fix/*`）完成并提交 Pull Request，经 GitHub Actions 跨平台 CI 全绿后合并。

## 文档导航

- **系统总体架构总纲**：[ARCHITECTURE.md](ARCHITECTURE.md)
- **远程私有化部署与 Docker 运维指南**：[docs/xcad_deployment_guide.md](docs/xcad_deployment_guide.md)
- **外部系统集成规范**：[docs/xcad_external_integration_spec.md](docs/xcad_external_integration_spec.md)
- **Vue 3 + Java Spring Boot 3 接入指南**：[docs/xcad_vue_java_integration_guide.md](docs/xcad_vue_java_integration_guide.md)
- **工作区开发与验证完成定义（DoD）**：[AGENTS.md](AGENTS.md)
- **原创知识产权与开源合规准则**：[.agents/rules/clean_room_guides.md](.agents/rules/clean_room_guides.md)

## 版权与第三方商标声明

- **版权声明**：本软件受专有版权保护，保留一切权利，详见根目录 [LICENSE](LICENSE)。
- **第三方商标指称性声明**：本文档及软件中提及的 `AutoCAD`、`DWG`、`DXF`、`Windows`、`macOS`、`Linux`、`Docker`、`Nginx`、`Keycloak`、银河麒麟（`Kylin`）、统信（`UOS`）、`openEuler` 等名称或标识，均为其各自权利人的注册商标或商标，仅用于客观说明文件格式兼容性与运行环境适配（指称性合理使用），不代表与相关商标权人存在任何从属、赞助或官方背书关系。
