import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import zlib from 'node:zlib';
import { afterEach, describe, expect, it } from 'vitest';

const THIS_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(THIS_DIR, '..', '..', '..');

const tempDirs: string[] = [];

function makeTempDir(prefix: string): string {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  tempDirs.push(dir);
  return dir;
}

afterEach(() => {
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop();
    if (dir && fs.existsSync(dir)) {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  }
});

function buildMinimalStaticElf64(machine = 62): Buffer {
  const out = Buffer.alloc(64, 0);
  out.set([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1, 0], 0);
  out.writeUInt16LE(2, 16); // ET_EXEC
  out.writeUInt16LE(machine, 18);
  out.writeUInt32LE(1, 20);
  out.writeUInt16LE(64, 52);
  return out;
}

function buildMinimalDynamicElf64(machine = 62): Buffer {
  const dynstr = Buffer.from('\0libc.so.6\0', 'utf8');
  const dynamic = Buffer.alloc(32, 0);
  dynamic.writeBigInt64LE(1n, 0); // DT_NEEDED
  dynamic.writeBigUInt64LE(1n, 8);
  dynamic.writeBigInt64LE(0n, 16);
  dynamic.writeBigUInt64LE(0n, 24);
  const shstrtab = Buffer.from('\0.dynstr\0.dynamic\0.shstrtab\0', 'ascii');
  const align8 = (n: number) => (n + 7) & ~7;
  const dynstrOff = 64;
  const dynamicOff = align8(dynstrOff + dynstr.length);
  const shstrOff = align8(dynamicOff + dynamic.length);
  const shdrOff = align8(shstrOff + shstrtab.length);
  const out = Buffer.alloc(shdrOff + 4 * 64, 0);
  out.set([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1, 0], 0);
  out.writeUInt16LE(3, 16);
  out.writeUInt16LE(machine, 18);
  out.writeUInt32LE(1, 20);
  out.writeBigUInt64LE(BigInt(shdrOff), 40);
  out.writeUInt16LE(64, 52);
  out.writeUInt16LE(64, 58);
  out.writeUInt16LE(4, 60);
  out.writeUInt16LE(3, 62);
  dynstr.copy(out, dynstrOff);
  dynamic.copy(out, dynamicOff);
  shstrtab.copy(out, shstrOff);
  const writeSh = (idx: number, nameOff: number, type: number, off: number, size: number, link = 0) => {
    const b = shdrOff + idx * 64;
    out.writeUInt32LE(nameOff, b);
    out.writeUInt32LE(type, b + 4);
    out.writeBigUInt64LE(BigInt(off), b + 24);
    out.writeBigUInt64LE(BigInt(size), b + 32);
    out.writeUInt32LE(link, b + 40);
  };
  writeSh(0, 0, 0, 0, 0);
  writeSh(1, 1, 3, dynstrOff, dynstr.length);
  writeSh(2, 9, 6, dynamicOff, dynamic.length, 1);
  writeSh(3, 18, 3, shstrOff, shstrtab.length);
  return out;
}

function buildTarBuffer(entries: Array<{ name: string; content: Buffer | string }>): Buffer {
  const parts: Buffer[] = [];
  for (const entry of entries) {
    const data = Buffer.isBuffer(entry.content) ? entry.content : Buffer.from(entry.content, 'utf8');
    const hdr = Buffer.alloc(512, 0);
    hdr.write(entry.name, 0, Math.min(Buffer.byteLength(entry.name, 'utf8'), 100), 'utf8');
    hdr.write('0000644\0', 100, 8, 'ascii');
    hdr.write('0000000\0', 108, 8, 'ascii');
    hdr.write('0000000\0', 116, 8, 'ascii');
    hdr.write(`${data.length.toString(8).padStart(11, '0')}\0`, 124, 12, 'ascii');
    hdr.write('00000000000\0', 136, 12, 'ascii');
    hdr.fill(0x20, 148, 156);
    hdr[156] = 0x30;
    hdr.write('ustar\0', 257, 6, 'ascii');
    hdr.write('00', 263, 2, 'ascii');
    let sum = 0;
    for (let i = 0; i < 512; i += 1) sum += hdr[i];
    hdr.write(sum.toString(8).padStart(6, '0'), 148, 6, 'ascii');
    hdr[154] = 0;
    hdr[155] = 0x20;
    parts.push(hdr, data);
    const pad = (512 - (data.length % 512)) % 512;
    if (pad > 0) parts.push(Buffer.alloc(pad, 0));
  }
  parts.push(Buffer.alloc(1024, 0));
  return Buffer.concat(parts);
}

function makeSyntheticDockerSaveTar({
  copyrightLine,
  extraLayerEntries = [],
  extraLayers = [],
  serverBin = buildMinimalStaticElf64(),
  user = '10001:10001',
  gzipLayer = false,
  omitConfig = false,
  sbomOverride = null as string | null,
}: {
  copyrightLine: string;
  extraLayerEntries?: Array<{ name: string; content: Buffer | string }>;
  extraLayers?: Array<Array<{ name: string; content: Buffer | string }>>;
  serverBin?: Buffer;
  user?: string;
  gzipLayer?: boolean;
  omitConfig?: boolean;
  sbomOverride?: string | null;
}): string {
  const dir = makeTempDir('xcad-docker-tar-');
  const noticesBody = [
    copyrightLine,
    'aws-lc-sys BoringSSL @remixicon/vue tailwindcss SIL OPEN FONT LICENSE Version 1.1',
    'x'.repeat(1200),
  ].join('\n');
  const sbomComponents = [
    { 'bom-ref': 'pkg:cargo/aws-lc-sys@0.48.0', type: 'library', name: 'aws-lc-sys', version: '0.48.0', purl: 'pkg:cargo/aws-lc-sys@0.48.0', licenses: [{ expression: 'ISC AND Apache-2.0' }] },
    { 'bom-ref': 'pkg:npm/%40remixicon/vue@4.8.0', type: 'library', name: '@remixicon/vue', version: '4.8.0', purl: 'pkg:npm/%40remixicon/vue@4.8.0', licenses: [{ expression: 'Apache-2.0' }] },
    { 'bom-ref': 'pkg:npm/tailwindcss@4.3.5', type: 'library', name: 'tailwindcss', version: '4.3.5', purl: 'pkg:npm/tailwindcss@4.3.5', licenses: [{ expression: 'MIT' }] },
    ...Array.from({ length: 100 }, (_, i) => ({
      'bom-ref': `pkg:cargo/mock-${i}@1.0.0`,
      type: 'library',
      name: `mock-${i}`,
      version: '1.0.0',
      purl: `pkg:cargo/mock-${i}@1.0.0`,
      licenses: [{ expression: 'MIT' }],
    })),
  ];
  const sbomBody = JSON.stringify({
    bomFormat: 'CycloneDX',
    specVersion: '1.5',
    metadata: {
      component: {
        name: 'xCAD',
        copyright: copyrightLine,
        licenses: [{ license: { name: 'LicenseRef-Proprietary' } }],
      },
    },
    components: sbomComponents,
  });
  const sdkBanner = `/*! xCAD SDK | ${copyrightLine} | Third-party notices: XCadSDK.js.LEGAL.txt */\n(function(){})();\n`;
  const sdkLegal = `${copyrightLine}\n@remixicon/vue 4.8.0\nVersion 2.0, January 2004\n${'a'.repeat(300)}\n`;

  const layerRaw = buildTarBuffer([
    { name: 'app/xcad-server', content: serverBin },
    { name: 'app/LICENSE', content: `${copyrightLine}\n` },
    { name: 'app/THIRD_PARTY_NOTICES.txt', content: noticesBody },
    { name: 'app/SBOM.cdx.json', content: sbomOverride ?? sbomBody },
    { name: 'app/web-dist/statics/XCadSDK.js', content: sdkBanner },
    { name: 'app/web-dist/statics/XCadSDK.js.LEGAL.txt', content: sdkLegal },
    { name: 'etc/passwd', content: 'xcad:x:10001:10001:xCAD:/app:/sbin/nologin\n' },
    { name: 'etc/group', content: 'xcad:x:10001:\n' },
    { name: 'etc/ssl/certs/ca-certificates.crt', content: '-----BEGIN CERTIFICATE-----\nMOCK\n-----END CERTIFICATE-----\n' },
    ...extraLayerEntries,
  ]);
  const layerPayload = gzipLayer ? zlib.gzipSync(layerRaw) : layerRaw;
  const layerName = gzipLayer ? 'blobs/sha256/layer0' : 'layer0/layer.tar';
  const layerNames = [layerName];
  const outerEntries: Array<{ name: string; content: Buffer | string }> = [];
  extraLayers.forEach((entries, idx) => {
    const raw = buildTarBuffer(entries);
    const name = gzipLayer ? `blobs/sha256/layer${idx + 1}` : `layer${idx + 1}/layer.tar`;
    layerNames.push(name);
    outerEntries.push({ name, content: gzipLayer ? zlib.gzipSync(raw) : raw });
  });

  const configJson = JSON.stringify({ config: { User: user } });
  const manifestJson = JSON.stringify([
    {
      Config: 'config.json',
      RepoTags: ['xcad:test'],
      Layers: layerNames,
    },
  ]);

  const allOuter: Array<{ name: string; content: Buffer | string }> = [
    { name: 'manifest.json', content: manifestJson },
    ...(omitConfig ? [] : [{ name: 'config.json', content: configJson }]),
    { name: layerName, content: layerPayload },
    ...outerEntries,
  ];
  const outerTar = buildTarBuffer(allOuter);
  const outPath = path.join(dir, 'xcad-image.tar');
  fs.writeFileSync(outPath, outerTar);
  return outPath;
}

describe('verify-commercial-compliance.mjs unified compliance & zero-GPL Docker layer verifier', () => {
  it(
    'passes clean git archive HEAD snapshot audit on the live repository',
    async () => {
      const mod = await import(
        pathToFileURL(path.join(REPO_ROOT, 'scripts', 'verify-commercial-compliance.mjs')).href
      );
      const snap = mod.auditCleanGitArchiveSnapshot(REPO_ROOT, { requireCargoDeny: false });
      expect(snap.errors).toEqual([]);
      expect(snap.ok).toBe(true);
      expect(snap.fileCount).toBeGreaterThan(200);
      expect(snap.copyrightLine).toMatch(/^Copyright \(c\) \d{4}.*All Rights Reserved\.$/);
    },
    30_000,
  );

  it('passes zero-GPL FROM scratch Docker image tar (classic and OCI gzip layers) and rejects injected bin/sh, libc.so.6, var/lib/dpkg/status, or dynamic ELF', async () => {
    const mod = await import(
      pathToFileURL(path.join(REPO_ROOT, 'scripts', 'verify-commercial-compliance.mjs')).href
    );
    const licMod = await import(
      pathToFileURL(path.join(REPO_ROOT, 'scripts', 'check-licenses.mjs')).href
    );
    const copyrightLine = licMod.readProprietaryCopyrightLine(REPO_ROOT);

    // 1. Clean FROM scratch image (classic layer.tar AND OCI gzipped blob) -> PASS
    for (const gzipLayer of [false, true]) {
      const cleanTar = makeSyntheticDockerSaveTar({ copyrightLine, gzipLayer });
      const res = mod.auditZeroGplDockerImageTar({ repoRoot: REPO_ROOT, imageTarPath: cleanTar });
      expect(res.errors).toEqual([]);
      expect(res.ok).toBe(true);
    }

    // 2. Adversarial: inject /bin/sh -> FAIL
    const withShell = makeSyntheticDockerSaveTar({
      copyrightLine,
      extraLayerEntries: [{ name: 'bin/sh', content: '#!/bin/sh\n' }],
    });
    const resShell = mod.auditZeroGplDockerImageTar({ repoRoot: REPO_ROOT, imageTarPath: withShell });
    expect(resShell.ok).toBe(false);
    expect(resShell.errors.some((e: string) => e.includes('/bin/sh'))).toBe(true);

    // 3. Adversarial: inject /lib/x86_64-linux-gnu/libc.so.6 -> FAIL
    const withLibc = makeSyntheticDockerSaveTar({
      copyrightLine,
      extraLayerEntries: [{ name: 'lib/x86_64-linux-gnu/libc.so.6', content: 'ELF' }],
    });
    const resLibc = mod.auditZeroGplDockerImageTar({ repoRoot: REPO_ROOT, imageTarPath: withLibc });
    expect(resLibc.ok).toBe(false);
    expect(resLibc.errors.some((e: string) => e.includes('libc.so.6'))).toBe(true);

    // 4. Adversarial: inject /var/lib/dpkg/status -> FAIL
    const withDpkg = makeSyntheticDockerSaveTar({
      copyrightLine,
      extraLayerEntries: [{ name: 'var/lib/dpkg/status', content: 'Package: base-files\n' }],
    });
    const resDpkg = mod.auditZeroGplDockerImageTar({ repoRoot: REPO_ROOT, imageTarPath: withDpkg });
    expect(resDpkg.ok).toBe(false);
    expect(resDpkg.errors.some((e: string) => e.includes('var/lib/dpkg/status'))).toBe(true);

    // 5. Adversarial: dynamic /app/xcad-server with DT_NEEDED libc.so.6 -> FAIL
    const withDynBin = makeSyntheticDockerSaveTar({
      copyrightLine,
      serverBin: buildMinimalDynamicElf64(),
    });
    const resDyn = mod.auditZeroGplDockerImageTar({ repoRoot: REPO_ROOT, imageTarPath: withDynBin });
    expect(resDyn.ok).toBe(false);
    expect(resDyn.errors.some((e: string) => /pure-static ELF64|DT_NEEDED/i.test(e))).toBe(true);

    // 6. Adversarial: root user instead of 10001:10001 -> FAIL
    const withRootUser = makeSyntheticDockerSaveTar({ copyrightLine, user: '0:0' });
    const resRoot = mod.auditZeroGplDockerImageTar({ repoRoot: REPO_ROOT, imageTarPath: withRootUser });
    expect(resRoot.ok).toBe(false);
    expect(resRoot.errors.some((e: string) => e.includes('10001:10001'))).toBe(true);

    // 7. Adversarial: lower layer contains /bin/bash masked by upper .wh.bash whiteout -> MUST STILL FAIL
    const withWhiteoutShell = makeSyntheticDockerSaveTar({
      copyrightLine,
      extraLayerEntries: [{ name: 'bin/bash', content: '#!/bin/bash\n' }],
      extraLayers: [[{ name: 'bin/.wh.bash', content: '' }]],
    });
    const resWhiteout = mod.auditZeroGplDockerImageTar({
      repoRoot: REPO_ROOT,
      imageTarPath: withWhiteoutShell,
    });
    expect(resWhiteout.ok).toBe(false);
    expect(resWhiteout.errors.some((e: string) => e.includes('/bin/bash'))).toBe(true);

    // 8. Adversarial: missing image config blob -> FAIL
    const missingCfg = makeSyntheticDockerSaveTar({ copyrightLine, omitConfig: true });
    const resMissingCfg = mod.auditZeroGplDockerImageTar({
      repoRoot: REPO_ROOT,
      imageTarPath: missingCfg,
    });
    expect(resMissingCfg.ok).toBe(false);
    expect(resMissingCfg.errors.some((e: string) => e.includes('missing image config blob'))).toBe(true);

    // 9. Adversarial: non-allowlisted EPL-2.0 license in SBOM -> FAIL
    const badSbom = JSON.stringify({
      bomFormat: 'CycloneDX',
      specVersion: '1.5',
      metadata: {
        component: {
          name: 'xCAD',
          copyright: copyrightLine,
          licenses: [{ license: { name: 'LicenseRef-Proprietary' } }],
        },
      },
      components: [
        { 'bom-ref': 'pkg:cargo/aws-lc-sys@0.48.0', type: 'library', name: 'aws-lc-sys', version: '0.48.0', purl: 'pkg:cargo/aws-lc-sys@0.48.0', licenses: [{ expression: 'ISC' }] },
        { 'bom-ref': 'pkg:npm/%40remixicon/vue@4.8.0', type: 'library', name: '@remixicon/vue', version: '4.8.0', purl: 'pkg:npm/%40remixicon/vue@4.8.0', licenses: [{ expression: 'Apache-2.0' }] },
        { 'bom-ref': 'pkg:npm/tailwindcss@4.3.5', type: 'library', name: 'tailwindcss', version: '4.3.5', purl: 'pkg:npm/tailwindcss@4.3.5', licenses: [{ expression: 'MIT' }] },
        { 'bom-ref': 'pkg:cargo/bad-copyleft@1.0.0', type: 'library', name: 'bad-copyleft', version: '1.0.0', purl: 'pkg:cargo/bad-copyleft@1.0.0', licenses: [{ expression: 'EPL-2.0' }] },
        ...Array.from({ length: 100 }, (_, i) => ({
          'bom-ref': `pkg:cargo/mock-${i}@1.0.0`,
          type: 'library',
          name: `mock-${i}`,
          version: '1.0.0',
          purl: `pkg:cargo/mock-${i}@1.0.0`,
          licenses: [{ expression: 'MIT' }],
        })),
      ],
    });
    const withBadSbom = makeSyntheticDockerSaveTar({ copyrightLine, sbomOverride: badSbom });
    const resBadSbom = mod.auditZeroGplDockerImageTar({ repoRoot: REPO_ROOT, imageTarPath: withBadSbom });
    expect(resBadSbom.ok).toBe(false);
    expect(resBadSbom.errors.some((e: string) => e.includes('EPL-2.0'))).toBe(true);

    // 10. Adversarial: non-executable file passed to auditBinaryAndSdk --binary -> FAIL
    const binCheck = mod.auditBinaryAndSdk({
      repoRoot: REPO_ROOT,
      binaryPath: path.join(REPO_ROOT, 'LICENSE'),
      sdkPath: null,
    });
    expect(binCheck.ok).toBe(false);
    expect(binCheck.errors.some((e: string) => /executable magic/i.test(e))).toBe(true);
  });
});
