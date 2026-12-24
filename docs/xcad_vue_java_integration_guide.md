# xCAD 外部系统接入指南（Vue 3 前端 + Java Spring Boot 3 后端）

> **适用对象**：使用 **Vue 3**（前端）与 **Java 17+ / Spring Boot 3**（后端）的工程审图、OA、PLM、档案或项目管理平台研发团队。  
> **架构定位**：本文基于 **模式 A（无状态单文件 `XCadSDK.js` + 异步 OpenAPI 转换服务）** 编写——由业务方 Java 后端与对象存储托管 `.xcf` 图纸文件与批注数据表，前端仅需零依赖引入 `<xCADOrigin>/statics/XCadSDK.js` 即可在浏览器内完成 2D CAD 图纸浏览、多布局切换、精密测量及 17 类批注的创建、回显、修改与删除。  
> 如需了解底层 `XCF1` 二进制规范、SSRF 策略或模式 B（`iframe` 托管嵌入），请参阅 [xCAD 外部系统集成技术规范](./xcad_external_integration_spec.md)。

---

## 0. 能力对照清单

| 业务接入诉求 | 对应交付形态 | 核心接口 / SDK 入口 |
| :--- | :--- | :--- |
| **后端：DWG 图纸上传（解析成功后返回文件 ID）** | Java 后端代理上传至 `xcad-server`，异步解析完成后拉取独立 `.xcf` 落盘/入库并返回业务 `fileId` | `POST /openapi/v1/conversions` + `notifyUrl` Webhook（或轮询 `GET /openapi/v1/conversions/{jobId}`）+ `GET /openapi/v1/conversions/{jobId}/artifacts/{artifactId}` |
| **前端 1：DWG 图纸浏览与多布局切换** | 零依赖单文件 `/statics/XCadSDK.js`（内置 WASM 与 Blob Worker、默认流式加载进度条 `autoRenderTips`、失败持久错误提示、左下角 `$UCSICON` 坐标轴/三角板） | `await sdk.render(xcfUrl, { fileId })` + `sdk.on('changeLayout', ...)` |
| **前端 2：批注创建** | 交互式绘制 17 类批注（文字、引线、云线审阅、矩形、圆、折线、印章、照片钉等），失败自动回滚 | `sdk.on('annotationChange', ({ action: 'add', data }) => ...)` + `sdk.annotations.showIncrement(saved)` / `deleteAnnotation(localId)` |
| **前端 3：批注回显** | 按 `fileId` + `layoutGlobalName` 从 Java 业务库拉取批注列表，静默渲染（零循环回调，支持 Vue `ref`/`reactive`） | `sdk.annotations.show(list)` |
| **前端 4：批注修改与删除** | 交互选中删除（`Delete`/`Backspace` 或悬浮胶囊）、夹点拖拽修改及业务侧主动删除 + 权限门禁 | `allowAnnotationModify` + `sdk.annotations.canSelectAnnotation` + `sdk.on('annotationChange', ({ action: 'modify' \| 'delete', data }) => ...)` + `sdk.annotations.deleteAnnotation(localId)` |

---

## 1. 模式 A 总体集成拓扑与时序

在模式 A 下，`xcad-server` 仅作为**内网 CAD 解析与转换引擎 + `XCadSDK.js` 静态脚本分发节点**；业务方前端在运行期不直接读写 `xcad-server` 业务数据（初始化 SDK 时设置 `apiHost: ''`，运行期对 `xcad-server` 发出 `0` 个 API 请求），所有权限校验、文件存储和批注数据表均归业务方 Java 系统自主掌控。

```mermaid
sequenceDiagram
    autonumber
    participant Vue as 业务前端 (Vue 3 + XCadSDK.js)
    participant Java as 业务后端 (Spring Boot 3)
    participant Store as 业务存储 (OSS / MinIO / 磁盘 + MySQL)
    participant XCad as xcad-server (内网转换服务)

    Note over Vue,XCad: 阶段 1：DWG 图纸上传与异步解析（返回业务 fileId）
    Vue->>Java: POST /api/cad/drawings (multipart: file.dwg)
    Java->>Store: 保存原图记录，生成业务 fileId（状态: CONVERTING）
    Java->>XCad: POST /openapi/v1/conversions (Bearer Token, file, scope=all/single, notifyUrl, extData)
    XCad-->>Java: 202 Accepted { jobId, status: "queued" }
    Java-->>Vue: 202 { fileId, jobId, status: "CONVERTING" }

    Note over Java,XCad: 阶段 2：转换完成通知、下载独立 .xcf 并持久化
    XCad->>Java: POST notifyUrl (JSON: ConversionJobDto, 含带 HMAC 签名的 artifacts[].xcfUrl)
    Note right of Java: 亦可定时轮询 GET /openapi/v1/conversions/{jobId} 作为兜底
    Java->>XCad: GET artifacts[].xcfUrl (Bearer 或 ?exp=&sig=)
    XCad-->>Java: 200 OK (.xcf 独立二进制文件)
    Java->>Store: 保存各布局 .xcf 至 OSS/磁盘，更新图纸状态为 READY

    Note over Vue,Store: 阶段 3：Vue 3 加载图纸浏览与多布局切换
    Vue->>XCad: <script src="<xcadOrigin>/statics/XCadSDK.js"> (免鉴权, ETag + Gzip)
    Vue->>Java: GET /api/cad/drawings/{fileId}
    Java-->>Vue: { fileId, fileName, layouts: [{ layoutGlobalName, layoutNickName, xcfUrl }] }
    Vue->>Java: sdk.render(xcfUrl, { fileId }) -> GET /api/cad/files/{key} (支持 Range 206)
    Java-->>Vue: 206 Partial Content / 200 OK (.xcf 流式加载，SDK 自动展示进度条)

    Note over Vue,Store: 阶段 4：批注回显、创建、修改与删除
    Vue->>Java: GET /api/cad/annotations?fileId=...&layoutGlobalName=*Model_Space
    Java-->>Vue: XCadAnnotationEnvelope[]
    Vue->>Vue: sdk.annotations.show(list) (静默回显，0 回调)
    Vue->>Java: annotationChange(add) -> POST /api/cad/annotations
    alt 保存成功
        Java->>Store: 写入 biz_cad_annotation 表并返回 bizAnnotationId
        Java-->>Vue: 201 Created { ...envelope, bizAnnotationId }
        Vue->>Vue: sdk.annotations.showIncrement(saved)
    else 保存失败
        Java-->>Vue: 5xx / 网络异常
        Vue->>Vue: sdk.annotations.deleteAnnotation(data.localId) (无痕回滚)
    end
    Vue->>Java: annotationChange(modify / delete) -> PATCH / DELETE /api/cad/annotations/{bizAnnotationId}
```

---

## 2. 私有化安全部署配置清单（`xcad-server`）

生产环境默认启用 `XCAD_AUTH_MODE=bearer`（**Fail-Closed**：未配置长度 `>= 16` 字节的 `XCAD_AUTH_SECRET` 时服务拒绝启动）。以下为典型内网部署环境变量清单：

| 环境变量 | 生产推荐值 | 说明 |
| :--- | :--- | :--- |
| `XCAD_ADDR` | `127.0.0.1:8090` | 监听地址；建议绑定本机或内网网卡并前置 Nginx/TLS 反向代理 |
| `XCAD_DATA_DIR` | `/var/lib/xcad/data` | `xcad-server` 临时源文件、转换产物包（XCPK）与 SQLite 元数据目录 |
| `XCAD_AUTH_MODE` | `bearer`（默认） | 强鉴权模式；保护 `/api/v1/*` 与 `/openapi/v1/*`。`/statics/XCadSDK.js`、`/openapi/v1/openapi.json`、`/healthz` 自动豁免 |
| `XCAD_AUTH_SECRET` | `>= 32` 字节随机高熵密钥 | 与业务方 Java 后端共享的 HMAC-SHA256 签名密钥，用于签发 v2 Bearer Token 与产物下载签名 |
| `XCAD_OPENAPI_ALLOWED_HOSTS` | `biz-java.internal:8080,10.20.30.40:8080` | **关键配置**：内网 Java Webhook（`notifyUrl`）白名单，支持 `host`、`host:port` 与 `[ipv6]:port`。默认情况下 `xcad-server` 拦截 RFC 1918 私网/回环回调（返回 `400 ssrf_blocked`），且永久硬拦截云元数据 `169.254.169.254` / `100.100.100.200` / `fd00:ec2::254` |
| `XCAD_MAX_CONCURRENCY` | `4`（按 CPU 核数调整） | 最大并发 CAD 矢量化任务数 |
| `XCAD_CORS_ALLOWED_ORIGINS` | `https://cad-biz.example.com` | 仅当浏览器需要直接跨域调用 `xcad-server` API 时配置；模式 A 下 `/statics/XCadSDK.js` 自带 `Access-Control-Allow-Origin: *` 与 `Cross-Origin-Resource-Policy: cross-origin` |
| `XCAD_PUBLIC_ORIGIN` | `https://xcad.example.com` | 置于 Nginx/Caddy TLS 反向代理后时建议显式配置，确保协议一致性校验准确 |
| `XCAD_SDK_UMD_PATH` | `/opt/xcad/statics/XCadSDK.js` | 可选；显式指定构建产物 `XCadSDK.js` 路径（未设置时自动查找 `<XCAD_STATIC_DIR>/statics/XCadSDK.js`） |

> [!WARNING]
> 切勿在生产环境开启 `XCAD_AUTH_MODE=open` 或 `XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY=1`。内网 Webhook 回调请始终通过 `XCAD_OPENAPI_ALLOWED_HOSTS` 精确放行目标 Java 服务的 `host:port`。

示例启动配置（`docker-compose.yml` 片段）：

```yaml
services:
  xcad-server:
    image: registry.internal/xcad-server:latest
    environment:
      XCAD_ADDR: "0.0.0.0:8090"
      XCAD_DATA_DIR: "/data/xcad"
      XCAD_AUTH_MODE: "bearer"
      XCAD_ALLOW_INSECURE_OPEN: "0"
      XCAD_AUTH_SECRET: "${XCAD_AUTH_SECRET}"
      XCAD_OPENAPI_ALLOWED_HOSTS: "biz-java.internal:8080"
      XCAD_MAX_CONCURRENCY: "4"
      XCAD_PUBLIC_ORIGIN: "https://xcad.internal.example.com"
    volumes:
      - xcad_data:/data/xcad
    ports:
      - "127.0.0.1:8090:8090"
```

---

## 3. 后端接入详解（Java 17+ / Spring Boot 3）

### 3.1 服务端 Bearer v2 令牌签发工具

`xcad-server` 在 `XCAD_AUTH_MODE=bearer` 下校验 **v2 结构化 HMAC-SHA256 Bearer 令牌**（与 `crates/xcad-server/src/auth.rs` 完全一致）：

- 派生密钥：`v2Key = SHA-256("xcad-bearer-v2-key\0" || UTF8(XCAD_AUTH_SECRET))`
- 载荷格式：`payload = "v2." + hex(UTF8(claimsJson)) + "." + expUnixSecs`
- 最终令牌：`payload + "." + hex(HMAC_SHA256(v2Key, payload))`
- 权限要求（纯 `capabilities` 模型，已移除旧版 `role` 字段）：
  - `claims.capabilities` 为**必填数组**（缺少该字段会导致反序列化失败并返回 `401`）；`roleLabel` 为可选纯展示字段（`<= 32` 字符，不参与服务端鉴权）。
  - `POST /openapi/v1/conversions` 要求 `docScope` 为 `null` 且包含 `drawing:upload`。
  - `GET /openapi/v1/conversions/{jobId}`（以及不带 `?exp=&sig=` 的产物下载）要求 `docScope` 为 `null` 且包含 `drawing:read` 或 `drawing:upload`。
  - 全部 9 个原子能力值为：`drawing:read`、`drawing:upload`、`drawing:delete`、`drawing:export`、`bookmark:manage`、`annotation:create`、`annotation:reply`、`annotation:manage`、`system:admin`（转换服务推荐最小集：`["drawing:upload"]`；**不要**在转换服务令牌中额外附带 `drawing:read`，否则该无作用域令牌还能列出托管图纸列表）。

```java
package com.example.cad.xcad;

import com.fasterxml.jackson.databind.ObjectMapper;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.time.Instant;
import java.util.HexFormat;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import javax.crypto.Mac;
import javax.crypto.spec.SecretKeySpec;

/**
 * 零外部加密依赖的 xCAD v2 Bearer Token 签发器（Java 17+）。
 */
public final class XCadBearerTokenSigner {
  private static final byte[] V2_KEY_DOMAIN =
      "xcad-bearer-v2-key\0".getBytes(StandardCharsets.UTF_8);
  private static final HexFormat HEX = HexFormat.of();

  private final byte[] derivedV2Key;
  private final ObjectMapper objectMapper;

  public XCadBearerTokenSigner(String sharedSecret, ObjectMapper objectMapper) {
    if (sharedSecret == null || sharedSecret.getBytes(StandardCharsets.UTF_8).length < 16) {
      throw new IllegalArgumentException("XCAD_AUTH_SECRET 长度必须 >= 16 字节");
    }
    this.derivedV2Key = deriveV2Key(sharedSecret.getBytes(StandardCharsets.UTF_8));
    this.objectMapper = objectMapper;
  }

  public String issueServiceToken(
      String sub,
      String displayName,
      List<String> capabilities,
      String roleLabel,
      long ttlSeconds) {
    if (capabilities == null || capabilities.isEmpty()) {
      throw new IllegalArgumentException("capabilities 不能为空");
    }
    try {
      Map<String, Object> claims = new LinkedHashMap<>();
      claims.put("sub", sub);
      claims.put("displayName", displayName);
      if (roleLabel != null && !roleLabel.isBlank()) {
        claims.put("roleLabel", roleLabel); // 可选展示标签（<= 32 字符，不参与鉴权）
      }
      claims.put("capabilities", capabilities);
      claims.put("watermarkEnforced", false);
      claims.put("docScope", null);

      byte[] claimsJson = objectMapper.writeValueAsBytes(claims);
      long expUnixSecs = Instant.now().getEpochSecond() + Math.max(60, ttlSeconds);
      String payload = "v2." + HEX.formatHex(claimsJson) + "." + expUnixSecs;

      Mac mac = Mac.getInstance("HmacSHA256");
      mac.init(new SecretKeySpec(derivedV2Key, "HmacSHA256"));
      String sigHex = HEX.formatHex(mac.doFinal(payload.getBytes(StandardCharsets.UTF_8)));
      return payload + "." + sigHex;
    } catch (Exception e) {
      throw new IllegalStateException("Failed to sign xCAD v2 bearer token", e);
    }
  }

  private static byte[] deriveV2Key(byte[] secretBytes) {
    try {
      MessageDigest digest = MessageDigest.getInstance("SHA-256");
      digest.update(V2_KEY_DOMAIN);
      digest.update(secretBytes);
      return digest.digest();
    } catch (Exception e) {
      throw new IllegalStateException("SHA-256 unavailable", e);
    }
  }
}
```

---

### 3.2 接口 1：DWG 图纸上传、异步转换与产物下载

#### xCAD 转换接口契约速查

- **提交转换任务**：`POST /openapi/v1/conversions`（`multipart/form-data`，返回 `202 Accepted`）
  - `file`（或 `fileStream`）：必填，CAD 图纸文件（`.dwg` / `.dxf` / `.dws` / `.dwt` / `.xcf`，单文件上限 `100 MiB`，整包上限 `256 MiB`）。
  - `images`：可选，多文件字段，随图上传的外部光栅附图（PNG/JPEG/GIF/BMP，单张上限 `32 MiB`）。
  - `scope`：`"single"`（默认，仅转换默认主布局以获得最快首屏）或 `"all"`（一次预转换图纸内全部布局，推荐常规项目使用，避免切布局再等待）。
  - `layout`：可选，当 `scope="single"` 时按布局名称（如 `Layout1`）、全局名（如 `*Paper_Space`）或 `0` 基索引指定目标布局。
  - `includeSearch`：`"true"`（默认，在 `.xcf` 内嵌全文搜索索引）或 `"false"`。
  - `notifyUrl`：可选，转换完成后 `xcad-server` 主动 POST 回调的业务 URL（必须在 `XCAD_OPENAPI_ALLOWED_HOSTS` 内网白名单内，否则同步返回 `400 { "error": "ssrf_blocked" }`）。
  - `extData`：可选，业务透传字符串（上限 `64 KiB`，建议放 JSON，如 `{"fileId":"DRW-2026-001"}`），会在 `202` 响应、轮询结果及 Webhook 回调中原样回传。
- **查询任务状态**：`GET /openapi/v1/conversions/{jobId}`（返回 `200 OK`）
  - `status`：`"queued" | "running" | "succeeded" | "failed"`
  - `artifacts[]`：每个转换成功的布局对应一条记录，包含 `artifactId`、`layoutIndex`、`layoutNickName`、`layoutGlobalName`、`layoutHandleHex`、`isPaper`、`xcfMode`（`"compact"` 或 `"progressive-archive"`）、`encoderVersion`、`primCount`、`byteLen`、`etag`、`xcfUrl`。
- **下载独立 `.xcf` 产物**：`GET <xcadOrigin><artifact.xcfUrl>`
  - 在 `bearer` 模式下，`artifacts[].xcfUrl` 已自动携带 **24 小时有效的 HMAC-SHA256 签名参数** `?exp=<unixSecs>&sig=<hex>`；Java 后端可直接携带 `Authorization: Bearer <token>` 或直接请求带签名的 `xcfUrl` 流式下载。

> [!NOTE]
> **Webhook 回调安全校验说明**：`xcad-server` 发送 Webhook 时以 `POST <notifyUrl>`、`Content-Type: application/json`、`User-Agent: xCAD-Webhook/1.0` 提交 `ConversionJobDto` JSON 载荷（不附带额外自定义签名头），超时 `5,000 ms`、最多跟随 `5` 次非降级重定向、响应读取上限 `64 KiB`。若 `notifyUrl` 使用 `https://`，服务端仅接受公共 CA 信任的 **TLS 1.3** 证书（内网自签证书会握手失败；内网回调可通过 `XCAD_OPENAPI_ALLOWED_HOSTS` 放行 `http://` 地址，或部署受信 CA 的 TLS 1.3 证书）。生产环境建议同时采用两重防护：
> 1. 在提交 `notifyUrl` 时附加每个任务独立的随机密钥参数（如 `https://biz-java.internal:8080/api/cad/webhook/xcad?token=<perJobSecret>`）并校验；
> 2. 收到回调后，使用 Java 服务端 Bearer Token 回查一次 `GET /openapi/v1/conversions/{jobId}` 作为权威状态源，再下载产物落库。

#### Spring Boot 3 DTO 与 `RestClient` 完整示例

```java
package com.example.cad.xcad;

import java.util.List;

public record ConversionLayoutSummaryDto(
    long layoutIndex,
    String layoutNickName,
    String layoutGlobalName,
    String layoutHandleHex,
    boolean isPaper
) {}

public record ConversionArtifactDto(
    String artifactId,
    long layoutIndex,
    String layoutNickName,
    String layoutGlobalName,
    String layoutHandleHex,
    boolean isPaper,
    String xcfMode,          // "compact" | "progressive-archive"
    long encoderVersion,
    long primCount,
    long tileCount,
    long inlineRasterCount,
    long searchRunCount,
    long byteLen,
    String etag,
    String xcfUrl            // 如 /openapi/v1/conversions/{jobId}/artifacts/{artifactId}?exp=...&sig=...
) {}

public record ConversionJobDto(
    String jobId,
    String status,           // "queued" | "running" | "succeeded" | "failed"
    String scope,            // "single" | "all"
    String requestedLayout,
    boolean includeSearch,
    String extData,
    String sourceFilename,
    String sourceFormat,
    String errorMessage,
    long createdAtMs,
    Long startedAtMs,
    Long finishedAtMs,
    List<ConversionLayoutSummaryDto> layouts,
    List<ConversionArtifactDto> artifacts
) {}
```

```java
package com.example.cad.service;

import com.example.cad.xcad.ConversionArtifactDto;
import com.example.cad.xcad.ConversionJobDto;
import com.example.cad.xcad.XCadBearerTokenSigner;
import com.fasterxml.jackson.databind.ObjectMapper;
import java.io.IOException;
import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardCopyOption;
import java.time.Duration;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import org.springframework.beans.factory.annotation.Value;
import org.springframework.core.io.InputStreamResource;
import org.springframework.http.HttpHeaders;
import org.springframework.http.MediaType;
import org.springframework.http.client.MultipartBodyBuilder;
import org.springframework.stereotype.Service;
import org.springframework.web.client.RestClient;
import org.springframework.web.multipart.MultipartFile;

@Service
public class CadConversionService {

  private final RestClient restClient;
  private final XCadBearerTokenSigner tokenSigner;
  private final ObjectMapper objectMapper;
  private final String xcadOrigin;
  private final String selfCallbackBaseUrl;
  private final Path xcfStorageRoot;

  public CadConversionService(
      RestClient.Builder restClientBuilder,
      ObjectMapper objectMapper,
      @Value("${xcad.origin}") String xcadOrigin,
      @Value("${xcad.auth-secret}") String authSecret,
      @Value("${xcad.callback-base-url}") String selfCallbackBaseUrl,
      @Value("${cad.storage.xcf-dir}") Path xcfStorageRoot) {
    this.xcadOrigin = xcadOrigin.replaceAll("/+$", "");
    this.selfCallbackBaseUrl = selfCallbackBaseUrl.replaceAll("/+$", "");
    this.xcfStorageRoot = xcfStorageRoot;
    this.objectMapper = objectMapper;
    this.tokenSigner = new XCadBearerTokenSigner(authSecret, objectMapper);
    this.restClient = restClientBuilder.baseUrl(this.xcadOrigin).build();
  }

  /**
   * 业务接口：接收前端上传的 DWG/DXF，提交至 xCAD 解析并返回业务 fileId。
   * 若业务需要“上传后同步等待解析完成再返回 fileId”，可在提交后调用 pollUntilDone()。
   */
  public ConversionJobDto submitDrawingConversion(
      String bizFileId,
      MultipartFile dwgFile,
      String scope,              // 推荐 "all" 预转全部布局；超大单图可用 "single"
      String requestedLayout,    // 仅 scope="single" 切布局按需转换时传入
      String webhookToken) throws IOException {

    String extData = objectMapper.writeValueAsString(Map.of("fileId", bizFileId));
    String notifyUrl = selfCallbackBaseUrl + "/api/cad/webhook/xcad?token=" + webhookToken;

    MultipartBodyBuilder builder = new MultipartBodyBuilder();
    builder.part("file", new InputStreamResource(dwgFile.getInputStream()) {
      @Override
      public String getFilename() {
        return dwgFile.getOriginalFilename() != null
            ? dwgFile.getOriginalFilename()
            : bizFileId + ".dwg";
      }

      @Override
      public long contentLength() {
        return dwgFile.getSize();
      }
    }).contentType(MediaType.APPLICATION_OCTET_STREAM);

    builder.part("scope", (scope == null || scope.isBlank()) ? "all" : scope);
    if (requestedLayout != null && !requestedLayout.isBlank()) {
      builder.part("layout", requestedLayout);
    }
    builder.part("includeSearch", "true");
    builder.part("notifyUrl", notifyUrl);
    builder.part("extData", extData);

    String bearer = tokenSigner.issueServiceToken(
        "biz-java-svc",
        "Biz Java Service",
        List.of("drawing:upload"),
        "转换服务",
        600);
    return restClient.post()
        .uri("/openapi/v1/conversions")
        .header(HttpHeaders.AUTHORIZATION, "Bearer " + bearer)
        .contentType(MediaType.MULTIPART_FORM_DATA)
        .body(builder.build())
        .retrieve()
        .body(ConversionJobDto.class);
  }

  /**
   * 轮询兜底（亦可用于同步上传接口在超时预算内等待解析就绪并直接返回 fileId）。
   */
  public ConversionJobDto pollUntilDone(String jobId, Duration timeout) throws InterruptedException {
    long deadline = System.currentTimeMillis() + timeout.toMillis();
    while (System.currentTimeMillis() < deadline) {
      ConversionJobDto job = fetchJobStatus(jobId);
      if ("succeeded".equals(job.status()) || "failed".equals(job.status())) {
        return job;
      }
      Thread.sleep(500);
    }
    throw new IllegalStateException("xCAD conversion job timed out: " + jobId);
  }

  public ConversionJobDto fetchJobStatus(String jobId) {
    String bearer = tokenSigner.issueServiceToken(
        "biz-java-svc",
        "Biz Java Service",
        List.of("drawing:upload"),
        "转换服务",
        300);
    return restClient.get()
        .uri("/openapi/v1/conversions/{jobId}", jobId)
        .header(HttpHeaders.AUTHORIZATION, "Bearer " + bearer)
        .retrieve()
        .body(ConversionJobDto.class);
  }

  /**
   * 将转换完成的 .xcf 产物流式下载到业务本地存储（或转存至 MinIO / 阿里云 OSS / S3）。
   */
  public String downloadAndStoreArtifact(String bizFileId, ConversionArtifactDto artifact)
      throws IOException {
    String storageKey = bizFileId + "-" + artifact.layoutIndex() + "-" + UUID.randomUUID() + ".xcf";
    Path target = xcfStorageRoot.resolve(storageKey).normalize();
    if (!target.startsWith(xcfStorageRoot.normalize())) {
      throw new SecurityException("Invalid storage key");
    }
    Files.createDirectories(target.getParent());

    String bearer = tokenSigner.issueServiceToken(
        "biz-java-svc",
        "Biz Java Service",
        List.of("drawing:upload"),
        "转换服务",
        300);
    restClient.get()
        .uri(artifact.xcfUrl()) // 支持相对路径 + ?exp=&sig=
        .header(HttpHeaders.AUTHORIZATION, "Bearer " + bearer)
        .exchange((req, resp) -> {
          if (!resp.getStatusCode().is2xxSuccessful()) {
            throw new IOException("Failed downloading XCF artifact: HTTP " + resp.getStatusCode());
          }
          try (InputStream in = resp.getBody()) {
            Files.copy(in, target, StandardCopyOption.REPLACE_EXISTING);
          }
          return null;
        });
    return storageKey;
  }
}
```

#### Webhook 回调控制器示例

```java
@RestController
@RequestMapping("/api/cad")
public class CadWebhookController {

  private final CadConversionService conversionService;
  private final CadDrawingRepository drawingRepository; // 业务方图纸元数据表

  public CadWebhookController(
      CadConversionService conversionService, CadDrawingRepository drawingRepository) {
    this.conversionService = conversionService;
    this.drawingRepository = drawingRepository;
  }

  @PostMapping("/webhook/xcad")
  public ResponseEntity<Map<String, Object>> onConversionWebhook(
      @RequestParam("token") String webhookToken,
      @RequestBody ConversionJobDto payload) throws IOException {
    // 1. 校验 per-job webhookToken（防伪造回调）
    if (!drawingRepository.verifyJobWebhookToken(payload.jobId(), webhookToken)) {
      return ResponseEntity.status(HttpStatus.FORBIDDEN).body(Map.of("error", "invalid_token"));
    }
    // 2. 以受 Bearer 保护的 GET /openapi/v1/conversions/{jobId} 作为权威状态源
    ConversionJobDto authoritative = conversionService.fetchJobStatus(payload.jobId());
    if ("failed".equals(authoritative.status())) {
      drawingRepository.markFailed(authoritative.jobId(), authoritative.errorMessage());
      return ResponseEntity.ok(Map.of("ok", true));
    }
    if ("succeeded".equals(authoritative.status())) {
      String bizFileId = drawingRepository.findFileIdByJobId(authoritative.jobId());
      for (ConversionArtifactDto art : authoritative.artifacts()) {
        String storageKey = conversionService.downloadAndStoreArtifact(bizFileId, art);
        drawingRepository.upsertLayoutArtifact(bizFileId, art, storageKey);
      }
      drawingRepository.markReady(bizFileId);
    }
    return ResponseEntity.ok(Map.of("ok", true));
  }
}
```

---

### 3.3 接口 2：`.xcf` 文件托管与 `HTTP Range (206 Partial Content)` 规范

- 对于中小图纸（`xcfMode = "compact"`，`<= 300,000` 图元），普通 `200 OK` 即可完整加载。
- 对于超大规模工程图纸（`xcfMode = "progressive-archive"`，`> 300,000` 图元，可达千万图元），`XCadSDK.js` 会首先发出 `Range: bytes=0-65535` 读取子帧目录（`TAG_SUBF`），随后按视口优先级并发拉取 `LOD0` 与可见瓦片（`Range: bytes=<offset>-<end>`），实现秒级首屏亮屏与低内存占用。
- 因此，业务侧托管 `.xcf` 文件的接口或对象存储网关**强烈建议开启 `HTTP Range`（`206 Partial Content`）与 `ETag`**（若不支持 `Range`，SDK 也会自动退化为 `200 OK` `ReadableStream` 流式加载，但无法按视口跳过屏幕外瓦片）。

#### Spring Boot 3 支持 `206 Partial Content` 的 `.xcf` 下载控制器

```java
package com.example.cad.web;

import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import org.springframework.beans.factory.annotation.Value;
import org.springframework.core.io.FileSystemResource;
import org.springframework.core.io.Resource;
import org.springframework.http.CacheControl;
import org.springframework.http.HttpHeaders;
import org.springframework.http.MediaType;
import org.springframework.http.ResponseEntity;
import org.springframework.web.bind.annotation.GetMapping;
import org.springframework.web.bind.annotation.PathVariable;
import org.springframework.web.bind.annotation.RequestMapping;
import org.springframework.web.bind.annotation.RestController;

@RestController
@RequestMapping("/api/cad/files")
public class CadXcfFileController {

  private final Path xcfStorageRoot;

  public CadXcfFileController(@Value("${cad.storage.xcf-dir}") Path xcfStorageRoot) {
    this.xcfStorageRoot = xcfStorageRoot.normalize();
  }

  /**
   * 显式返回 ResponseEntity<Resource>（避免使用 wildcard ResponseEntity<?> 包装 ResourceRegion），
   * 由 Spring MVC 6 / Spring Boot 3 的 ResourceHttpMessageConverter 原生处理
   * 200 OK、206 Partial Content（Range / Content-Range）与 416 Range Not Satisfiable。
   */
  @GetMapping("/{storageKey}")
  public ResponseEntity<Resource> serveXcf(@PathVariable String storageKey) throws IOException {
    // 业务权限校验：确认当前登录用户有权查看该 storageKey 对应的图纸
    Path filePath = xcfStorageRoot.resolve(storageKey).normalize();
    if (!filePath.startsWith(xcfStorageRoot) || !Files.isRegularFile(filePath)) {
      return ResponseEntity.notFound().build();
    }

    Resource resource = new FileSystemResource(filePath);
    long contentLength = resource.contentLength();

    HttpHeaders respHeaders = new HttpHeaders();
    respHeaders.set(HttpHeaders.ACCEPT_RANGES, "bytes");
    respHeaders.setContentType(MediaType.APPLICATION_OCTET_STREAM);
    respHeaders.setCacheControl(CacheControl.noCache().mustRevalidate());

    return ResponseEntity.ok()
        .headers(respHeaders)
        .contentLength(contentLength)
        .body(resource);
  }
}
```

#### Nginx / MinIO 托管要点

- **Nginx**：静态文件默认支持 `Accept-Ranges: bytes`；若前端与静态域跨源，需在 `location /xcf/` 中补充：
  ```nginx
  add_header Access-Control-Allow-Origin "https://cad-biz.example.com" always;
  add_header Access-Control-Allow-Methods "GET, HEAD, OPTIONS" always;
  add_header Access-Control-Allow-Headers "Range, Authorization, Content-Type" always;
  add_header Access-Control-Expose-Headers "Accept-Ranges, Content-Range, Content-Length, ETag" always;
  ```
- **MinIO / 阿里云 OSS / AWS S3**：签发预签名 `GET` URL 即可原生支持 `206 Partial Content`，同时请在 Bucket CORS 规则的 `ExposeHeader` 中放行 `Accept-Ranges`、`Content-Range`、`Content-Length`、`ETag`。

---

### 3.4 接口 3：业务侧批注持久化表结构与 CRUD 接口规范

`XCadSDK.js` 产生的每条批注都是中立的 `XCadAnnotationEnvelope` JSON 对象：
- 坐标为双精度世界坐标（`Float64` WCS，大坐标工程图往返误差 `< 1e-6`）；
- SDK 承诺 **100% 无损透传**任意顶层或 `content.*` 业务扩展字段（例如 `bizAnnotationId`、`issueCode`、`auditStatus`、`authorId`）。

#### 推荐数据库表结构（MySQL 8.0 / PostgreSQL 通用设计）

```sql
CREATE TABLE biz_cad_annotation (
  id                 VARCHAR(64)  PRIMARY KEY COMMENT '业务批注主键 (回写为 bizAnnotationId)',
  file_id            VARCHAR(64)  NOT NULL    COMMENT '业务图纸 fileId',
  local_id           VARCHAR(64)  NOT NULL    COMMENT 'SDK 客户端临时/本地 ID',
  layout_global_name VARCHAR(128) NOT NULL    COMMENT '布局全局名，如 *Model_Space / *Paper_Space',
  layout_name        VARCHAR(128) NOT NULL    COMMENT '布局显示名，如 Model / 布局1',
  kind               VARCHAR(32)  NOT NULL    COMMENT '17 类批注类型 (text/leader-arrow/rev-cloud-leader/photo-pin 等)',
  author_id          VARCHAR(64)  NOT NULL    COMMENT '创建人用户 ID',
  author_name        VARCHAR(128) NOT NULL    COMMENT '创建人姓名',
  envelope_json      JSON         NOT NULL    COMMENT '完整 XCadAnnotationEnvelope 原始 JSON（无损持久化）',
  deleted            TINYINT(1)   NOT NULL DEFAULT 0 COMMENT '逻辑删除标记',
  created_at         TIMESTAMP    NOT NULL DEFAULT CURRENT_TIMESTAMP,
  updated_at         TIMESTAMP    NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP,
  KEY idx_cad_ann_file_layout (file_id, layout_global_name, deleted),
  UNIQUE KEY uk_cad_ann_file_local (file_id, local_id)
);
```

#### 业务侧批注 REST 接口约定（供前端 Vue 组件调用）

| 方法与路径 | 说明 | 请求 / 响应要点 |
| :--- | :--- | :--- |
| `GET /api/cad/annotations?fileId={fileId}&layoutGlobalName={globalName}` | 按图纸与布局查询批注列表（用于回显） | 返回 `{ "items": XCadAnnotationEnvelope[] }`，每条 JSON 均含 `bizAnnotationId` 与 `authorId` |
| `POST /api/cad/annotations` | 创建批注 | 请求体为 `ev.data`（含 `localId`、`fileId`、`kind`、`content`）；入库生成 `bizAnnotationId` 并合并回 JSON 返回 `201 Created` |
| `PATCH /api/cad/annotations/{bizAnnotationId}` | 修改批注（拖拽夹点/文本变更） | 校验当前用户权限后更新 `envelope_json`，返回 `200 OK` |
| `DELETE /api/cad/annotations/{bizAnnotationId}` | 删除批注 | 校验当前用户权限后逻辑删除（`deleted = 1`），返回 `204 No Content` |

---

### 3.5 补充：OpenAPI 托管模式（模式 B）批注 CRUD 接口一览

若部分业务场景采用 **模式 B**（由 `xcad-server` 直接托管图纸与批注库），`/openapi/v1` 提供完整对称的 REST CRUD 契约（可从 `GET /openapi/v1/openapi.json` 导入 Swagger / OpenAPI Generator）：

- `GET /openapi/v1/drawings/{docId}/annotations` — 游标分页查询批注
- `POST /openapi/v1/drawings/{docId}/annotations` — 创建批注（`201 Created`）
- `GET /openapi/v1/drawings/{docId}/annotations/{annotationId}` — 获取单条批注（`200 OK`）
- `PATCH /openapi/v1/drawings/{docId}/annotations/{annotationId}` — 乐观锁字段级合并修改（`200 OK` / `409 Conflict`）
- `DELETE /openapi/v1/drawings/{docId}/annotations/{annotationId}` — 软删除批注（`204 No Content` / `401` / `403` / `404`；随后 `PATCH` 已删批注返回 `409 Conflict` 且 `deleted: true`）
- `POST /openapi/v1/drawings/{docId}/annotations/{annotationId}/status` — 审图状态流转（`open` / `replied` / `resolved` / `closed` / `reopened`）

---

## 4. 前端接入详解（Vue 3 + TypeScript）

前端无需安装额外 Vue 包装包，直接按需加载 `<xcadOrigin>/statics/XCadSDK.js` 并在 Vue 3 组件中封装生命周期即可。

### 4.1 幂等加载 `XCadSDK.js` 与 TypeScript 类型声明

新建 `src/cad/xcad-sdk.d.ts`（核心类型声明，字段与 `@xcad/sdk` 100% 一致）：

```ts
export type XCadMarkupKind =
  | 'text'
  | 'leader-arrow'
  | 'leader-ortho'
  | 'rev-cloud-rect'
  | 'rev-cloud-poly'
  | 'rev-cloud-leader'
  | 'line'
  | 'arrow'
  | 'polyline'
  | 'rect'
  | 'circle'
  | 'ellipse'
  | 'polygon'
  | 'highlighter'
  | 'freehand'
  | 'stamp'
  | 'photo-pin';

export interface XCadSdkOptions {
  container?: HTMLElement | string;
  wrapId?: string;
  language?: 'zh' | 'zh-tw' | 'en';
  apiHost?: string;
  apiHeader?: Record<string, string>;
  toolbarHideItems?: Partial<
    Record<
      'viewport' | 'save' | 'measures' | 'annotations' | 'tools' | 'layer' | 'layout',
      readonly string[]
    >
  >;
  /** 为 true 时隐藏整个 'tools' 工具组（搜索 / 书签），不会隐藏批注工具。 */
  isHideMarks?: boolean;
  /** 为 true 时隐藏全部 HUD 工具栏与胶囊。 */
  isHideToolbar?: boolean;
  /** 是否允许拖拽夹点修改已有批注（默认 false；注意仅阻止夹点拖拽，不会阻止选中或交互删除，选中权限需单独通过 annotations.canSelectAnnotation 控制）。 */
  allowAnnotationModify?: boolean;
  /** 为 true 时，调用 render() 前必须先通过 setAccessToken() 注入非空令牌。 */
  requireAuth?: boolean;
  /** 默认 true：render() 期间自动展示居中毛玻璃加载进度条并在加载失败时展示持久错误提示。 */
  autoRenderTips?: boolean;
}

export interface XCadRenderOptions {
  fileId?: string;
  defaultViewport?: boolean;
  headers?: Record<string, string>;
  signal?: AbortSignal;
  /** 单次 render() 覆盖 autoRenderTips 行为（默认继承构造项）。 */
  autoTips?: boolean;
  /** 自定义进度条提示文案（如“正在切换布局：平面图”）。 */
  progressLabel?: string;
}

export interface XCadLayoutInfo {
  id: number;
  handle: string;
  globalName: string;
  nickName: string;
  isModel: boolean;
  isActive: boolean;
  encoderVersion?: number;
}

export interface XCadAnnotationEnvelope {
  localId: string;
  fileId?: string;
  kind?: XCadMarkupKind;
  layoutName?: string;
  layoutGlobalName?: string;
  layoutHandle?: string;
  content: {
    kind?: XCadMarkupKind;
    params: number[];
    layoutName?: string;
    layoutGlobalName?: string;
    layoutHandle?: string;
    text?: string;
    color?: string;
    lineWidthPx?: number;
    attachments?: Array<{ imageUrl?: string; image?: string; caption?: string }>;
    /** 兼容字段：仅在 attachments 为 null 或未传时生效；若 attachments 为空数组 []，将优先使用 attachments 且不会回退读取 photos（导致照片灯箱不打开）。 */
    photos?: Array<{ imageUrl?: string; image?: string; caption?: string }>;
    [key: string]: unknown;
  };
  // 业务扩展字段（SDK 原样无损透传）
  bizAnnotationId?: string;
  authorId?: string;
  authorName?: string;
  [key: string]: unknown;
}

export interface XCadAnnotationChangeEvent {
  action: 'add' | 'modify' | 'delete';
  data: XCadAnnotationEnvelope;
}

export interface XCadChangeLayoutEvent {
  id: number;
  nickName: string;
  globalName: string;
  handle: string;
}

export interface XCadSdkInstance {
  readonly version: string;
  readonly layoutInfo: XCadLayoutInfo | null;
  readonly layouts: XCadLayoutInfo[];
  readonly fileId: string | null;
  readonly Tips: {
    showProgress(message?: string, percent?: number): void;
    closeProgress(): void;
    hide(): void;
    showToast(message: string, durationMs?: number): void;
  };
  readonly annotations: {
    readonly data: XCadAnnotationEnvelope[];
    show(list: readonly XCadAnnotationEnvelope[]): void;
    showIncrement(item: XCadAnnotationEnvelope): void;
    clear(): void;
    deleteAnnotation(localId: string): boolean;
    setVisible(visible: boolean): void;
    isVisible(): boolean;
    setActiveTool(kind: XCadMarkupKind | null): void;
    getActiveTool(): XCadMarkupKind | null;
    select(localId: string | null): boolean;
    getSelectedId(): string | null;
    canSelectAnnotation?: (item: XCadAnnotationEnvelope) => boolean;
  };
  setAccessToken(token: string): boolean;
  render(
    source: string | ArrayBuffer | Uint8Array | Blob,
    options?: XCadRenderOptions,
  ): Promise<void>;
  on(event: 'annotationChange', listener: (ev: XCadAnnotationChangeEvent) => void): void;
  on(event: 'changeLayout', listener: (ev: XCadChangeLayoutEvent) => void): void;
  off(event: string, listener: (...args: never[]) => void): void;
  isDisposed(): boolean;
  destroy(): void;
}

export interface XCadSdkConstructor {
  new (options: XCadSdkOptions): XCadSdkInstance;
}

declare global {
  interface Window {
    XCadSDK?: XCadSdkConstructor;
  }
}
```

新建 `src/cad/loadXCadSdk.ts`（单次幂等 `<script>` 加载器，安全应对路由反复切换）：

```ts
import type { XCadSdkConstructor } from './xcad-sdk';

let sdkPromise: Promise<XCadSdkConstructor> | null = null;

export function loadXCadSdk(xcadOrigin: string): Promise<XCadSdkConstructor> {
  if (typeof window !== 'undefined' && window.XCadSDK) {
    return Promise.resolve(window.XCadSDK);
  }
  if (sdkPromise) return sdkPromise;

  const base = xcadOrigin.replace(/\/+$/, '');
  const src = `${base}/statics/XCadSDK.js`;

  sdkPromise = new Promise<XCadSdkConstructor>((resolve, reject) => {
    const existing = document.querySelector<HTMLScriptElement>(`script[data-xcad-sdk="1"]`);
    if (existing && window.XCadSDK) {
      resolve(window.XCadSDK);
      return;
    }
    const script = existing ?? document.createElement('script');
    script.src = src;
    script.async = true;
    script.dataset.xcadSdk = '1';
    script.onload = () => {
      if (window.XCadSDK) {
        resolve(window.XCadSDK);
      } else {
        sdkPromise = null;
        reject(new Error('XCadSDK.js loaded but window.XCadSDK is undefined'));
      }
    };
    script.onerror = () => {
      sdkPromise = null;
      reject(new Error(`Failed to load XCadSDK.js from ${src}`));
    };
    if (!existing) document.head.appendChild(script);
  });

  return sdkPromise;
}
```

---

### 4.2 Vue 3 完整参考组件（`CadDrawingViewer.vue`）

下面的单文件组件完整演示了全部 4 项前端核心能力：
1. **DWG 图纸浏览与多布局切换**（内置自动进度条 `autoRenderTips`、失败错误态提示、左下角 `$UCSICON` 坐标轴/图纸空间三角板）；
2. **批注创建与失败回滚**（监听 `annotationChange` `action === 'add'`，保存后回写 `bizAnnotationId`，异常时 `deleteAnnotation` 无痕回滚）；
3. **批注静默回显**（`sdk.annotations.show(list)`，直接传入 Vue `ref` 数组，零循环触发事件）；
4. **批注权限控制、修改与删除**（`allowAnnotationModify`、`canSelectAnnotation`、`action === 'modify' | 'delete'`，以及业务侧主动删除指定批注）；
5. **WebGL2 上下文与 Worker 释放**（`onBeforeUnmount(() => sdk?.destroy())`）。

```vue
<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from 'vue';
import { loadXCadSdk } from './loadXCadSdk';
import type {
  XCadAnnotationChangeEvent,
  XCadAnnotationEnvelope,
  XCadChangeLayoutEvent,
  XCadSdkInstance,
} from './xcad-sdk';

interface BizLayoutItem {
  layoutGlobalName: string;
  layoutNickName: string;
  xcfUrl: string;
}

interface BizDrawingDetail {
  fileId: string;
  fileName: string;
  layouts: BizLayoutItem[];
}

const props = withDefaults(
  defineProps<{
    /** xcad-server 静态脚本源站，如 "https://xcad.internal.example.com" */
    xcadOrigin: string;
    /** 当前业务图纸 fileId */
    fileId: string;
    /** 当前登录业务用户（用于批注归属与删除权限校验） */
    currentUserId: string;
    currentUserName: string;
    /** 是否允许创建/编辑/删除批注（默认 true；只读模式传 false） */
    editable?: boolean;
    /** 业务侧认证请求头（仅发送给同源业务接口，不透传给第三方 OSS/S3 预签名地址） */
    bizAuthToken?: string;
  }>(),
  {
    editable: true,
  },
);

const stageRef = ref<HTMLDivElement | null>(null);
const annotations = ref<XCadAnnotationEnvelope[]>([]);
const drawingDetail = ref<BizDrawingDetail | null>(null);
const activeLayoutName = ref<string>('');
const statusText = ref<string>('初始化中…');

let sdk: XCadSdkInstance | null = null;
let renderAbort: AbortController | null = null;
let openSeq = 0;
let syncSeq = 0;

function bizHeaders(): Record<string, string> {
  return props.bizAuthToken ? { Authorization: `Bearer ${props.bizAuthToken}` } : {};
}

/** 仅对相对路径或与当前页面同源的 .xcf 地址附带业务 Bearer Token，避免泄露到外部 OSS/MinIO/S3 预签名 URL */
function xcfFetchHeaders(xcfUrl: string): Record<string, string> {
  if (!props.bizAuthToken) return {};
  try {
    const resolved = new URL(xcfUrl, window.location.origin);
    return resolved.origin === window.location.origin ? bizHeaders() : {};
  } catch {
    return {};
  }
}

/** 能力 3：按当前 fileId + 布局从 Java 业务库拉取批注并静默回显 */
async function syncAnnotationsFromJava(): Promise<void> {
  if (!sdk || sdk.isDisposed() || !props.fileId) return;
  const mySyncSeq = ++syncSeq;
  const targetFileId = props.fileId;
  const targetGlobalName = sdk.layoutInfo?.globalName ?? '';
  const qs = new URLSearchParams({ fileId: targetFileId });
  if (targetGlobalName) qs.set('layoutGlobalName', targetGlobalName);

  const isCurrentScene = () =>
    mySyncSeq === syncSeq &&
    sdk !== null &&
    !sdk.isDisposed() &&
    props.fileId === targetFileId &&
    (sdk.layoutInfo?.globalName ?? '') === targetGlobalName;

  const resp = await fetch(`/api/cad/annotations?${qs.toString()}`, {
    headers: bizHeaders(),
  });
  if (!isCurrentScene() || !resp.ok) return;
  const json = (await resp.json()) as { items?: XCadAnnotationEnvelope[] };
  if (!isCurrentScene()) return;
  annotations.value = Array.isArray(json.items) ? json.items : [];
  // show() 内部采用 Proxy-safe 深拷贝且为静默操作（发射 0 个 annotationChange 事件）
  sdk.annotations.show(annotations.value);
}

/** 能力 1：加载图纸或指定布局（SDK 自动展示流式进度条与加载失败提示） */
async function renderLayout(layout: BizLayoutItem, label?: string): Promise<void> {
  if (!sdk || sdk.isDisposed()) return;
  syncSeq += 1;
  renderAbort?.abort();
  const controller = new AbortController();
  renderAbort = controller;

  statusText.value = label ?? `正在加载：${layout.layoutNickName}`;
  try {
    await sdk.render(layout.xcfUrl, {
      fileId: props.fileId,
      headers: xcfFetchHeaders(layout.xcfUrl),
      signal: controller.signal,
      // autoTips 默认为 true：内置居中毛玻璃进度条，失败时自动展示持久错误提示
      progressLabel: label ?? `正在加载 ${layout.layoutNickName}`,
    });
  } catch (err) {
    if (controller.signal.aborted || (err instanceof Error && err.name === 'AbortError')) {
      return;
    }
    // autoRenderTips 已在画布内展示失败提示，这里仅更新状态栏并避免未捕获 Promise 拒绝
    statusText.value = '加载失败';
    return;
  }
  if (controller.signal.aborted || !sdk || sdk.isDisposed()) return;
  activeLayoutName.value = sdk.layoutInfo?.nickName ?? layout.layoutNickName;
  await syncAnnotationsFromJava();
  if (controller.signal.aborted || !sdk || sdk.isDisposed()) return;
  statusText.value = `已加载：${activeLayoutName.value}`;
}

async function openDrawing(fileId: string): Promise<void> {
  if (!fileId || !sdk || sdk.isDisposed()) return;
  const myOpenSeq = ++openSeq;
  syncSeq += 1;
  const resp = await fetch(`/api/cad/drawings/${encodeURIComponent(fileId)}`, {
    headers: bizHeaders(),
  });
  if (myOpenSeq !== openSeq || !sdk || sdk.isDisposed()) return;
  if (!resp.ok) {
    sdk.Tips.showToast(`获取图纸元数据失败 (HTTP ${resp.status})`);
    return;
  }
  const detail = (await resp.json()) as BizDrawingDetail;
  if (myOpenSeq !== openSeq || !sdk || sdk.isDisposed()) return;
  drawingDetail.value = detail;

  // 默认优先打开 *Model_Space，否则打开第一个可用布局
  const firstLayout =
    detail.layouts.find((l) => l.layoutGlobalName.toLowerCase() === '*model_space') ??
    detail.layouts[0];
  if (!firstLayout) {
    sdk.Tips.showToast('当前图纸暂无已转换布局');
    return;
  }
  await renderLayout(firstLayout, `正在加载图纸：${detail.fileName}`);
}

/** 能力 2 & 4：响应批注创建、修改、删除并同步至 Java 业务后端 */
async function handleAnnotationChange(ev: XCadAnnotationChangeEvent): Promise<void> {
  if (!sdk || sdk.isDisposed()) return;

  if (ev.action === 'add') {
    if (!props.editable) {
      sdk.annotations.deleteAnnotation(ev.data.localId);
      return;
    }
    const payload: XCadAnnotationEnvelope = {
      ...ev.data,
      fileId: props.fileId,
      authorId: props.currentUserId,
      authorName: props.currentUserName,
    };
    try {
      const resp = await fetch('/api/cad/annotations', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', ...bizHeaders() },
        body: JSON.stringify(payload),
      });
      if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
      const saved = (await resp.json()) as XCadAnnotationEnvelope;
      // 静默回写 Java 生成的 bizAnnotationId 等扩展字段
      sdk.annotations.showIncrement(saved);
      annotations.value = [...annotations.value, saved];
    } catch (err) {
      // 关键：保存失败时静默回滚画布批注，保证前后端状态严格一致
      sdk.annotations.deleteAnnotation(ev.data.localId);
      sdk.Tips.showToast(`批注保存失败，已自动撤销：${(err as Error).message}`);
    }
    return;
  }

  const bizId = ev.data.bizAnnotationId;
  if (!bizId) return;

  if (ev.action === 'modify') {
    try {
      const resp = await fetch(`/api/cad/annotations/${encodeURIComponent(bizId)}`, {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json', ...bizHeaders() },
        body: JSON.stringify(ev.data),
      });
      if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
    } catch {
      sdk.Tips.showToast('批注更新失败，正在重新同步…');
      await syncAnnotationsFromJava();
    }
  } else if (ev.action === 'delete') {
    try {
      const resp = await fetch(`/api/cad/annotations/${encodeURIComponent(bizId)}`, {
        method: 'DELETE',
        headers: bizHeaders(),
      });
      if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
      annotations.value = annotations.value.filter((a) => a.bizAnnotationId !== bizId);
    } catch {
      sdk.Tips.showToast('批注删除失败，正在恢复…');
      await syncAnnotationsFromJava();
    }
  }
}

/** 能力 1（扩展）：用户点击 HUD 右上角“布局”切换其他布局 */
async function handleChangeLayout(ev: XCadChangeLayoutEvent): Promise<void> {
  const detail = drawingDetail.value;
  if (!detail) return;
  const target = detail.layouts.find(
    (l) =>
      l.layoutGlobalName.toLowerCase() === ev.globalName.toLowerCase() ||
      l.layoutNickName === ev.nickName,
  );
  if (target) {
    await renderLayout(target, `正在切换布局：${target.layoutNickName}`);
    return;
  }
  // 若采用 scope="single" 按需转换，可在此调用 Java 接口按 layout=ev.globalName 触发按需转换
  sdk?.Tips.showToast(`布局 ${ev.nickName} 尚未转换，请先触发转换`);
}

/** 能力 4（扩展）：业务侧列表主动删除指定批注（静默移除画布并调 Java 接口） */
async function removeAnnotationFromBizList(item: XCadAnnotationEnvelope): Promise<void> {
  if (!item.bizAnnotationId) return;
  const resp = await fetch(`/api/cad/annotations/${encodeURIComponent(item.bizAnnotationId)}`, {
    method: 'DELETE',
    headers: bizHeaders(),
  });
  if (!resp.ok) {
    sdk?.Tips.showToast('删除批注失败');
    return;
  }
  // deleteAnnotation() 为静默操作，不会再次触发 annotationChange('delete')
  sdk?.annotations.deleteAnnotation(item.localId);
  annotations.value = annotations.value.filter((a) => a.localId !== item.localId);
}

onMounted(async () => {
  if (!stageRef.value) return;
  const XCadSDK = await loadXCadSdk(props.xcadOrigin);
  sdk = new XCadSDK({
    container: stageRef.value,
    language: 'zh',
    apiHost: '', // 模式 A 必填空串，确保 SDK 对 xcad-server 发出 0 个业务请求
    autoRenderTips: true,
    isHideMarks: false, // 仅控制 'tools'（搜索/书签）组，不控制批注显隐
    allowAnnotationModify: props.editable,
    toolbarHideItems: {
      // 如需精简工具栏，可传空数组隐藏整组（只读模式下同时隐藏批注绘制入口）
      save: [],
      ...(props.editable ? {} : { annotations: [] }),
    },
  });

  // 权限门禁：仅允许选中已落库（含 bizAnnotationId）且归属当前用户的批注（管理员可放行全部）
  sdk.annotations.canSelectAnnotation = (item) => {
    if (!props.editable || !item.bizAnnotationId) return false;
    return !item.authorId || item.authorId === props.currentUserId;
  };

  sdk.on('annotationChange', handleAnnotationChange);
  sdk.on('changeLayout', handleChangeLayout);

  if (props.fileId) {
    await openDrawing(props.fileId);
  }
});

watch(
  () => props.fileId,
  async (nextFileId, prevFileId) => {
    if (nextFileId && nextFileId !== prevFileId) {
      await openDrawing(nextFileId);
    }
  },
);

onBeforeUnmount(() => {
  openSeq += 1;
  syncSeq += 1;
  renderAbort?.abort();
  renderAbort = null;
  if (sdk && !sdk.isDisposed()) {
    // 释放 WebGL2 上下文、销毁内联 Worker 并清理全部 DOM 事件监听
    sdk.destroy();
  }
  sdk = null;
});
</script>

<template>
  <section class="cad-viewer-shell">
    <header class="cad-viewer-bar">
      <span class="cad-viewer-status">{{ statusText }}</span>
      <span class="cad-viewer-count">当前布局批注：{{ annotations.length }}</span>
    </header>
    <div ref="stageRef" class="cad-viewer-stage" />
  </section>
</template>

<style scoped>
.cad-viewer-shell {
  display: flex;
  flex-direction: column;
  width: 100%;
  height: 100%;
  min-height: 540px;
}
.cad-viewer-bar {
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding: 6px 12px;
  background: #141820;
  color: #e5e7eb;
  font-size: 13px;
}
.cad-viewer-stage {
  position: relative;
  flex: 1;
  min-height: 480px;
}
</style>
```

---

## 5. 联调验证与常见排障清单

| 现象 | 排查要点与修复方式 |
| :--- | :--- |
| `POST /openapi/v1/conversions` 返回 `400 ssrf_blocked` | `notifyUrl` 指向私网/本机 IP 且未加入白名单。在 `xcad-server` 环境变量中配置 `XCAD_OPENAPI_ALLOWED_HOSTS=<javaHost>:<port>` 后重启。 |
| `POST /openapi/v1/conversions` 返回 `401 unauthorized` 或 `403 forbidden` | ① 检查 `XCAD_AUTH_SECRET` 两端完全一致且未带多余换行符；② 确认 Java 签发 v2 Token 使用了派生密钥 `SHA-256("xcad-bearer-v2-key\0" \|\| secret)`；③ 确认 claims 包含必填 `capabilities` 数组（`POST` 需含 `drawing:upload`，`GET` 需含 `drawing:read` 或 `drawing:upload`；缺少该字段会返回 `401`）且 `docScope` 为 `null`。 |
| 超大图加载缓慢或未分段亮屏 | 在浏览器 Network 面板检查 `.xcf` 请求：是否返回 `206 Partial Content`、`Accept-Ranges: bytes`、`Content-Range`；若跨源，确认静态域/网关配置了 `Access-Control-Expose-Headers: Accept-Ranges, Content-Range, Content-Length, ETag`。 |
| 切换布局后批注全部消失或串布局 | 确认 Java 查询接口按 `fileId` + `layoutGlobalName`（不区分大小写，如 `*Model_Space` / `*Paper_Space`）过滤；切布局完成后重新调用 `sdk.annotations.show(list)`。 |
| 反复进入/退出 Vue 详情页后出现 WebGL Context Lost | 确认在 `onBeforeUnmount` 中调用了 `sdk.destroy()`，禁止在多个组件中缓存未销毁的 `XCadSDK` 实例。 |
| 用户点击已有批注无法选中或无法拖拽 | 检查是否开启了 `allowAnnotationModify: true` 以及 `sdk.annotations.canSelectAnnotation(item)` 是否返回 `true`。 |
