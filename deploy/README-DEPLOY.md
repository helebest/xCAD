# xCAD 现场离线部署与运维速查手册

本包为 **xCAD** 自包含正式交付件，默认采用 **All-in-One 单端口（`8090`）** 托管模式，无 Node.js 或外部数据库依赖。

---

## 1. Linux 正式发行包部署（`.tar.gz`）

```bash
tar -xzf xcad-v<version>-linux-<arch>.tar.gz -C /opt
cd /opt/xcad-v<version>-linux-<arch>

# 一键初始化 .env 并后台启动（自动探活）
./scripts/start.sh

# 查看运行状态与健康探针
./scripts/status.sh

# 优雅停止
./scripts/stop.sh

# 注册为 systemd 开机自启服务（推荐生产环境）
sudo ./scripts/install-systemd.sh
```

---

## 2. Windows Server 正式发行包部署（`.zip`）

解压至目标目录（如 `D:\xcad\xcad-v<version>-windows-x86_64`），以 PowerShell 运行：

```powershell
Set-Location D:\xcad\xcad-v<version>-windows-x86_64

# 一键初始化 .env 并后台启动（自动探活）
.\scripts\start.ps1

# 查看状态
.\scripts\status.ps1

# 停止服务
.\scripts\stop.ps1

# 以管理员权限注册 Windows 原生开机自启计划任务（无需第三方服务包装程序）
.\scripts\install-service-task.ps1
```

---

## 3. 无外网离线 Docker 部署包（`xcad-docker-v<version>-<arch>.tar.gz`）

将压缩包拷入目标服务器后解压运行：

- **Linux 宿主机**：
  ```bash
  tar -xzf xcad-docker-v<version>-<arch>.tar.gz -C /opt
  cd /opt/xcad-docker-v<version>-<arch>
  ./deploy.sh
  ```
- **Windows 宿主机**：
  ```powershell
  .\deploy.ps1
  ```

---

## 4. 切换生产 `bearer` 强鉴权与企业 IAM 单点登录（SSO）

默认开箱配置为内网直连模式（`XCAD_AUTH_MODE=open`、`XCAD_ALLOW_INSECURE_OPEN=1`）。生产环境或对接业务系统时：

1. 生成 256 位随机密钥并切换至 `bearer` 模式：
   - **原生正式发行包（Linux）**：`./scripts/start.sh --generate-bearer-secret`
   - **原生正式发行包（Windows）**：`.\scripts\start.ps1 -GenerateBearerSecret`
   - **离线 Docker 部署包**：先生成 64 位十六进制密钥（Linux：`openssl rand -hex 32`；Windows PowerShell：`$b=New-Object byte[] 32; [System.Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($b); -join ($b|ForEach-Object{$_.ToString('x2')})`），再编辑 `.env` 设置 `XCAD_AUTH_MODE=bearer`、`XCAD_ALLOW_INSECURE_OPEN=0` 与 `XCAD_AUTH_SECRET=<密钥>`，最后重新执行 `./deploy.sh`（或 `.\deploy.ps1`）。
2. 按需编辑 `.env`：
   - **独立工作台直连企业 IAM（内置 OAuth2 / OIDC）**：填写 `XCAD_SSO_AUTH_URL`、`XCAD_SSO_TOKEN_URL`、`XCAD_SSO_CLIENT_ID`、`XCAD_SSO_CLIENT_SECRET` 及 `XCAD_SSO_GROUP_CLAIM` / `XCAD_SSO_CAPABILITY_MAP`；
   - **外部 SSO 桥接**：填写 `XCAD_SSO_LOGIN_URL` 与可选 `XCAD_SSO_LOGOUT_URL`；
   - **业务系统集成（SDK / iframe / OpenAPI）**：配置 `XCAD_CORS_ALLOWED_ORIGINS`、`XCAD_EMBED_ALLOWED_ORIGINS`、`XCAD_OPENAPI_ALLOWED_HOSTS`；
   - **前置 HTTPS 反向代理**：参考 `config/nginx-https.conf.example`（默认仅启用 **TLS 1.3** 并优先抗量子混合密钥交换 `X25519MLKEM768`，拒绝仅支持 TLS 1.2 的客户端；需 Nginx `>= 1.19.4`、`http2 on;` 需 `>= 1.25.1` 且链接 OpenSSL `>= 3.5`），同时将外网域名写入 `.env` 的 `XCAD_ALLOWED_HOSTS` 与 `XCAD_PUBLIC_ORIGIN`。
3. 重启服务生效。

---

## 5. 数据持久化、备份与平滑升级

- **裸机包**：持久化数据位于安装目录下的 `data/`（或 `.env` 中自定义的 `XCAD_DATA_DIR`，建议独立至 `/var/lib/xcad/data` 或 `D:\xcad\data`）。
- **Docker**：默认挂载命名卷 `xcad_data:/var/lib/xcad/data`。
- **备份建议**：先停机或通过 SQLite 在线备份同时保存 `data/` 下的 `xcad_meta.sqlite3`（含 `-wal`/`-shm`）与 Pack 分卷文件。
- **版本溯源**：运行 `./xcad-server --version` 或查看包内 `BUILD_INFO.json`。
