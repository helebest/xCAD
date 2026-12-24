import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { Readable } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const INDEX_HTML_PATH = path.join(__dirname, 'index.html');

function parseCliArgs(argv) {
  let port = Number(process.env.XCAD_MOCK_HOST_PORT || 8095);
  let bindHost = String(process.env.XCAD_MOCK_HOST_BIND || '127.0.0.1').trim() || '127.0.0.1';
  let xcadOrigin = String(process.env.XCAD_SERVER_ORIGIN || 'http://127.0.0.1:8090').replace(/\/+$/, '');
  let xcadInternalOrigin = String(process.env.XCAD_INTERNAL_ORIGIN || '').replace(/\/+$/, '');
  let webhookOrigin = String(process.env.XCAD_WEBHOOK_ORIGIN || '').replace(/\/+$/, '');
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--port' && argv[i + 1]) {
      port = Number(argv[i + 1]);
      i += 1;
    } else if (argv[i] === '--host' && argv[i + 1]) {
      bindHost = String(argv[i + 1]).trim();
      i += 1;
    } else if (argv[i] === '--xcad-origin' && argv[i + 1]) {
      xcadOrigin = String(argv[i + 1]).replace(/\/+$/, '');
      i += 1;
    } else if (argv[i] === '--xcad-internal-origin' && argv[i + 1]) {
      xcadInternalOrigin = String(argv[i + 1]).replace(/\/+$/, '');
      i += 1;
    } else if (argv[i] === '--webhook-origin' && argv[i + 1]) {
      webhookOrigin = String(argv[i + 1]).replace(/\/+$/, '');
      i += 1;
    }
  }
  return { port, bindHost, xcadOrigin, xcadInternalOrigin, webhookOrigin };
}

function rewriteLoopbackToDockerHost(rawUrl) {
  try {
    const parsed = new URL(rawUrl);
    const hn = parsed.hostname.toLowerCase();
    if (hn !== '127.0.0.1' && hn !== 'localhost' && hn !== '::1' && hn !== '[::1]') {
      return null;
    }
    parsed.hostname = 'host.docker.internal';
    return parsed.toString();
  } catch {
    return null;
  }
}

function readBodyBuffer(req, maxBytes = 64 * 1024 * 1024) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let total = 0;
    req.on('data', (chunk) => {
      total += chunk.length;
      if (total > maxBytes) {
        reject(new Error('Request body too large'));
        req.destroy();
        return;
      }
      chunks.push(chunk);
    });
    req.on('end', () => resolve(Buffer.concat(chunks)));
    req.on('error', reject);
  });
}

function sendJson(res, status, data) {
  const body = JSON.stringify(data);
  res.writeHead(status, {
    'Content-Type': 'application/json; charset=utf-8',
    'Content-Length': Buffer.byteLength(body),
    'Cache-Control': 'no-store',
  });
  res.end(body);
}

/**
 * Starts the independent cross-origin Mock External Business System Sandbox.
 * Serves pure zero-framework HTML loading only `<xcadOrigin>/statics/XCadSDK.js`,
 * maintains its own relational annotation table & `.xcf` file store (206 Range & 200 Stream),
 * and receives `xcad-server` OpenAPI `/openapi/v1/conversions` webhooks.
 */
export function createMockHostSandbox(options = {}) {
  const xcadOrigin = String(options.xcadOrigin || 'http://127.0.0.1:8090').replace(/\/+$/, '');
  const explicitInternalOrigin = String(options.xcadInternalOrigin || '').replace(/\/+$/, '');
  const xcadInternalOrigin = explicitInternalOrigin || xcadOrigin;
  const webhookOrigin = String(options.webhookOrigin || '').replace(/\/+$/, '');
  const autoRenderLatest = Boolean(options.autoRenderLatest);
  const indexTemplate = fs.readFileSync(INDEX_HTML_PATH, 'utf8');

  const drawings = new Map();
  const xcfBlobs = new Map();
  const xcfUpstreams = new Map();
  const sourceBlobs = new Map();
  const annotations = new Map();
  const ingestedJobIds = new Set();
  const webhookEvents = [];
  let failNextSave = false;
  let annSeq = 0;
  let fileSeq = 0;

  const server = http.createServer(async (req, res) => {
    try {
      const reqUrl = new URL(req.url || '/', 'http://127.0.0.1');
      const pathname = reqUrl.pathname;
      const method = (req.method || 'GET').toUpperCase();

      if (method === 'OPTIONS') {
        res.writeHead(204, {
          'Access-Control-Allow-Origin': '*',
          'Access-Control-Allow-Methods': 'GET, POST, PATCH, DELETE, OPTIONS',
          'Access-Control-Allow-Headers': 'Content-Type, Range, Authorization, X-Xcad-Webhook-Source',
        });
        res.end();
        return;
      }

      if (method === 'GET' && pathname === '/') {
        const html = indexTemplate
          .replaceAll('{{XCAD_SERVER_ORIGIN}}', xcadOrigin)
          .replaceAll('{{XCAD_WEBHOOK_ORIGIN}}', webhookOrigin)
          .replaceAll('{{AUTO_RENDER_LATEST}}', autoRenderLatest ? 'true' : 'false');
        res.writeHead(200, {
          'Content-Type': 'text/html; charset=utf-8',
          'Cache-Control': 'no-store',
        });
        res.end(html);
        return;
      }

      if (method === 'GET' && pathname === '/health') {
        sendJson(res, 200, {
          status: 'ok',
          service: 'xcad-mock-host-sandbox',
          xcadServerOrigin: xcadOrigin,
        });
        return;
      }

      if (method === 'POST' && pathname === '/biz-api/config') {
        const raw = await readBodyBuffer(req, 1024 * 1024);
        const cfg = JSON.parse(raw.toString('utf8') || '{}');
        if (cfg.reset) {
          drawings.clear();
          xcfBlobs.clear();
          xcfUpstreams.clear();
          sourceBlobs.clear();
          annotations.clear();
          ingestedJobIds.clear();
          webhookEvents.length = 0;
          failNextSave = false;
          annSeq = 0;
          fileSeq = 0;
        }
        if (typeof cfg.failNextSave === 'boolean') {
          failNextSave = cfg.failNextSave;
        }
        sendJson(res, 200, { ok: true, failNextSave });
        return;
      }

      // OpenAPI conversion completion webhook receiver (`POST /biz-api/webhook/xcad`)
      if (method === 'POST' && pathname === '/biz-api/webhook/xcad') {
        const raw = await readBodyBuffer(req, 4 * 1024 * 1024);
        const payload = JSON.parse(raw.toString('utf8') || '{}');
        const deliverySource =
          req.headers['x-xcad-webhook-source'] === 'browser-poll' ? 'browser-poll' : 'server-push';
        const jobId = String(payload.jobId || payload.fileId || `job-${++fileSeq}`);
        const isDuplicateJob = ingestedJobIds.has(jobId);
        webhookEvents.push({
          ...payload,
          _deliverySource: deliverySource,
          _duplicate: isDuplicateJob,
        });
        if (isDuplicateJob) {
          sendJson(res, 200, { ok: true, fileId: jobId, duplicate: true });
          return;
        }
        ingestedJobIds.add(jobId);
        const layoutsOut = [];
        const rawLayouts = Array.isArray(payload.artifacts) && payload.artifacts.length > 0
          ? payload.artifacts
          : Array.isArray(payload.layouts)
            ? payload.layouts
            : [];

        for (let i = 0; i < rawLayouts.length; i += 1) {
          const lay = rawLayouts[i] || {};
          const xcfRel = typeof lay.xcfUrl === 'string' ? lay.xcfUrl : '';
          if (!xcfRel) continue;
          const fetchUrl = /^https?:\/\//i.test(xcfRel)
            ? xcfRel
            : `${xcadInternalOrigin}${xcfRel.startsWith('/') ? '' : '/'}${xcfRel}`;
          const storageKey = `${jobId}-lay-${i}.xcf`;
          const byteLen = Number(lay.byteLen) || 0;
          const etag = String(lay.etag || '');
          xcfUpstreams.set(storageKey, { fetchUrl, byteLen, etag });
          layoutsOut.push({
            layoutIndex: typeof lay.layoutIndex === 'number' ? lay.layoutIndex : i,
            nickName: String(lay.layoutNickName || lay.nickName || lay.layoutName || `Layout${i}`),
            globalName: String(
              lay.layoutGlobalName ||
                lay.globalName ||
                (i === 0 ? '*Model_Space' : `*Paper_Space${i > 1 ? i - 1 : ''}`),
            ),
            handle: String(lay.layoutHandleHex || lay.handle || lay.layoutHandle || '0').toUpperCase(),
            storageKey,
            fileUrl: `/biz-api/files/${encodeURIComponent(storageKey)}`,
            byteLen,
          });
        }

        let appendToFileId = '';
        if (typeof payload.extData === 'string' && payload.extData.trim().startsWith('{')) {
          try {
            const parsedExt = JSON.parse(payload.extData);
            if (parsedExt && typeof parsedExt.appendToFileId === 'string' && parsedExt.appendToFileId) {
              appendToFileId = parsedExt.appendToFileId;
            }
          } catch {
            // Non-JSON extData; keep verbatim
          }
        } else if (
          payload.extData &&
          typeof payload.extData === 'object' &&
          typeof payload.extData.appendToFileId === 'string'
        ) {
          appendToFileId = payload.extData.appendToFileId;
        }

        if (appendToFileId && drawings.has(appendToFileId)) {
          const target = drawings.get(appendToFileId);
          if (layoutsOut.length > 0) {
            const mergedLayouts = Array.isArray(target.layouts) ? target.layouts.slice() : [];
            for (const nextLay of layoutsOut) {
              const nextGlobal = String(nextLay.globalName || '').toLowerCase();
              const existingIdx = mergedLayouts.findIndex(
                (item) =>
                  (nextGlobal && String(item.globalName || '').toLowerCase() === nextGlobal) ||
                  (!nextGlobal && String(item.nickName || '') === String(nextLay.nickName || '')),
              );
              if (existingIdx >= 0) {
                mergedLayouts[existingIdx] = nextLay;
              } else {
                mergedLayouts.push(nextLay);
              }
            }
            target.layouts = mergedLayouts;
            target.receivedAtMs = Date.now();
          }
          sendJson(res, 200, {
            ok: true,
            fileId: appendToFileId,
            appendedFromJobId: jobId,
            layoutCount: target.layouts.length,
          });
          return;
        }

        drawings.set(jobId, {
          fileId: jobId,
          fileName: String(payload.sourceFilename || payload.fileName || `${jobId}.dwg`),
          status: String(payload.status || 'succeeded'),
          extData: payload.extData ?? null,
          layouts: layoutsOut,
          receivedAtMs: Date.now(),
        });

        sendJson(res, 200, { ok: true, fileId: jobId, layoutCount: layoutsOut.length });
        return;
      }

      // Retain uploaded CAD source bytes on the business host so secondary Paper layouts can be converted on demand even after page reloads
      if (method === 'POST' && pathname === '/biz-api/sources') {
        const fileId = reqUrl.searchParams.get('fileId') || '';
        if (!fileId) {
          sendJson(res, 400, { error: 'missing_file_id' });
          return;
        }
        const fileName = reqUrl.searchParams.get('fileName') || `${fileId}.dwg`;
        const bytes = await readBodyBuffer(req, 128 * 1024 * 1024);
        sourceBlobs.set(fileId, { bytes, fileName });
        sendJson(res, 201, { ok: true, fileId, byteLen: bytes.byteLength });
        return;
      }

      if (method === 'GET' && pathname.startsWith('/biz-api/sources/')) {
        const fileId = decodeURIComponent(pathname.slice('/biz-api/sources/'.length));
        const entry = sourceBlobs.get(fileId);
        if (!entry) {
          sendJson(res, 404, { error: 'not_found', message: `CAD source "${fileId}" not found` });
          return;
        }
        res.writeHead(200, {
          'Content-Type': 'application/octet-stream',
          'Content-Length': entry.bytes.byteLength,
          'X-Source-Filename': encodeURIComponent(entry.fileName),
          'Cache-Control': 'no-store',
        });
        res.end(entry.bytes);
        return;
      }

      // Direct `.xcf` upload into business file store (for testing Compact / ProgressiveArchive files)
      if (method === 'POST' && pathname === '/biz-api/files') {
        const bytes = await readBodyBuffer(req);
        const key = reqUrl.searchParams.get('key') || `direct-${++fileSeq}.xcf`;
        const fileId = reqUrl.searchParams.get('fileId') || key;
        const nickName = reqUrl.searchParams.get('nickName') || 'Model';
        const globalName = reqUrl.searchParams.get('globalName') || '*Model_Space';
        const handle = (reqUrl.searchParams.get('handle') || '1F').toUpperCase();
        xcfBlobs.set(key, bytes);
        const existing = drawings.get(fileId) || {
          fileId,
          fileName: key,
          status: 'succeeded',
          extData: null,
          layouts: [],
          receivedAtMs: Date.now(),
        };
        existing.layouts.push({
          layoutIndex: existing.layouts.length,
          nickName,
          globalName,
          handle,
          storageKey: key,
          fileUrl: `/biz-api/files/${encodeURIComponent(key)}`,
          byteLen: bytes.byteLength,
        });
        drawings.set(fileId, existing);
        sendJson(res, 201, {
          ok: true,
          fileId,
          storageKey: key,
          fileUrl: `/biz-api/files/${encodeURIComponent(key)}`,
          byteLen: bytes.byteLength,
        });
        return;
      }

      // Business system's own `.xcf` file server: supports 206 Partial Content Range AND ?noRange=1 200 chunked stream
      if (method === 'GET' && pathname.startsWith('/biz-api/files/')) {
        const key = decodeURIComponent(pathname.slice('/biz-api/files/'.length));
        const blob = xcfBlobs.get(key);
        const noRange = reqUrl.searchParams.get('noRange') === '1';

        if (!blob) {
          const upstream = xcfUpstreams.get(key);
          if (!upstream) {
            sendJson(res, 404, { error: 'not_found', message: `XCF file "${key}" not found` });
            return;
          }
          const forwardHeaders = {};
          if (!noRange && req.headers.range) {
            forwardHeaders.Range = req.headers.range;
          }
          if (req.headers['if-none-match']) {
            forwardHeaders['If-None-Match'] = req.headers['if-none-match'];
          }
          let upstreamRes;
          try {
            upstreamRes = await fetch(upstream.fetchUrl, {
              method: 'GET',
              headers: forwardHeaders,
            });
          } catch (fetchErr) {
            const dockerHostUrl = !explicitInternalOrigin
              ? rewriteLoopbackToDockerHost(upstream.fetchUrl)
              : null;
            if (!dockerHostUrl) {
              throw fetchErr;
            }
            upstreamRes = await fetch(dockerHostUrl, {
              method: 'GET',
              headers: forwardHeaders,
            });
            upstream.fetchUrl = dockerHostUrl;
          }
          const respHeaders = {
            'Cache-Control': 'no-store',
          };
          const passthroughHeaderNames = [
            'content-type',
            'accept-ranges',
            'content-range',
            'content-length',
            'etag',
          ];
          for (const hName of passthroughHeaderNames) {
            if (noRange && (hName === 'accept-ranges' || hName === 'content-range')) {
              continue;
            }
            const val = upstreamRes.headers.get(hName);
            if (val !== null) {
              respHeaders[hName] = val;
            }
          }
          if (!respHeaders['content-type']) {
            respHeaders['content-type'] = 'application/octet-stream';
          }
          if (noRange) {
            respHeaders['x-xcad-stream-mode'] = '200-no-range';
          }
          if (res.destroyed) {
            if (upstreamRes.body) {
              await upstreamRes.body.cancel().catch(() => {});
            }
            return;
          }
          res.writeHead(upstreamRes.status, respHeaders);
          if (!upstreamRes.body) {
            res.end();
            return;
          }
          try {
            await pipeline(Readable.fromWeb(upstreamRes.body), res);
          } catch (pipeErr) {
            if (!pipeErr || pipeErr.code !== 'ERR_STREAM_PREMATURE_CLOSE') {
              throw pipeErr;
            }
          }
          return;
        }
        const chunkDelayMs = Math.max(0, Math.min(200, Number(reqUrl.searchParams.get('chunkDelayMs') || 0)));
        const rangeHeader = !noRange ? req.headers.range : undefined;

        if (rangeHeader && /^bytes=\d*-\d*$/i.test(rangeHeader.trim())) {
          const match = rangeHeader.trim().match(/^bytes=(\d*)-(\d*)$/i);
          const total = blob.byteLength;
          let start = match[1] ? Number(match[1]) : 0;
          let end = match[2] ? Number(match[2]) : total - 1;
          if (!match[1] && match[2]) {
            const suffix = Number(match[2]);
            start = Math.max(0, total - suffix);
            end = total - 1;
          }
          start = Math.max(0, Math.min(total - 1, start));
          end = Math.max(start, Math.min(total - 1, end));
          const slice = blob.subarray(start, end + 1);
          res.writeHead(206, {
            'Content-Type': 'application/octet-stream',
            'Accept-Ranges': 'bytes',
            'Content-Range': `bytes ${start}-${end}/${total}`,
            'Content-Length': slice.byteLength,
            'Cache-Control': 'no-store',
          });
          res.end(slice);
          return;
        }

        if (noRange) {
          // Stream incrementally as 200 OK without Range support
          res.writeHead(200, {
            'Content-Type': 'application/octet-stream',
            'Cache-Control': 'no-store',
            'X-XCad-Stream-Mode': '200-no-range',
          });
          const chunkSize = Math.max(4096, Math.ceil(blob.byteLength / 4));
          for (let off = 0; off < blob.byteLength; off += chunkSize) {
            res.write(blob.subarray(off, Math.min(blob.byteLength, off + chunkSize)));
            if (chunkDelayMs > 0 && off + chunkSize < blob.byteLength) {
              await new Promise((r) => setTimeout(r, chunkDelayMs));
            }
          }
          res.end();
          return;
        }

        res.writeHead(200, {
          'Content-Type': 'application/octet-stream',
          'Accept-Ranges': 'bytes',
          'Content-Length': blob.byteLength,
          'Cache-Control': 'no-store',
        });
        res.end(blob);
        return;
      }

      if (method === 'GET' && pathname === '/biz-api/drawings') {
        sendJson(res, 200, {
          drawings: Array.from(drawings.values()),
          webhookEvents,
        });
        return;
      }

      // Business system's own relational annotation CRUD API
      if (method === 'GET' && pathname === '/biz-api/annotations') {
        const fileId = reqUrl.searchParams.get('fileId');
        const layoutGlobalName = reqUrl.searchParams.get('layoutGlobalName');
        const list = Array.from(annotations.values()).filter((row) => {
          if (fileId && row.fileId !== fileId) return false;
          const rowLayoutGlobal = String(
            row.layoutGlobalName || (row.content && row.content.layoutGlobalName) || '',
          );
          if (
            layoutGlobalName &&
            rowLayoutGlobal.toLowerCase() !== layoutGlobalName.toLowerCase()
          ) {
            return false;
          }
          return true;
        });
        sendJson(res, 200, { items: list });
        return;
      }

      if (method === 'POST' && pathname === '/biz-api/annotations') {
        if (failNextSave) {
          failNextSave = false;
          sendJson(res, 500, { error: 'simulated_save_failure', message: 'Simulated business DB save failure' });
          return;
        }
        const raw = await readBodyBuffer(req, 8 * 1024 * 1024);
        const body = JSON.parse(raw.toString('utf8') || '{}');
        annSeq += 1;
        const bizAnnotationId = String(body.bizAnnotationId || `BIZ-ANN-${annSeq}`);
        const row = {
          ...body,
          bizAnnotationId,
          annotationId: bizAnnotationId,
          issueCode: String(body.issueCode || `ISS-2026-${String(annSeq).padStart(3, '0')}`),
          auditStatus: String(body.auditStatus || 'OPEN'),
          savedAtMs: Date.now(),
        };
        annotations.set(bizAnnotationId, row);
        sendJson(res, 201, row);
        return;
      }

      if (pathname.startsWith('/biz-api/annotations/')) {
        const bizId = decodeURIComponent(pathname.slice('/biz-api/annotations/'.length));
        if (method === 'PATCH') {
          const existing = annotations.get(bizId);
          if (!existing) {
            sendJson(res, 404, { error: 'not_found' });
            return;
          }
          const raw = await readBodyBuffer(req, 8 * 1024 * 1024);
          const patch = JSON.parse(raw.toString('utf8') || '{}');
          const updated = { ...existing, ...patch, bizAnnotationId: bizId, updatedAtMs: Date.now() };
          annotations.set(bizId, updated);
          sendJson(res, 200, updated);
          return;
        }
        if (method === 'DELETE') {
          const existed = annotations.delete(bizId);
          sendJson(res, existed ? 200 : 404, { deleted: existed, bizAnnotationId: bizId });
          return;
        }
      }

      sendJson(res, 404, { error: 'not_found', path: pathname });
    } catch (err) {
      if (!res.headersSent) {
        sendJson(res, 500, {
          error: 'internal_error',
          message: err instanceof Error ? err.message : String(err),
        });
      } else if (!res.writableEnded) {
        res.end();
      }
    }
  });

  return {
    server,
    start(port = 0, host = '127.0.0.1') {
      return new Promise((resolve, reject) => {
        server.once('error', reject);
        server.listen(port, host, () => {
          const addr = server.address();
          const boundPort = typeof addr === 'object' && addr ? addr.port : port;
          resolve({ port: boundPort, origin: `http://${host}:${boundPort}` });
        });
      });
    },
    stop() {
      return new Promise((resolve) => {
        server.close(() => resolve());
        if (typeof server.closeAllConnections === 'function') {
          server.closeAllConnections();
        }
      });
    },
  };
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  const { port, bindHost, xcadOrigin, xcadInternalOrigin, webhookOrigin } = parseCliArgs(
    process.argv.slice(2),
  );
  const sandbox = createMockHostSandbox({
    xcadOrigin,
    xcadInternalOrigin,
    webhookOrigin,
    autoRenderLatest: true,
  });
  sandbox
    .start(port, bindHost)
    .then(({ port: boundPort, origin }) => {
      const displayOrigin = bindHost === '0.0.0.0' || bindHost === '::' ? `http://127.0.0.1:${boundPort}` : origin;
      console.log(
        `[mock-host-sandbox] listening on ${displayOrigin} (bind=${bindHost}, xcad-server=${xcadOrigin}${xcadInternalOrigin ? `, xcad-internal=${xcadInternalOrigin}` : ''}${webhookOrigin ? `, webhook-origin=${webhookOrigin}` : ''})`,
      );
    })
    .catch((err) => {
      console.error('[mock-host-sandbox] failed to start:', err);
      process.exit(1);
    });
}
