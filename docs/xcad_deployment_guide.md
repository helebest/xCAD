# xCAD 远程私有化部署与 Docker 运维指南

> **适用对象**：企业 IT 运维、私有云部署工程师、系统架构师与安全审计人员。  
> **文档定位**：本文档提供 **xCAD** 正式发行包（Linux / Windows Server）与多架构安全 Docker 镜像（含无外网内网离线交付）的生产级部署、运维、升级、备份与 `2×2` 鉴权 / 企业 IAM 单点登录（SSO）配置全解。  
> 如需了解业务系统集成（Vue 3 + Spring Boot 3、`XCadSDK.js`、`/openapi/v1/*` 与 `XCF1` 协议规范），请参阅 [xCAD 外部系统集成技术规范](./xcad_external_integration_spec.md) 与 [Vue 3 + Java 接入指南](./xcad_vue_java_integration_guide.md)。

---

## 1. 部署架构与硬件规格建议

### 1.1 All-in-One 单端口一体化托管拓扑

`xcad-server` 采用零外部动态库依赖的单进程设计（纯 Rust DWG 沙箱解析、静态内嵌 SQLite WAL、静态链接 Zstd、`tokio-rustls` + `aws-lc-rs` TLS），默认通过 **单一端口 `:8090`** 完整承载前端工作台静态资源、`/statics/XCadSDK.js`、`/api/v1/*`、`/openapi/v1/*`、`/ws/v1/collab` 与 `/healthz`。客户现场无需安装 Node.js、数据库服务或 Nginx 即可开箱运行；生产公网/安全域部署时可在前置挂载外部 Nginx 终止 HTTPS。

```mermaid
flowchart LR
  Browser["内网浏览器 (@xcad/web 工作台)"]
  HostERP["业务系统前端 (erp.example.com / XCadSDK.js)"]
  HostBackend["业务系统后端 (OpenAPI / Webhook)"]
  IAM["企业 IAM / SSO (iam.example.com)"]
  Nginx["可选外部 Nginx (HTTPS TLS 1.3 + X25519MLKEM768 终止)"]

  subgraph Runtime["客户服务器 (裸机正式包 /opt/xcad 或 Docker 容器 :8090)"]
    Server["xcad-server 单二进制 (All-in-One)"]
    WebDist["web-dist/ + statics/XCadSDK.js (含 .gz 预压缩)"]
    Assets["assets/ (fonts-open + patterns-open)"]
    DataVol["data/ 持久化目录 (SQLite WAL + 64 MiB Pack 分卷)"]
  end

  Browser -->|"HTTP :8090 (或 HTTPS :443)"| Nginx
  HostERP -->|"XCadSDK.js / iframe / WS"| Nginx
  HostBackend -->|"Bearer OpenAPI"| Nginx
  Nginx -->|"proxy_pass 127.0.0.1:8090"| Server
  Browser -.->|"内网开箱直连 :8090"| Server
  Browser -.->|"独立模式 SSO 登录跳转"| IAM
  Server -.->|"后端 TLS 换取 Token / UserInfo"| IAM
  Server --- WebDist
  Server --- Assets
  Server --> DataVol
```

### 1.2 硬件与存储规格建议

| 部署档位 | 适用场景 | CPU | 内存 | 磁盘与 IOPS | 建议 `XCAD_MAX_CONCURRENCY` |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **轻量评估 / 小团队** | 常规建筑/机械图纸（`< 20 MB`）、`< 20` 并发审阅 | `2 vCPU` | `4 GiB` | `50 GiB` SSD | `2` |
| **企业标准生产** | 中大型图纸（`20–50 MB`）、`20–80` 并发审阅与批注协同 | `4–8 vCPU` | `8–16 GiB` | `200 GiB` NVMe SSD（`>= 3,000 IOPS`） | `4–6` |
| **超大图并发转换** | **100 MB 级超大图纸**、高频 DWG 批量异步转换（`/openapi/v1/conversions`）与多端并发 | `16+ vCPU` | `32+ GiB` | `500 GiB+` NVMe SSD（`>= 10,000 IOPS`） | `8–12` |

> [!TIP]
> **磁盘与内存规划要点**
> - 单张 `100 MB` 级复杂 DWG 在矢量解码、填充布尔裁剪与 `LOD0`/Hilbert 瓦片切分峰值期可能瞬时占用 `1–2 GiB` 内存，建议按 `并发上限 × 2 GiB + 2 GiB 预留` 规划物理内存。
> - `XCAD_DATA_DIR` 下同时存放 SQLite WAL 元数据库与 `64 MiB` XCPK Pack 分卷，**务必挂载至本地 SSD / NVMe 或高性能块存储**，避免放在高延迟 NFS/SMB 网络盘导致 SQLite WAL 锁争用或损坏。

### 1.3 端口、目录与操作系统规划

| 项目 | Linux 正式包（推荐） | Windows Server 正式包（推荐） | Docker 容器化 |
| :--- | :--- | :--- | :--- |
| **监听端口** | `TCP 8090`（可通过 `XCAD_ADDR` 修改） | `TCP 8090`（防火墙放行入站规则） | 容器内 `8090`，宿主机 `${XCAD_PORT:-8090}` |
| **安装 / 应用目录** | `/opt/xcad` | `D:\xcad`（或 `C:\opt\xcad`） | 镜像内 `/app`（只读应用层） |
| **持久化数据目录** | `/opt/xcad/data`（建议生产改为 `/var/lib/xcad/data`） | `D:\xcad\data` | 卷 `xcad_data` -> `/var/lib/xcad/data` |
| **日志目录** | `/opt/xcad/logs` 或 `journalctl -u xcad` | `D:\xcad\logs` | `json-file`（单文件 `50m`，保留 `5` 份） |
| **环境变量文件** | `/opt/xcad/.env` | `D:\xcad\.env` | 与 `docker-compose.yml` 同级的 `.env` |
| **开机自启机制** | `systemd`（`/etc/systemd/system/xcad.service`） | 计划任务（`AtStartup`） | `restart: unless-stopped` |
| **运行权限模型** | 建议专用非 root 用户 | 系统服务 / 专用低权限账户 | 非 root 用户 `xcad`（`uid=10001` / `gid=10001`） |

#### 跨平台正式发行包目录结构

```text
xcad-v<ver>-<os>-<arch>/
├── xcad-server (Windows 为 xcad-server.exe)   # 单文件原生服务端（内置 --healthcheck / --version）
├── web-dist/                                  # @xcad/web 生产构建静态包
│   ├── index.html
│   ├── THIRD_PARTY_NOTICES.txt                # 公开只读第三方开源归属与许可证全文
│   ├── assets/                                # JS/CSS/WASM/字体切片、OFL.txt 与离线 .gz 预压缩旁路
│   └── statics/
│       ├── XCadSDK.js                         # 零依赖嵌入式单文件 UMD SDK (< 220 KiB gzip，含版权声明 Banner)
│       └── XCadSDK.js.LEGAL.txt               # 单文件 SDK 伴随开源归属清单（@remixicon/vue + xcad-core WASM）
├── assets/
│   ├── LICENSES.json                          # 开源资产许可证元数据
│   ├── fonts-open/                            # xcad-simplex.shx + OFL.txt + README.md（可放入自有合规字体）
│   └── patterns-open/                         # xcad.pat + xcad-iso.pat + xcad-standard.lin
├── config/
│   ├── .env.example                           # 默认内网开箱直连 + 生产 Bearer / SSO 配置模板
│   ├── nginx-https.conf.example               # 可选外部 Nginx HTTPS + WebSocket + 大文件反代配置
│   └── xcad.service                           # [仅 Linux 包] systemd 服务单元模板
├── scripts/
│   ├── start.sh / stop.sh / status.sh / install-systemd.sh          # [Linux 包]
│   └── start.ps1 / stop.ps1 / status.ps1 / install-service-task.ps1 # [Windows 包]
├── data/                                      # 默认 SQLite WAL 与 64 MiB Pack 分卷目录
├── logs/                                      # 默认日志输出目录
├── LICENSE                                    # xCAD 专有版权保留声明（All Rights Reserved）
├── THIRD_PARTY_NOTICES.txt                    # 全量生产依赖（Rust + Web + 开源资产）许可证与版权声明汇总
├── SBOM.cdx.json                              # CycloneDX 1.5 软件物料清单（信创与企业供应链审查标准格式）
├── BUILD_INFO.json                            # 版本号、Git Tag/Commit SHA、目标平台与构建时间
└── README-DEPLOY.md                           # 随包离线部署速查说明
```

> [!IMPORTANT]
> **商业字体合规与客户自备授权声明**
> xCAD 发行包默认仅随附开源/宽松许可字体（自研 `xcad-simplex.shx` 及 `SIL OFL-1.1` 思源黑体网页切片），**绝不内置或分发任何第三方商业字体文件**（如微软雅黑、宋体、黑体、仿宋、方正字库或商业 `.shx`/`.ttf`/`.ttc`）。若客户在私有化部署环境中自行向 `XCAD_ASSETS_DIR`（`assets/fonts-open/` 或自定义字体目录）拷贝第三方商业字体以满足特定图纸字形还原需求，须由客户自行确认并合法持有对应商业字体的商业使用与服务器部署授权，相关字体授权责任由客户自行承担。

#### 离线 Docker 内网部署包目录结构

```text
xcad-docker-v<ver>-<arch>/
├── images/
│   └── xcad-v<ver>-<arch>.tar.gz              # docker save 导出并 gzip 压缩的多阶段精简镜像
├── docker-compose.yml                         # 一键编排文件（持久化卷、健康检查、优雅停机、日志轮转）
├── .env.example                               # 预设 XCAD_IMAGE=xcad:v<ver>-<arch> 的环境变量模板
├── config/
│   └── nginx-https.conf.example               # 外部 Nginx HTTPS 反代参考配置
├── deploy.sh                                  # Linux 一键 docker load + 初始化 .env + up + 探活
├── deploy.ps1                                 # Windows 一键 docker load + 初始化 .env + up + 探活
├── BUILD_INFO.json                            # 镜像版本、架构与 Git SHA 溯源清单
├── LICENSE                                    # xCAD 专有版权保留声明（All Rights Reserved）
├── THIRD_PARTY_NOTICES.txt                    # 全量生产依赖开源归属与许可证全文
├── SBOM.cdx.json                              # CycloneDX 1.5 软件物料清单
└── README-DEPLOY.md
```

### 1.4 发布级编译与离线 `.gz` 静态预压缩特性

xCAD 正式发行包与 Docker 镜像均默认开启全栈发布级优化，无需额外配置即可获得最优冷启动速度与传输效率：

| 构建层级 | 发布级优化策略 | 效果与安全保证 |
| :--- | :--- | :--- |
| **Rust 原生服务端 (`xcad-server`)** | `opt-level = 3`、`lto = "thin"`、`codegen-units = 1`、`strip = "symbols"`、`panic = "unwind"` | 单编译单元最大化 DWG 解码/布尔裁剪/Zstd 跨模块内联性能；双端自动剥离符号表（体积显著缩减），同时保留栈展开能力防止畸形图纸影响主进程 |
| **同源 WASM 核心 (`xcad-core`)** | `opt-level = "z"`、Fat LTO、`codegen-units = 1`、`panic = "abort"`、`strip = true` + Binaryen `wasm-opt -Oz` | `xcad_core_bg.wasm` 当前约 `171 KiB`（硬门禁 `< 256 KiB`） |
| **嵌入式单文件 SDK (`XCadSDK.js`)** | `esbuild` 压缩 + 服务端内存预压缩 gzip 缓存与强 `ETag`（`304 Not Modified`） | 单文件零外部依赖请求，`< 220 KiB` gzip |
| **前端工作台 (`web-dist/`)** | Vite Tree-shaking + 内容哈希 `immutable` 缓存 + **构建期 `zlib` level-9 `.gz` 旁路预压缩** | 在无前置 Nginx 的 All-in-One 直连拓扑下，`xcad-server` 直接按 `Accept-Encoding: gzip` 零 CPU 开销直出 `.js`/`.mjs`/`.css`/`.wasm`/`.svg`/`.json` 的 `.gz` 旁路文件，首屏传输体积降低约 70%（且拒绝直接请求 `.gz` 后缀绕过 MIME） |

---

## 2. 本地构建正式发行包与离线 Docker 部署包

> 本节面向研发与发版工程师，在具备源码仓库的开发机或 CI Runner 上执行。如直接接收厂商交付的发行包，请直接跳至 [§3](#3-方式一正式发行包远程服务器部署linux--windows-server) 或 [§4](#4-方式二docker-容器化部署在线构建--企业无外网离线交付)。

### 2.1 版本统一管理与 Git Release Tag 规范

xCAD 使用单一脚本原子同步根 `Cargo.toml`（`[workspace.package] version`）、`Cargo.lock` 工作区成员版本以及根 `package.json` 与全部 `packages/*/package.json` 版本号：

```bash
# 1. 一键同步全仓版本号至新 SemVer（如 0.2.0）
pnpm release:version 0.2.0

# 2. 校验全仓版本一致性（CI 与打包脚本自动前置执行）
node scripts/bump-version.mjs --check

# 3. 正式发版保护模式：强制要求 HEAD 指向 v<X.Y.Z> Git Tag 且工作区干净
node scripts/bump-version.mjs --check --require-tag
```

- **版本与 Git Tag 绑定**：若 `HEAD` 存在 `v*` Tag（或启用 `--require-tag`），去掉 `v` 前缀后的版本号必须与代码版本号完全一致，否则立即阻断构建。
- **GitHub Release Tag 自动发版流水线**：向 GitHub 推送 `v<X.Y.Z>` Tag（如 `git tag -a v0.1.1 -m "Release v0.1.1" && git push origin v0.1.1`）会自动触发 `.github/workflows/release.yml`，在三台原生架构 Runner（`ubuntu-latest`、`ubuntu-24.04-arm`、`windows-latest`）上并行编译并通过独立冒烟探活后，将 `linux-x86_64`、`linux-arm64`、`windows-x86_64` 三份正式发行包、`amd64`/`arm64` 两份离线 Docker 部署包以及汇总 `SHA256SUMS.txt` 自动挂载到对应的 GitHub Release（全程不推送任何公共镜像仓库）。
- **日常试打包溯源**：未打 Tag 的提交也可正常本地试打包，构建脚本会自动将精确 Commit SHA 写入 `BUILD_INFO.json` 与二进制编译期变量 `XCAD_GIT_SHA`。
- **现场核验版本**：在目标服务器执行 `./xcad-server --version`（Windows 为 `.\xcad-server.exe --version`），输出格式示例：`xcad-server 0.1.1 (39d5bf2)`。

### 2.2 构建跨平台正式发行包

产物默认输出至 `dist-release/`（已在 `.gitignore` 中忽略）：

```bash
# 构建当前宿主机平台正式包：
# - Linux 目标在具备 Docker Buildx 时默认通过 Alpine 3.21 编译纯静态 musl 二进制（0 DT_NEEDED / 零 glibc 依赖，内置 MIT mimalloc 分配器）；
# - Windows x64 在 Windows 宿主机原生编译，无 Docker 的 glibc <= 2.28 Linux 宿主机亦可回退原生编译
pnpm release:package:host

# 在 Windows x64 宿主机 + Docker Buildx 上一次性构建全部三端正式包（windows-x86_64、linux-x86_64、linux-arm64）
# 在 Linux / macOS 宿主机上默认构建 Linux 双架构包（windows-x86_64 需在 Windows x64 宿主机上构建）
pnpm release:package

# 按需指定目标平台、Linux 构建策略、跳过前端重复构建或启用正式发版 Tag 校验
node scripts/package-release.mjs --target linux-x64 --linux-builder docker --require-tag
node scripts/package-release.mjs --target linux-arm64 --skip-frontend
node scripts/package-release.mjs --target windows-x64 --out-dir dist-release
```

支持的参数：

| 参数 | 默认值 | 说明 |
| :--- | :--- | :--- |
| `--target <target>` | `all` | 可选 `host`、`windows-x64`、`linux-x64`、`linux-arm64`、`all` |
| `--linux-builder <mode>` | `auto` | Linux 二进制构建策略：`auto`（具备 Docker 时优先调用 Alpine 3.21 构建纯静态 `musl` 零依赖二进制；无 Docker 且宿主机 `glibc <= 2.28` 时回退原生编译）、`docker`（强制走静态 `musl` 容器构建）、`host`（强制宿主机原生编译，产出仍须通过 ELF64 `GLIBC <= 2.28` 门禁） |
| `--require-tag` | 关闭 | 启用正式发版校验（要求干净工作区与匹配的 `v<X.Y.Z>` Git Tag） |
| `--skip-frontend` | 关闭 | 复用已有 `web-dist` 与 `XCadSDK.js` 产物，跳过重复 WASM / Vite 构建 |
| `--out-dir <dir>` | `dist-release` | 自定义输出目录 |

> [!NOTE]
> 打包脚本会自动将 Linux 包内全部 `.sh` 与 `.service` 文件转换为 **LF** 换行符，并在 `.tar.gz` 归档头中写入 `0755` 可执行权限位，保证在 Windows 开发机上打包出的 Linux `.tar.gz` 解压至服务器即可直接运行。

### 2.3 导出离线 Docker 内网部署包

针对无外网访问权限的企业内网服务器，使用以下命令通过 `docker buildx` 导出带镜像压缩包与一键部署脚本的离线包：

```bash
# 自动匹配当前宿主机架构导出（linux/amd64 或 linux/arm64）
pnpm release:docker

# 同时导出 amd64 与 arm64 双架构离线部署包
node scripts/package-docker-offline.mjs --arch all

# 指定架构并开启正式 Tag 校验
node scripts/package-docker-offline.mjs --arch amd64 --require-tag
```

产出示例：
- `dist-release/xcad-docker-v0.1.1-amd64.tar.gz`
- `dist-release/xcad-docker-v0.1.1-arm64.tar.gz`

### 2.4 `SHA256SUMS.txt` 完整性校验

每次打包与离线镜像导出均会自动更新 `dist-release/SHA256SUMS.txt`。将发行包与 `SHA256SUMS.txt` 一并上传至目标服务器后，建议部署前执行完整性校验：

```bash
# Linux 服务器校验
cd /opt/packages
sha256sum -c SHA256SUMS.txt --ignore-missing
```

```powershell
# Windows Server 校验
Get-FileHash .\xcad-v0.1.1-windows-x86_64.zip -Algorithm SHA256
# 对照 SHA256SUMS.txt 中对应文件的哈希值（不区分大小写）
```

---

## 3. 方式一：正式发行包远程服务器部署（Linux & Windows Server）

### 3.1 Linux 部署（`x86_64` / `arm64` `.tar.gz`，纯静态 `musl` 零 glibc 依赖）

> **操作系统兼容基线与零 GPL 运行时**：Linux 裸机正式发行包（`x86_64` 与 `arm64`）采用纯静态 `musl` 链接（`0 DT_NEEDED`、`0` 动态库与 `glibc` 版本依赖，配 MIT `mimalloc` 高并发分配器），离线 Docker 运行时采用 **`FROM scratch`** 零操作系统/零 GPL 镜像底座。同一份二进制无需重新编译即可原生运行于 RHEL / Rocky / AlmaLinux 8+、CentOS 7+、银河麒麟 Kylin V10（含老版 `glibc 2.17`）、统信 UOS Server V20、openEuler、Debian、Ubuntu、Alpine 及各类国产容器引擎（`iSulad` / `containerd`）。

#### 步骤 1：解压至 `/opt/xcad` 并校验版本

```bash
# 创建标准安装目录并解压（以 x86_64 为例；arm64 请替换文件名）
sudo mkdir -p /opt/xcad
sudo tar -xzf xcad-v0.1.1-linux-x86_64.tar.gz --strip-components=1 -C /opt/xcad
cd /opt/xcad

# 查看版本与 Git Commit SHA 溯源
./xcad-server --version
```

#### 步骤 2：防火墙放行 `8090` 端口

```bash
# firewalld (CentOS / RHEL / Rocky / 麒麟)
sudo firewall-cmd --permanent --add-port=8090/tcp
sudo firewall-cmd --reload

# ufw (Ubuntu / Debian)
sudo ufw allow 8090/tcp
```

#### 步骤 3：日常启停脚本（非 systemd 快速启动）

首次启动时，`scripts/start.sh` 会自动将 `config/.env.example` 复制为 `.env`，并自动探测本机非回环网卡 IP 与 `hostname` 写入 `XCAD_ALLOWED_HOSTS`：

```bash
# 若先前使用 sudo 解压，先为当前非 root 运行用户授予 /opt/xcad 写权限
# （生产部署推荐直接执行下一步 sudo ./scripts/install-systemd.sh，由其统一配置专用 xcad 用户属主）
sudo chown -R "$(id -un):$(id -gn)" /opt/xcad
cd /opt/xcad

# 后台启动（默认内网 open 模式，自动执行 --healthcheck 探活并打印访问地址）
./scripts/start.sh

# 查看运行状态与健康检查
./scripts/status.sh

# 平滑停止服务
./scripts/stop.sh

# 手动直接探活（成功退出码 0，失败退出码 1 并输出原因至 stderr）
./xcad-server --healthcheck
```

若需直接切换为生产 `bearer` 模式并自动生成高强度随机 `XCAD_AUTH_SECRET`（32 字节）：

```bash
./scripts/start.sh --generate-bearer-secret
```

#### 步骤 4：注册 `systemd` 开机自启守护服务（生产推荐）

```bash
cd /opt/xcad

# 一键渲染路径并安装 /etc/systemd/system/xcad.service，启用开机自启
sudo ./scripts/install-systemd.sh

# 常用 systemd 运维命令
sudo systemctl status xcad
sudo systemctl restart xcad
sudo systemctl stop xcad

# 实时查看结构化日志
sudo journalctl -u xcad -f -n 200
```

> [!TIP]
> 如需将持久化数据目录独立放置在系统数据盘（例如 `/var/lib/xcad/data`），可在启动前执行 `sudo mkdir -p /var/lib/xcad/data`，并在 `/opt/xcad/.env` 中设置 `XCAD_DATA_DIR=/var/lib/xcad/data` 后重启服务。

### 3.2 Windows Server 部署（`x86_64` `.zip`）

#### 步骤 1：解压至 `D:\xcad` 并放行防火墙

```powershell
# 创建标准目录并解压（也可部署至 C:\opt\xcad）
New-Item -ItemType Directory -Force -Path D:\xcad | Out-Null
Expand-Archive -Path .\xcad-v0.1.1-windows-x86_64.zip -DestinationPath D:\xcad -Force
# 若解压后多了一层版本子目录，请将其内容移动至 D:\xcad 根目录

Set-Location D:\xcad
.\xcad-server.exe --version

# 在 Windows Defender 防火墙中放行 TCP 8090 入站流量（管理员 PowerShell）
New-NetFirewallRule -DisplayName "xCAD Server (TCP 8090)" `
  -Direction Inbound -Protocol TCP -LocalPort 8090 -Action Allow
```

#### 步骤 2：启停脚本与健康探活

```powershell
Set-Location D:\xcad

# 首次启动自动初始化 .env 并探测网卡 IPv4 写入 XCAD_ALLOWED_HOSTS
.\scripts\start.ps1

# 切换生产 bearer 模式并自动生成 32 字节 XCAD_AUTH_SECRET
.\scripts\start.ps1 -GenerateBearerSecret

# 查看进程状态与健康检查
.\scripts\status.ps1

# 手动探活（退出码 0 表示就绪）
.\xcad-server.exe --healthcheck

# 平滑停止服务
.\scripts\stop.ps1
```

#### 步骤 3：注册开机自启后台任务（零第三方工具依赖）

`install-service-task.ps1` 基于 Windows Server 原生计划任务（`Register-ScheduledTask`，`AtStartup` 触发器）运行，无需引入任何第三方闭源服务包装器：

```powershell
# 以管理员权限执行注册
Set-Location D:\xcad
.\scripts\install-service-task.ps1

# 查看任务运行状态
Get-ScheduledTask -TaskName "xCADServer"
```

---

## 4. 方式二：Docker 容器化部署（在线构建 & 企业无外网离线交付）

### 4.1 镜像安全与运行基线

xCAD 生产容器镜像采用多阶段精简构建，具备以下内建安全特征：

- **零 GPL / 零操作系统攻击面（`FROM scratch`）**：采用 `FROM scratch` 裸运行时底座，镜像内**仅含**纯静态 `musl` 服务端二进制 `/app/xcad-server`（配 MIT `mimalloc`）、`/app/web-dist`、`/app/assets`、合规声明（`LICENSE` / `THIRD_PARTY_NOTICES.txt` / `SBOM.cdx.json`）、`/etc/ssl/certs/ca-certificates.crt`、`/usr/share/zoneinfo` 与单行 `/etc/passwd` + `/etc/group`——**0 `glibc` / 0 `libgcc` / 0 `sh`/`bash` / 0 `dpkg`/`apk`/`apt`/`curl`/`wget`**；
- **非 root 进程运行**：内置系统用户 `xcad:xcad`（`uid=10001` / `gid=10001`）；
- **原生内置健康检查**：`HEALTHCHECK` 直接调用 `/app/xcad-server --healthcheck`（每 `15s` 探测一次，超时 `5s`，启动宽限 `10s`，连续失败 `3` 次判定 `unhealthy`）；
- **优雅停机与日志轮转**：`stop_grace_period: 15s` 保障 SQLite WAL 刷盘关闭，`json-file` 日志自动轮转（`max-size: 50m`，`max-file: 5`）；
- **多架构支持**：原生支持 `linux/amd64` 与 `linux/arm64`。

### 4.2 在线构建与 Docker Compose 启动

在具备外网访问能力的 Docker 主机上，于源码仓库根目录执行：

```bash
# 1. 初始化环境变量文件（默认内网开箱直连模式）
cp .env.example .env

# 2. 按需编辑 .env（例如调整端口或切换 bearer + SSO，详见 §5）
# vim .env

# 3. 构建多阶段镜像并后台启动
docker compose up -d --build

# 4. 确认容器状态为 healthy 且运行用户为非 root (10001:10001，FROM scratch 无内置 Shell)
docker compose ps
docker inspect --format '{{.Config.User}}' xcad-server
```

#### 持久化数据卷说明

`docker-compose.yml` 默认使用命名卷 `xcad_data` 挂载至容器内 `/var/lib/xcad/data`。如需直接绑定宿主机目录（例如 `/var/lib/xcad/data`）以便与企业备份代理对接，需先确保目录属主为 `10001:10001`：

```bash
sudo mkdir -p /var/lib/xcad/data
sudo chown -R 10001:10001 /var/lib/xcad/data
```

然后在 `docker-compose.yml` 的 `volumes:` 中将 `xcad_data:/var/lib/xcad/data` 替换为 `/var/lib/xcad/data:/var/lib/xcad/data`。

### 4.3 企业无外网内网服务器离线部署

针对完全隔离的企业内网服务器，全程无需访问 Docker Hub、crates.io 或 npm：

#### Linux 内网服务器

```bash
# 1. 将 xcad-docker-v0.1.1-amd64.tar.gz 与 SHA256SUMS.txt 上传至服务器并解压
sudo mkdir -p /opt/xcad-docker
sudo tar -xzf xcad-docker-v0.1.1-amd64.tar.gz --strip-components=1 -C /opt/xcad-docker
cd /opt/xcad-docker

# 2. 一键完成 docker load、初始化 .env（预设离线镜像 Tag 与内网字面量 IP 直连）、启动 compose 与 healthy 轮询探活
./deploy.sh

# 3. 验证运行状态与日志
docker compose ps
docker compose logs -f --tail=100
```

#### Windows 内网服务器（Docker Desktop / Docker Engine）

```powershell
New-Item -ItemType Directory -Force -Path D:\xcad-docker | Out-Null
tar -xzf .\xcad-docker-v0.1.1-amd64.tar.gz --strip-components=1 -C D:\xcad-docker
Set-Location D:\xcad-docker

# 一键导入镜像、初始化 .env 并启动探活
.\deploy.ps1
```

> [!NOTE]
> 离线包内 `.env.example` 已预设 `XCAD_IMAGE=xcad:v<ver>-<arch>`，与 `images/*.tar.gz` 导入后的本地镜像 Tag 完全一致，直接执行 `docker compose up -d` 不会触发联网拉取。

---

## 5. `2 种运行模式 × 2 种鉴权模式` 四象限配置全解

同一份正式发行包与 Docker 镜像**无需重新编译**，仅修改 `.env` 并重启服务即可完整切换以下 4 种部署与集成组合：

| 运行模式 \ 鉴权模式 | `XCAD_AUTH_MODE=open`（内网免签直连） | `XCAD_AUTH_MODE=bearer`（HMAC-SHA256 强鉴权） |
| :--- | :--- | :--- |
| **独立模式**<br>（浏览器直连 `:8090` `@xcad/web` 工作台） | **象限 1：开箱默认**<br>浏览器直开 `http://<服务器IP>:8090` 直接管理图纸、测量批注与协同（`system:admin` 永久禁用）。 | **象限 4：企业 IAM 单点登录（SSO）**<br>未登录或 Token 过期时自动跳往企业 IAM，认证通过后携带 `v2.` Token 自动回跳原页面。双模支持 **内置 OAuth2/OIDC 直连（`.env` 纯能力映射）** 与 **外部 `XCAD_SSO_LOGIN_URL` 桥接**。 |
| **集成模式**<br>（挂载 `/statics/XCadSDK.js`、`iframe` 嵌入或调 `/openapi/v1/*`） | **象限 2：内网免签嵌入**<br>配置 `XCAD_CORS_ALLOWED_ORIGINS`（`iframe` 再配 `XCAD_EMBED_ALLOWED_ORIGINS`），前端免传 `accessToken` 跨域嵌入。 | **象限 3：生产业务系统集成（推荐）**<br>业务后端持 `XCAD_AUTH_SECRET` 签发短期 `v2.` Bearer Token 调 `/openapi/v1/*`，前端通过 `sdk.setAccessToken(token)`（**仅用于受信任的 render URL**；加载第三方/外部存储 URL 时请先自行拉取字节再传入 `ArrayBuffer`/`Uint8Array`/`Blob`，避免令牌随 URL 发送）或 `XCadEmbedBridge` `postMessage` 注入凭证。 |

### 5.1 象限 1 & 2：内网 `open` 模式开箱直连与免签跨域嵌入

`open` 模式仅适用于受控内网/评估环境；生产暴露在公网或多人权限隔离场景请切换为 `bearer`（§5.2 / §5.3）。

```dotenv
# ====== 象限 1：内网独立开箱直连 ======
XCAD_ADDR=0.0.0.0:8090
XCAD_AUTH_MODE=open
# 监听 0.0.0.0 时必须显式确认允许 open 模式，否则服务端出于安全默认拒绝启动
XCAD_ALLOW_INSECURE_OPEN=1

# 若通过域名访问（如 http://cad.example.com:8090），必须显式列入白名单防止 DNS Rebinding
XCAD_ALLOWED_HOSTS=cad.example.com,cad.example.com:8090,192.168.10.50:8090

# ====== 象限 2：内网免签跨域集成时追加以下配置 ======
# 允许调用 /api/v1/* 与 /openapi/v1/* 的业务系统源（精确到协议+域名+端口，逗号分隔）
XCAD_CORS_ALLOWED_ORIGINS=http://erp.example.com,https://erp.example.com
# 允许通过 <iframe> 嵌入 @xcad/web 的宿主源（配置后自动下发 CSP frame-ancestors）
XCAD_EMBED_ALLOWED_ORIGINS=http://erp.example.com,https://erp.example.com
```

> [!IMPORTANT]
> **内网纯字面量 IP 放行与 DNS Rebinding 防护**
> - 在 `XCAD_AUTH_MODE=open` + `XCAD_ALLOW_INSECURE_OPEN=1` 且监听 `0.0.0.0` / `[::]` 时，服务端放行**非回环纯字面量 IP**（如 `http://192.168.10.50:8090` 或 Docker 端口映射 `http://192.168.10.50:18090`），开箱即可从内网访问。
> - **所有未列入 `XCAD_ALLOWED_HOSTS` 的域名 `Host`**（以及缺失 `Host` 或回环端口错配请求）仍会被严格拦截并返回 `403 forbidden_host`，完整保留 DNS Rebinding 防护能力。
> - `open` 模式下服务端**永不授予 `system:admin`**（默认仅授予除 `system:admin` 外的 8 项工作台能力），且自动忽略任何伪造的 `X-XCad-User-Role: admin` 请求头。

### 5.2 象限 3：生产 `bearer` 业务系统集成

#### 步骤 1：生成并配置强密钥 `XCAD_AUTH_SECRET`

`xcad-server` 在 `bearer` 模式下严格执行失败关闭（fail-closed）：未提供 `>= 16` 字节的 `XCAD_AUTH_SECRET` 将拒绝启动。

```bash
# 方式 A：Linux 正式包一键生成并写入 .env
/opt/xcad/scripts/start.sh --generate-bearer-secret

# 方式 B：手动生成 32 字节十六进制随机密钥（推荐用于 Docker / K8s）
openssl rand -hex 32
```

```powershell
# 方式 C：Windows 正式包一键生成并写入 .env
D:\xcad\scripts\start.ps1 -GenerateBearerSecret
```

核心 `.env` 配置：

```dotenv
XCAD_AUTH_MODE=bearer
XCAD_AUTH_SECRET=<此处填入生成的64位十六进制随机密钥>
XCAD_PUBLIC_ORIGIN=https://cad.example.com
XCAD_ALLOWED_HOSTS=cad.example.com
XCAD_CORS_ALLOWED_ORIGINS=https://erp.example.com
XCAD_EMBED_ALLOWED_ORIGINS=https://erp.example.com
# 可选：强制全局水印
XCAD_WATERMARK_FORCE=0
```

#### 步骤 2：业务后端签发 `v2.` HMAC-SHA256 Bearer Token

xCAD 生产级凭证采用结构化四段式格式：

```text
v2.<hex_claims_json>.<exp_unix_secs>.<hex_mac>
```

- **独立派生签名密钥**：`v2_key = SHA-256("xcad-bearer-v2-key\0" || XCAD_AUTH_SECRET)`，确保 `v2.` Token 绝不降级至旧版签名校验。
- **MAC 计算**：对 ASCII 字符串 `"v2.<hex_claims_json>.<exp_unix_secs>"` 计算 `HMAC-SHA256(v2_key, payload)` 并编码为小写十六进制。
- **Claims JSON 结构**（字段支持 `snake_case` 与 `camelCase` 别名）：

```json
{
  "sub": "u-10086",
  "display_name": "张工",
  "role_label": "结构主设",
  "capabilities": [
    "drawing:read",
    "drawing:export",
    "annotation:create",
    "annotation:reply"
  ],
  "watermark_enforced": true,
  "doc_scope": "doc_2026_001"
}
```

- `doc_scope` 可选：填入后该 Token 仅允许访问指定单张图纸（用于外链审图或最小权限嵌入式预览）。
- `role_label` 可选：仅用于 `@xcad/web` 顶栏身份胶囊展示，不参与服务端鉴权判定。
- 业务后端也可用持有未限定范围 `system:admin` 的管理 Token 调用 `POST /openapi/v1/sessions/token` 签发短期子令牌（子令牌不可提权且永不授予 `system:admin`）。若前端需访问受保护的**受信任** `.xcf` URL，可在调用 `sdk.render(url)` 前通过 `sdk.setAccessToken(token)` 注入（注意：`sdk.render()` 会向所有字符串 URL 自动附带该 `Authorization: Bearer` 头；若渲染外部/第三方存储 URL，切勿调用 `setAccessToken`，应先单独拉取字节后向 `sdk.render(...)` 传入 `ArrayBuffer`/`Uint8Array`/`Blob`）；`iframe` 场景下则通过 `XCadEmbedBridge` `postMessage` 动态注入。详细接口规范参见 [xCAD 外部系统集成技术规范](./xcad_external_integration_spec.md)。

#### 权限能力清单（`Capability` 参考表）

| 能力名称 | 所属分组 | 授权范围 |
| :--- | :--- | :--- |
| `drawing:read` | `workbench`（8 项业务能力） | 浏览图纸库、读取图纸元数据与流式 `XCF1` 图面 |
| `drawing:upload` | `workbench` | 上传新图纸与新版本 |
| `drawing:delete` | `workbench` | 删除图纸与版本 |
| `drawing:export` | `workbench` | 导出/截图与打印权限（控制工作台导出、截图、打印入口及 `iframe` 截图接口；CAD DWG/DXF 批注写回待后续版本实现） |
| `bookmark:manage` | `workbench` | 创建、修改、删除视口书签 |
| `annotation:create` | `workbench` | 创建、编辑与删除自己的批注 |
| `annotation:reply` | `workbench` | 回复批注与更新审阅状态 |
| `annotation:manage` | `workbench` | 管理/删除他人批注与全局协同审阅操作 |
| `system:admin` | 管理特权（第 9 项） | 系统管理、签发子令牌与跨文档管理权限（**默认兜底绝不授予**） |

### 5.3 象限 4：生产 `bearer` 独立模式对接企业 IAM 单点登录（SSO）

当企业希望用户在浏览器直接打开 `https://cad.example.com`（独立模式）且必须通过统一身份认证（强 `bearer` 鉴权）时，xCAD 提供**两种免代码 SSO 闭环模式**（且与 `iframe` 集成模式、`?share=` 分享链接完全隔离，绝不干扰嵌入页）：

```mermaid
sequenceDiagram
  autonumber
  participant U as "用户浏览器 (@xcad/web)"
  participant S as "xcad-server (:8090)"
  participant IAM as "企业 IAM / SSO (iam.example.com)"

  U->>S: 打开 /?docId=doc_1 -> GET /api/v1/embed/config
  S-->>U: { authMode: "bearer", ssoMode: "oidc" | "external", ssoLoginUrl, ssoLogoutUrl }
  alt 模式一：内置 OAuth2 / OIDC 授权码 + PKCE 直连
    U->>S: 跳转 GET /api/v1/auth/sso/login?return_to=%2F%3FdocId%3Ddoc_1
    S-->>U: 下发 HttpOnly 防伪 Cookie + 302 跳转 IAM Authorize (state + PKCE S256)
    U->>IAM: 企业统一身份认证
    IAM-->>U: 302 回调 GET /api/v1/auth/sso/callback?code=...&state=...
    S->>IAM: 后端 TLS 1.3 直连 Token (+ UserInfo) 端点换取 Claims
    Note over S: 按 .env 规则映射权限能力清单并签发 v2. Token
    S-->>U: 302 回跳 /?docId=doc_1#xcad_token=<v2_token>
  else 模式二：轻量外部 SSO 桥接 (XCAD_SSO_LOGIN_URL)
    U->>IAM: 前端存 sessionStorage state，跳转 XCAD_SSO_LOGIN_URL?redirect_uri=...&state=...
    IAM-->>U: 认证后用 XCAD_AUTH_SECRET 签发 v2. Token 回跳 redirect_uri#xcad_token=<v2_token>&state=...
  end
  Note over U: 校验 state，history.replaceState 擦除地址栏 #xcad_token，存入 sessionStorage 并打开原图纸
```

#### 模式一：内置标准 OAuth2 / OIDC 授权码 + PKCE 直连（推荐）

由 `xcad-server` 直接完成 PKCE `S256` 授权码换取与 `v2.` Token 签发，**无需编写任何额外胶水服务**。支持 Keycloak、Casdoor、Authing、Azure Entra ID 及企业自建 OIDC 服务。

##### 完整 `.env` 参数说明表

| 环境变量 | 必填 | 默认值 | 说明 |
| :--- | :--- | :--- | :--- |
| `XCAD_SSO_AUTH_URL` | 是 | - | 企业 IAM 授权端点 URL（例如 `https://iam.example.com/oauth/authorize`） |
| `XCAD_SSO_TOKEN_URL` | 是 | - | 企业 IAM 换取 Token 端点 URL（服务端后端直连；HTTPS 端点**必须支持 TLS 1.3**） |
| `XCAD_SSO_USERINFO_URL` | 否 | 空 | 可选 UserInfo 端点（HTTPS 端点**必须支持 TLS 1.3**）；未配置时直接解析 TLS 1.3 直连返回的 `id_token` Payload Claims，配置后合并两处 Claims |
| `XCAD_SSO_CLIENT_ID` | 是 | - | 在企业 IAM 注册的 Client ID |
| `XCAD_SSO_CLIENT_SECRET` | 否 | 空 | 在企业 IAM 注册的 Client Secret（Confidential Client 必填，公共 PKCE Client 可留空） |
| `XCAD_SSO_TOKEN_AUTH_METHOD` | 否 | `client_secret_basic` | Token 端点客户端认证方式：默认 `client_secret_basic`（HTTP Basic），兼容部分 IAM 可设为 `client_secret_post`（表单字段提交） |
| `XCAD_SSO_SCOPES` | 否 | `openid profile` | 申请的 OAuth2 Scope（如需部门/组信息请按 IAM 要求追加 `groups` 等） |
| `XCAD_SSO_REDIRECT_URI` | 否 | 自动拼接 | 回调地址；未填时自动基于 `XCAD_PUBLIC_ORIGIN`（或合法 `Host`）拼接 `/api/v1/auth/sso/callback` |
| `XCAD_SSO_CA_CERT_PATH` | 否 | 内置 `webpki-roots` | 企业内网私有 CA 根证书 PEM 路径（如 `/etc/ssl/certs/corp-root-ca.pem`），会在内置 `webpki-roots` 基础上追加信任 |
| `XCAD_OUTBOUND_TLS_COMPAT` | 否 | `modern` | 出站 HTTPS（SSO 后端换取 Token/UserInfo 及 OpenAPI Webhook）TLS 兼容开关：`modern`（默认，仅允许 TLS 1.3 并优先 `X25519MLKEM768`）；`tls12`（受控信创/老旧政企内网兼容模式，允许 TLS 1.3 + TLS 1.2 及经典 ECDHE `[X25519, SECP256R1, SECP384R1]`，规避老旧 IAM/网关不支持 TLS 1.3 或丢弃超大后量子 ClientHello 问题）；非法取值启动时安全失败关闭 |
| `XCAD_SSO_TOKEN_TTL_SECS` | 否 | `28800` | 签发的本地 `v2.` Token 有效期（秒，默认 8 小时） |
| `XCAD_SSO_LOGOUT_URL` | 否 | 空 | 可选，用户点击顶栏“退出登录”后跳转的企业单点登出 URL |
| `XCAD_SSO_SUB_CLAIM` | 否 | `sub` | 映射为用户唯一标识 `sub` 的 Claim 字段名 |
| `XCAD_SSO_NAME_CLAIM` | 否 | `name` | 映射为显示名的 Claim 字段名（缺失时自动依次回退 `preferred_username` / `nickname` / `email`） |
| `XCAD_SSO_ROLE_LABEL_CLAIM` | 否 | 空 | **仅用于顶栏身份胶囊展示**的职务/头衔 Claim（如 `title`），映射至 `role_label`，不参与服务端鉴权 |
| `XCAD_SSO_CAPABILITIES_CLAIM` | 否 | `xcad_capabilities` | 若企业 IAM 直接下发原子能力数组，直接解析并合并至最终 `CapabilitySet` |
| `XCAD_SSO_GROUP_CLAIM` | 否 | `groups` | 读取企业 IAM 用户组/部门/角色标签列表的 Claim 字段名（配合 `XCAD_SSO_CAPABILITY_MAP` 使用） |
| `XCAD_SSO_CAPABILITY_MAP` | 否 | 空 | **分号分隔**的 `IAM组值=原子能力集` 映射规则；支持 `*`（全部 9 项）、`workbench`（8 项业务能力）或逗号分隔的原子能力名，**多组命中自动取并集** |
| `XCAD_SSO_DEFAULT_CAPABILITIES` | 否 | `workbench` | 未命中任何映射组时的兜底能力集；设为 `drawing:read` 表示默认只读，设为空 `""` 表示未命中映射组即返回 `403` 拒绝登录 |

> [!IMPORTANT]
> **后端出站 TLS 策略与老旧政企 IAM 兼容开关（`XCAD_OUTBOUND_TLS_COMPAT`）**：`xcad-server` 访问企业 IAM 的 Token（`XCAD_SSO_TOKEN_URL`）、UserInfo（`XCAD_SSO_USERINFO_URL`）及 OpenAPI Webhook HTTPS 端点时，默认（`XCAD_OUTBOUND_TLS_COMPAT=modern`）严格执行 **TLS 1.3-only（禁用 TLS 1.2）** 并优先协商抗量子混合密钥交换 `X25519MLKEM768`（回退顺序 `[X25519MLKEM768, X25519, SECP256R1, SECP384R1]`）。若政企/信创内网现役老旧 IAM 或安全网关最高仅支持 TLS 1.2 或对超大后量子 ClientHello 报 `RST`，可在 `.env` 中显式设置 **`XCAD_OUTBOUND_TLS_COMPAT=tls12`** 以启用受控兼容模式（允许 `TLS 1.3 + TLS 1.2` 及经典 ECDHE `[X25519, SECP256R1, SECP384R1]`）；非法取值会在启动期 fail-closed 阻断。

> [!WARNING]
> **防提权安全不变式**：`XCAD_SSO_DEFAULT_CAPABILITIES` 在解析时**会自动强制剥离 `system:admin`**。第 9 项管理权限 `system:admin` 仅能通过 `XCAD_SSO_CAPABILITY_MAP` 显式授权给指定管理组，或由 `XCAD_SSO_CAPABILITIES_CLAIM` 显式直传。

##### 规则映射解析示例

假设 `.env` 配置如下：

```dotenv
XCAD_SSO_GROUP_CLAIM=groups
XCAD_SSO_CAPABILITY_MAP=cad-admins=*;cad-reviewers=workbench;cad-archive=drawing:read,drawing:export
XCAD_SSO_DEFAULT_CAPABILITIES=drawing:read
```

- 用户属于 `["cad-admins"]` -> 获得全部 9 项能力（含 `system:admin`）；
- 用户同时属于 `["cad-archive", "design-team"]` -> 命中 `cad-archive` 获得 `drawing:read` + `drawing:export`（忽略未配置的组）；
- 用户属于 `["general-staff"]`（未命中任何规则）-> 获得兜底 `drawing:read` 只读权限；若 `XCAD_SSO_DEFAULT_CAPABILITIES=` 留空，则返回 `403 Forbidden` 拒绝进入工作台。

##### Keycloak 配置示例（`.env`）

```dotenv
XCAD_AUTH_MODE=bearer
XCAD_AUTH_SECRET=<64位十六进制随机密钥>
XCAD_PUBLIC_ORIGIN=https://cad.example.com
XCAD_ALLOWED_HOSTS=cad.example.com

XCAD_SSO_AUTH_URL=https://iam.example.com/realms/corp/protocol/openid-connect/auth
XCAD_SSO_TOKEN_URL=https://iam.example.com/realms/corp/protocol/openid-connect/token
XCAD_SSO_USERINFO_URL=https://iam.example.com/realms/corp/protocol/openid-connect/userinfo
XCAD_SSO_CLIENT_ID=xcad-web
XCAD_SSO_CLIENT_SECRET=<Keycloak Client Secret>
XCAD_SSO_SCOPES=openid profile email groups
XCAD_SSO_REDIRECT_URI=https://cad.example.com/api/v1/auth/sso/callback
XCAD_SSO_LOGOUT_URL=https://iam.example.com/realms/corp/protocol/openid-connect/logout

XCAD_SSO_GROUP_CLAIM=groups
XCAD_SSO_ROLE_LABEL_CLAIM=title
XCAD_SSO_CAPABILITY_MAP=/cad-admins=*;/cad-reviewers=workbench;/cad-viewers=drawing:read,drawing:export
XCAD_SSO_DEFAULT_CAPABILITIES=drawing:read
```

##### Casdoor / 企业自建 OIDC 配置示例（`.env`）

```dotenv
XCAD_AUTH_MODE=bearer
XCAD_AUTH_SECRET=<64位十六进制随机密钥>
XCAD_PUBLIC_ORIGIN=https://cad.example.com
XCAD_ALLOWED_HOSTS=cad.example.com

XCAD_SSO_AUTH_URL=https://iam.example.com/login/oauth/authorize
XCAD_SSO_TOKEN_URL=https://iam.example.com/api/login/oauth/access_token
XCAD_SSO_USERINFO_URL=https://iam.example.com/api/userinfo
XCAD_SSO_CLIENT_ID=<Casdoor Client ID>
XCAD_SSO_CLIENT_SECRET=<Casdoor Client Secret>
XCAD_SSO_SCOPES=openid profile
XCAD_SSO_CA_CERT_PATH=/etc/ssl/certs/corp-root-ca.pem

# 企业自建 IAM 若直接下发原子能力列表，可搭配 XCAD_SSO_CAPABILITIES_CLAIM
XCAD_SSO_CAPABILITIES_CLAIM=xcad_capabilities
XCAD_SSO_GROUP_CLAIM=roles
XCAD_SSO_CAPABILITY_MAP=cad_admin=*;cad_engineer=workbench;cad_guest=drawing:read
XCAD_SSO_DEFAULT_CAPABILITIES=
```

在企业 IAM 控制台中，请将 **回调地址（Redirect URI）** 精确登记为：

```text
https://cad.example.com/api/v1/auth/sso/callback
```

#### 模式二：轻量外部 SSO 桥接跳转（`XCAD_SSO_LOGIN_URL`）

当企业已有统一的登录门户、CAS 网关或内部认证中心（未提供标准 OIDC 或希望由网关自主签发 `v2.` Token）时，配置外部桥接参数（**仅在未配置内置 OIDC 端点时生效**）：

```dotenv
XCAD_AUTH_MODE=bearer
XCAD_AUTH_SECRET=<与企业认证网关共享的同一密钥>
XCAD_PUBLIC_ORIGIN=https://cad.example.com
XCAD_ALLOWED_HOSTS=cad.example.com

# 企业门户 SSO 桥接登录入口与可选登出入口
XCAD_SSO_LOGIN_URL=https://erp.example.com/sso/xcad-login
XCAD_SSO_LOGOUT_URL=https://erp.example.com/sso/logout
```

**协议交互规范**：

1. **发起登录**：`@xcad/web` 在独立顶层窗口检测到无有效凭证（或运行中 `401` 过期）时，生成随机十六进制防伪值 `state` 存入 `sessionStorage`（键 `xcad.sso.expected_state`），然后重定向至：
   ```text
   https://erp.example.com/sso/xcad-login?redirect_uri=https%3A%2F%2Fcad.example.com%2F%3FdocId%3Ddoc_1&state=<随机hex>
   ```
2. **认证回跳**：企业网关完成认证后，使用共享的 `XCAD_AUTH_SECRET`（及派生密钥 `SHA-256("xcad-bearer-v2-key\0" || secret)`）签发短期 `v2.` Token，并将浏览器 `302` 重定向回 `redirect_uri` 且**通过 URL Fragment 携带参数**：
   ```text
   https://cad.example.com/?docId=doc_1#xcad_token=<v2_token>&state=<原样透传state>
   ```
   > 必须原样透传 `state` 且使用 `#` Fragment（避免 Token 进入服务器访问日志与 `Referer` 头）。
3. **前端核验与擦除**：`@xcad/web` 同步读取 hash，校验 `state === sessionStorage['xcad.sso.expected_state']`（不一致或缺失时判定为 Login CSRF 并拒绝写入），随后立即调用 `history.replaceState` 擦除地址栏 `#...` Fragment，将 Token 写入 `sessionStorage`（`xcad.sso.bearer_token`）并直达原目标图纸。
4. **单点退出**：用户点击顶栏身份胶囊中的 **退出登录**，前端清除本地 `sessionStorage` 凭证并断开 WebSocket 协同连接；若配置了 `XCAD_SSO_LOGOUT_URL`，则浏览器重定向至该地址完成单点登出，否则停留在安全已退出卡片并显示 **重新单点登录** 按钮。
5. **嵌入与分享隔离**：当页面位于 `<iframe>` 内（`window.self !== window.top`）或 URL 携带 `?parentOrigin=` / `?share=` 参数时，独立 SSO 自动跳转逻辑**完全不激活**，确保不影响业务系统 `XCadEmbedBridge` 集成与只读分享链接。

---

## 6. 外部 Nginx HTTPS 反向代理、数据热备、版本平滑升级与故障排查

### 6.1 外部 Nginx HTTPS 反向代理参考配置

生产对外发布强烈建议在 `xcad-server` 前置 Nginx 终止 HTTPS（默认**仅允许 TLS 1.3** 并优先协商抗量子混合密钥交换 `X25519MLKEM768`，与 `xcad-server` 后端 Webhook / SSO 出站 TLS 策略保持一致），同时将 `xcad-server` 的 `XCAD_ADDR` 绑定至回环 `127.0.0.1:8090`（Docker 场景映射为 `127.0.0.1:8090:8090`），并在 `.env` 中配置 `XCAD_PUBLIC_ORIGIN=https://cad.example.com`。

随包模板位于 `config/nginx-https.conf.example`：

```nginx
map $http_upgrade $connection_upgrade {
    default upgrade;
    ''      close;
}

upstream xcad_backend {
    server 127.0.0.1:8090;
    keepalive 32;
}

server {
    listen 80;
    server_name cad.example.com;
    return 301 https://$host$request_uri;
}

server {
    listen 443 ssl;
    http2 on;
    server_name cad.example.com;

    ssl_certificate     /etc/nginx/certs/cad.example.com.fullchain.pem;
    ssl_certificate_key /etc/nginx/certs/cad.example.com.key;

    # 仅允许 TLS 1.3（已禁用 TLS 1.2）；优先抗量子混合密钥交换 X25519MLKEM768
    # 需 Nginx >= 1.19.4（http2 on; 需 >= 1.25.1，旧版 1.19.4–1.25.0 可改用 listen 443 ssl http2;）且链接 OpenSSL >= 3.5
    ssl_protocols       TLSv1.3;
    ssl_conf_command    Ciphersuites TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256;
    ssl_conf_command    Groups "X25519MLKEM768 / X25519:secp256r1:secp384r1";
    ssl_session_cache   shared:SSL:10m;
    ssl_session_timeout 10m;

    # 支持超大型 DWG / 图纸包上传（按企业实际需求调整）；关闭请求体落盘缓冲避免与后端二次磁盘 I/O
    client_max_body_size 512m;
    proxy_request_buffering off;
    proxy_read_timeout 300s;
    proxy_send_timeout 300s;

    # 协同批注 WebSocket 长连接升级
    location /ws/v1/collab {
        proxy_pass http://xcad_backend;
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $connection_upgrade;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_buffering off;
        proxy_read_timeout 3600s;
    }

    # 主工作台、OpenAPI、REST 与 XCadSDK.js 静态托管（关闭缓冲以获得最低 XCF1 首屏延迟）
    location / {
        proxy_pass http://xcad_backend;
        proxy_http_version 1.1;
        proxy_set_header Connection "";
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_buffering off;
    }
}
```

> [!IMPORTANT]
> **入站 TLS 1.3 + 抗量子混合密钥交换要求与遗留例外边界**
> - **版本要求**：上述配置依赖 `ssl_conf_command`（需 **Nginx `>= 1.19.4`**；`http2 on;` 需 **Nginx `>= 1.25.1`**，若为 `1.19.4–1.25.0` 可改回 `listen 443 ssl http2;`）以及 **OpenSSL `>= 3.5`**（提供 `X25519MLKEM768` 与 `/` 分组元组语法，使服务端在客户端仅预测古典 `X25519` KeyShare 时也能通过 HelloRetryRequest 升级至抗量子混合密钥交换）。上线前可通过 `nginx -V`、`nginx -t` 及（在匹配 OpenSSL `>= 3.5` CLI 的环境中）`openssl list -tls1_3 -tls-groups` 确认。
> - **默认拒绝 TLS 1.2**：默认模板刻意移除仅作用于 TLS 1.2 及以下的 `ssl_ciphers` 并仅启用 `TLSv1.3`，**仅支持 TLS 1.2 的客户端将被直接拒绝**（返回 `protocol_version` 告警），防止降级与“先截获后解密（Harvest Now, Decrypt Later）”攻击窃取敏感工程图纸会话。
> - **仅限审批的遗留例外（默认关闭）**：若极少数受限内网老旧客户端短期内无法升级至 TLS 1.3，**切勿修改默认生产模板**；仅可在独立隔离的过渡域名或代理实例上作为经安全审批且有下线期限的显式例外（opt-in），按 **CNSA 1.0** 算法基线完整配置：`ssl_protocols TLSv1.2 TLSv1.3;`、`ssl_ciphers ECDHE-ECDSA-AES256-GCM-SHA384:ECDHE-RSA-AES256-GCM-SHA384;`、`ssl_prefer_server_ciphers on;` 及 `ssl_conf_command Groups "X25519MLKEM768 / secp384r1";`（并按 CNSA 1.0 配套 ECDSA P-384 或 RSA `>= 3072` 位证书；现代客户端仍优先协商 TLS 1.3 + `X25519MLKEM768`，而 TLS 1.2 严格收敛至 P-384 ECDHE + AES-256-GCM），待老旧终端升级后立即恢复纯 TLS 1.3。

### 6.2 `XCAD_DATA_DIR` 数据热备与恢复

`XCAD_DATA_DIR` 内包含两类核心持久化数据：
1. **SQLite 元数据库**（`xcad_meta.sqlite3` 及其 `-wal`、`-shm` 文件）：图纸索引、版本记录、批注、书签、分享票据与转换任务元数据；
2. **`64 MiB` XCPK Pack 分卷与源图纸文件**：矢量 `XCF1` 数据块与原始图纸归档。

> [!WARNING]
> **切勿在运行中直接 `cp` 正在写入的 SQLite 主文件而忽略 `-wal`**，这可能导致备份库不一致。请使用 `sqlite3 .backup` 在线热备（或先停机后整目录快照）。

```bash
#!/usr/bin/env bash
set -euo pipefail

# 示例：Linux 每日凌晨在线热备脚本（假设 XCAD_DATA_DIR=/var/lib/xcad/data）
BACKUP_DIR="/var/backups/xcad/$(date +%F)"
mkdir -p "$BACKUP_DIR"

# 1. SQLite 在线一致性热备（不锁读、安全捕获 WAL）
sqlite3 /var/lib/xcad/data/xcad_meta.sqlite3 ".backup '${BACKUP_DIR}/xcad_meta.sqlite3'"

# 2. 增量同步 Pack 分卷与源图纸（仅新增/不可变块）
rsync -a --exclude='xcad_meta.sqlite3*' \
  /var/lib/xcad/data/ "${BACKUP_DIR}/files/"

# 3. 备份环境变量配置（含 XCAD_AUTH_SECRET，请严格控制权限 0600）
install -m 0600 /opt/xcad/.env "${BACKUP_DIR}/.env.bak"
```

**恢复步骤**：先停止 `xcad-server` -> 将备份的 `xcad_meta.sqlite3` 与 `files/` 还原至 `XCAD_DATA_DIR`（若此前存在旧的 `xcad_meta.sqlite3-wal` / `xcad_meta.sqlite3-shm`，须先删除旧 WAL 文件避免重放污染）-> 校验属主（Docker 需 `chown -R 10001:10001`）-> 启动服务并执行 `--healthcheck`。

### 6.3 版本平滑升级与回滚

升级全程**保留原有 `data/` 与 `.env` 不被覆盖**：

#### Linux 正式包升级与回滚

```bash
# 1. 停止当前服务
sudo systemctl stop xcad   # 或 /opt/xcad/scripts/stop.sh

# 2. 备份当前运行目录（不含大体积 data/，并单独快照 DB）
sudo cp -a /opt/xcad /opt/xcad.bak.$(date +%Y%m%d%H%M)

# 3. 解压新版包至临时目录，仅覆盖程序、静态资源、资产与脚本，严禁覆盖 .env 与 data/
mkdir -p /tmp/xcad-new
tar -xzf xcad-v0.2.0-linux-x86_64.tar.gz --strip-components=1 -C /tmp/xcad-new
sudo cp -a /tmp/xcad-new/xcad-server /tmp/xcad-new/web-dist /tmp/xcad-new/assets \
           /tmp/xcad-new/scripts /tmp/xcad-new/config /tmp/xcad-new/LICENSE \
           /tmp/xcad-new/BUILD_INFO.json /opt/xcad/
rm -rf /tmp/xcad-new

# 4. 启动并验证新版本与健康状态
sudo systemctl start xcad
/opt/xcad/xcad-server --version
/opt/xcad/xcad-server --healthcheck

# —— 若需回滚 ——
# sudo systemctl stop xcad
# 还原旧版 xcad-server、web-dist、assets、scripts（必要时同步还原升级前 DB 快照）
# sudo systemctl start xcad
```

#### Docker 部署升级与回滚

```bash
# 离线场景先导入新镜像压缩包：
# docker load -i images/xcad-v0.2.0-amd64.tar.gz

# 1. 修改 .env 中的 XCAD_IMAGE=xcad:v0.2.0-amd64
# 2. 滚动重建容器（xcad_data 命名卷自动保留）
docker compose up -d
docker compose ps

# —— 若需回滚 ——
# 将 .env 中 XCAD_IMAGE 改回旧版本 Tag（如 xcad:v0.1.0-amd64）后再次执行：
# docker compose up -d
```

### 6.4 常见故障排查速查表

| 现象 / 错误码 | 常见原因 | 排查与解决步骤 |
| :--- | :--- | :--- |
| **`403 forbidden_host`** | 浏览器通过域名访问，但该域名未加入 `XCAD_ALLOWED_HOSTS`（`open` 模式默认校验 Host 防 DNS Rebinding） | 将访问域名及非标准端口（如 `cad.example.com,cad.example.com:8090`）写入 `.env` 的 `XCAD_ALLOWED_HOSTS` 并重启服务；或核对 Nginx 是否正确传递 `proxy_set_header Host $host;`。 |
| **启动报错拒绝 `open` 模式** | `XCAD_AUTH_MODE=open` 且监听 `0.0.0.0` 非回环地址，未设置 `XCAD_ALLOW_INSECURE_OPEN=1` | 评估/内网直连请补齐 `XCAD_ALLOW_INSECURE_OPEN=1`；生产环境请切换 `XCAD_AUTH_MODE=bearer` 并配置 `>= 16` 字节的 `XCAD_AUTH_SECRET`。 |
| **启动报错 `bearer` 缺少密钥** | `XCAD_AUTH_MODE=bearer` 但 `XCAD_AUTH_SECRET` 为空或不足 16 字节 | 使用 `openssl rand -hex 32` 或 `start.sh --generate-bearer-secret` 生成强密钥写入 `.env`。 |
| **跨域 API / 字体 / SDK 报错 `CORS` 或 `403`** | 业务系统源未列入 `XCAD_CORS_ALLOWED_ORIGINS` 或 `XCAD_EMBED_ALLOWED_ORIGINS` | 精确配置 `协议://域名[:端口]`（注意无末尾 `/`），例如 `https://erp.example.com`。 |
| **集成模式转换报错 `400 ssrf_blocked` 或收不到 Webhook** | ① `notifyUrl` 指向内网/宿主机地址但未列入 `XCAD_OPENAPI_ALLOWED_HOSTS`；② Docker 容器内无法通过 `127.0.0.1` 访问宿主机上的业务服务 | 在 `.env` 配置 `XCAD_OPENAPI_ALLOWED_HOSTS=erp.example.com,host.docker.internal:8095`（或内网环境显式开启 `XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY=1`）；宿主机侧联调服务需显式监听 `0.0.0.0`（如 `XCAD_MOCK_HOST_BIND=0.0.0.0 pnpm dev:mock-host`）并使用 `http://host.docker.internal:<端口>` 作为 `notifyUrl`（或省略 `notifyUrl` 改用 `GET /openapi/v1/conversions/{jobId}` 轮询状态）。 |
| **WebSocket `/ws/v1/collab` 断连或 `403`** | 反向代理缺失 Upgrade 头，或浏览器 `Origin` 与 `XCAD_PUBLIC_ORIGIN` / `XCAD_CORS_ALLOWED_ORIGINS` 不一致 | 检查 Nginx `Upgrade`/`Connection` 头与 `proxy_read_timeout 3600s`；核对 `.env` 中 `XCAD_PUBLIC_ORIGIN=https://cad.example.com`。 |
| **SSO 回调报错 `state_mismatch` / 401** | ① 外部桥接未原样透传 `state`；② 浏览器跨协议跳转导致 `HttpOnly` Cookie 丢失；③ 回调 URL 未登记至 IAM | 核对 IAM Redirect URI 与 `XCAD_SSO_REDIRECT_URI` 完全一致；统一使用 `https://` 与 `XCAD_PUBLIC_ORIGIN`；外部桥接确保回跳 `#xcad_token=...&state=...`。 |
| **SSO 登录后页面显示无权限（403）或重复提示错误** | ① `XCAD_SSO_GROUP_CLAIM` 与 `XCAD_SSO_CAPABILITY_MAP` 未匹配到任何组且 `XCAD_SSO_DEFAULT_CAPABILITIES` 为空；② IAM Token/UserInfo 换取失败（内网自签证书未信任）；③ IAM 的 Token 或 UserInfo HTTPS 端点仅支持 TLS 1.2（不支持 TLS 1.3） | 检查 `journalctl -u xcad` / `docker compose logs` 中的 SSO 报错详情；内网自签 IAM 证书请挂载并在 `.env` 配置 `XCAD_SSO_CA_CERT_PATH`；若日志提示端点必须支持 TLS 1.3，请在企业 IdP / 反代侧为 Token 与 UserInfo 端点启用 TLS 1.3（xCAD 后端禁用 TLS 1.2）；错误状态下前端会自动暂停重定向防止死循环，修复后点击 **重新单点登录**。 |
| **大文件上传返回 `413 Payload Too Large`** | 前置 Nginx `client_max_body_size` 默认仅 `1m` | 在 Nginx `server` 段增加 `client_max_body_size 512m;` 并 `nginx -s reload`。 |
| **Docker 容器提示权限拒绝（Permission denied）** | 宿主机 bind mount 目录属主不是 `10001:10001` | 在宿主机执行 `sudo chown -R 10001:10001 /var/lib/xcad/data` 后执行 `docker compose restart`。 |
| **脱离安装目录启动找不到页面或字体** | 旧脚本手动更改了非标准路径且未配置目录变量 | 使用包内 `scripts/start.sh`（或 `start.ps1`），或在环境变量中显式指定 `XCAD_STATIC_DIR` 与 `XCAD_ASSETS_DIR`。 |
