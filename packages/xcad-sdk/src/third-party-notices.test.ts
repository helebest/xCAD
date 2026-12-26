import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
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

describe('generate-third-party-notices.mjs compliance & CycloneDX 1.5 SBOM', () => {
  it('generates deterministic THIRD_PARTY_NOTICES.txt, XCadSDK.js.LEGAL.txt, and valid CycloneDX 1.5 SBOM.cdx.json offline', async () => {
    const noticesMod = await import(
      pathToFileURL(path.join(REPO_ROOT, 'scripts', 'generate-third-party-notices.mjs')).href
    );
    const licenseMod = await import(
      pathToFileURL(path.join(REPO_ROOT, 'scripts', 'check-licenses.mjs')).href
    );

    const expectedCopyright = licenseMod.readProprietaryCopyrightLine(REPO_ROOT);
    const out1 = makeTempDir('xcad-notices-1-');
    const out2 = makeTempDir('xcad-notices-2-');

    const res1 = noticesMod.generateThirdPartyComplianceArtifacts({
      repoRoot: REPO_ROOT,
      outDir: out1,
    });
    const res2 = noticesMod.generateThirdPartyComplianceArtifacts({
      repoRoot: REPO_ROOT,
      outDir: out2,
    });

    expect(res1.copyrightLine).toBe(expectedCopyright);
    expect(res1.counts.cargo).toBeGreaterThan(150);
    expect(res1.counts.wasmCargo).toBeGreaterThan(10);
    expect(res1.counts.npm).toBeGreaterThan(20);

    const notices1 = fs.readFileSync(res1.noticesPath, 'utf8');
    const notices2 = fs.readFileSync(res2.noticesPath, 'utf8');
    const sbomRaw1 = fs.readFileSync(res1.sbomPath, 'utf8');
    const sbomRaw2 = fs.readFileSync(res2.sbomPath, 'utf8');
    const sdkLegal1 = fs.readFileSync(res1.sdkLegalPath, 'utf8');
    const sdkLegal2 = fs.readFileSync(res2.sdkLegalPath, 'utf8');

    // Byte-for-byte deterministic across runs
    expect(notices1).toBe(notices2);
    expect(sbomRaw1).toBe(sbomRaw2);
    expect(sdkLegal1).toBe(sdkLegal2);

    // THIRD_PARTY_NOTICES.txt checks: SSOT header, compound AND crates, @remixicon/vue, OFL, zero dev-only & zero GPL terms
    expect(notices1).toContain(expectedCopyright);
    expect(notices1).toContain('LicenseRef-Proprietary');
    expect(notices1).toContain('Component: aws-lc-sys ');
    expect(notices1).toContain('AWS Libcrypto (AWS-LC)');
    expect(notices1).toContain('BoringSSL');
    expect(notices1).toContain('OpenSSL');
    expect(notices1).toContain('Component: libmimalloc-sys ');
    expect(notices1).toContain('Microsoft Corporation, Daan Leijen');
    expect(notices1).toContain('Component: zstd-sys ');
    expect(notices1).toContain('Component: unicode-ident ');
    expect(notices1).toContain('Component: @remixicon/vue ');
    expect(notices1).toContain('Component: tailwindcss ');
    expect(notices1).toContain('Version 2.0, January 2004');
    expect(notices1).toContain('SIL OPEN FONT LICENSE Version 1.1');
    expect(notices1).toContain('elected permissive license: Apache-2.0 OR MIT');
    expect(notices1).not.toContain('Component: criterion ');
    expect(notices1).not.toContain('Component: proptest ');
    expect(notices1).not.toMatch(
      /^\s*GNU\s+(?:AFFERO\s+|LESSER\s+)?GENERAL\s+PUBLIC\s+LICENSE\s*\n\s*Version\s+\d/im,
    );

    // XCadSDK.js.LEGAL.txt checks: scoped to @remixicon/vue + xcad-core WASM crates only
    expect(sdkLegal1).toContain(expectedCopyright);
    expect(sdkLegal1).toContain('Component: @remixicon/vue ');
    expect(sdkLegal1).toContain('Version 2.0, January 2004');
    expect(sdkLegal1).toContain('Component: wasm-bindgen ');
    expect(sdkLegal1).toContain('Component: miniz_oxide ');
    expect(sdkLegal1).not.toContain('Component: axum ');
    expect(sdkLegal1).not.toContain('Component: rusqlite ');
    expect(sdkLegal1).not.toContain('Component: aws-lc-sys ');

    // CycloneDX 1.5 SBOM checks
    const sbom = JSON.parse(sbomRaw1);
    expect(sbom.bomFormat).toBe('CycloneDX');
    expect(sbom.specVersion).toBe('1.5');
    expect(sbom.serialNumber).toMatch(/^urn:uuid:[0-9a-f-]{36}$/);
    expect(sbom.metadata.component.name).toBe('xCAD');
    expect(sbom.metadata.component.copyright).toBe(expectedCopyright);
    expect(sbom.metadata.component.licenses).toEqual([
      { license: { name: 'LicenseRef-Proprietary' } },
    ]);

    const compByName = new Map(sbom.components.map((c: { name: string }) => [c.name, c]));
    expect(compByName.has('aws-lc-sys')).toBe(true);
    expect(compByName.has('libsqlite3-sys')).toBe(true);
    expect(compByName.has('zstd-sys')).toBe(true);
    expect(compByName.has('wasm-bindgen')).toBe(true);
    expect(compByName.has('@remixicon/vue')).toBe(true);
    expect(compByName.has('tailwindcss')).toBe(true);
    expect(compByName.has('vue')).toBe(true);
    expect(compByName.has('@fontsource/noto-sans-sc')).toBe(true);
    expect(compByName.has('criterion')).toBe(false);
    expect(compByName.has('proptest')).toBe(false);

    for (const comp of sbom.components) {
      expect(typeof comp.purl).toBe('string');
      expect(comp.purl.startsWith('pkg:')).toBe(true);
      const licExpr = comp.licenses?.[0]?.expression ?? '';
      expect(licExpr.length).toBeGreaterThan(0);
      expect(licExpr).not.toContain('/');
      expect(licExpr).not.toMatch(/\b(?:A?GPL|LGPL)\b/i);
    }

    const validRefs = new Set([
      sbom.metadata.component['bom-ref'],
      ...sbom.components.map((c: { 'bom-ref': string }) => c['bom-ref']),
    ]);
    expect(sbom.dependencies.length).toBe(validRefs.size);
    for (const edge of sbom.dependencies) {
      expect(validRefs.has(edge.ref)).toBe(true);
      for (const depRef of edge.dependsOn) {
        expect(validRefs.has(depRef)).toBe(true);
      }
    }
  });

  it('elects permissive licenses cleanly and rejects copyleft-only expressions', async () => {
    const noticesMod = await import(
      pathToFileURL(path.join(REPO_ROOT, 'scripts', 'generate-third-party-notices.mjs')).href
    );
    expect(noticesMod.normalizeElectedLicense('MIT/Apache-2.0')).toBe('MIT OR Apache-2.0');
    expect(noticesMod.normalizeElectedLicense('MIT OR Apache-2.0 OR LGPL-2.1-or-later')).toBe(
      'Apache-2.0 OR MIT',
    );
    expect(noticesMod.normalizeElectedLicense('Apache-2.0 AND ISC')).toBe('Apache-2.0 AND ISC');
    expect(() => noticesMod.normalizeElectedLicense('GPL-3.0-only')).toThrow(/copyleft/i);
    expect(() => noticesMod.normalizeElectedLicense('MIT AND GPL-2.0')).toThrow(/copyleft/i);
  });

  it('scans binary and SDK buffers for disallowed legacy/trademark tokens', async () => {
    const noticesMod = await import(
      pathToFileURL(path.join(REPO_ROOT, 'scripts', 'generate-third-party-notices.mjs')).href
    );

    const clean = noticesMod.scanBufferForForbiddenTokens(
      Buffer.from('xCAD pure Rust DWG engine + WebGL2 viewer', 'utf8'),
      'clean-sample',
    );
    expect(clean.ok).toBe(true);
    expect(clean.matches).toEqual([]);

    const dirtyPayload = Buffer.from(
      `prefix ${['Libre', 'DWG'].join('')} ${['wasm', 'time'].join('')} middle ${['Standard', 'Oda'].join('')} suffix ${['ODA', ' ', 'CRC'].join('')}`,
      'utf8',
    );
    const dirty = noticesMod.scanBufferForForbiddenTokens(dirtyPayload, 'dirty-sample');
    expect(dirty.ok).toBe(false);
    expect(dirty.matches.map((m: { id: string }) => m.id).sort()).toEqual([
      'legacy-aec-symbol',
      'legacy-crc-label',
      'legacy-gpl-cad',
      'legacy-wasi-runtime',
    ]);
  });

  it('stages THIRD_PARTY_NOTICES.txt, SBOM.cdx.json, and XCadSDK.js.LEGAL.txt in bare-metal and Docker offline bundles', async () => {
    const pkgRelease = await import(
      pathToFileURL(path.join(REPO_ROOT, 'scripts', 'package-release.mjs')).href
    );
    const pkgDocker = await import(
      pathToFileURL(path.join(REPO_ROOT, 'scripts', 'package-docker-offline.mjs')).href
    );
    const buildSdk = await import(
      pathToFileURL(path.join(REPO_ROOT, 'scripts', 'build-standalone-sdk.mjs')).href
    );
    const licenseMod = await import(
      pathToFileURL(path.join(REPO_ROOT, 'scripts', 'check-licenses.mjs')).href
    );

    const copyrightLine = licenseMod.readProprietaryCopyrightLine(REPO_ROOT);
    const banner = buildSdk.formatSdkLegalBanner(copyrightLine);
    expect(banner).toBe(
      `/*! xCAD SDK | ${copyrightLine} | Third-party notices: XCadSDK.js.LEGAL.txt */\n`,
    );

    const scratch = makeTempDir('xcad-stage-legal-');
    const mockWebDist = path.join(scratch, 'web-dist');
    const mockSdkDir = path.join(scratch, 'sdk');
    fs.mkdirSync(mockWebDist, { recursive: true });
    fs.mkdirSync(mockSdkDir, { recursive: true });
    fs.writeFileSync(path.join(mockWebDist, 'index.html'), '<!doctype html><html></html>\n', 'utf8');
    const mockBin = path.join(scratch, 'xcad-server');
    const mockSdk = path.join(mockSdkDir, 'XCadSDK.js');
    const mockSdkLegal = path.join(mockSdkDir, 'XCadSDK.js.LEGAL.txt');
    const mockNotices = path.join(scratch, 'THIRD_PARTY_NOTICES.txt');
    const mockSbom = path.join(scratch, 'SBOM.cdx.json');
    const mockImageTarGz = path.join(scratch, 'image.tar.gz');

    fs.writeFileSync(mockBin, Buffer.from('#!/bin/sh\necho ok\n', 'utf8'));
    fs.writeFileSync(mockSdk, `${banner}(function(){})();\n`, 'utf8');
    fs.writeFileSync(mockSdkLegal, `SDK LEGAL\r\n${copyrightLine}\r\n`, 'utf8');
    fs.writeFileSync(mockNotices, `NOTICES\r\n${copyrightLine}\r\n`, 'utf8');
    fs.writeFileSync(mockSbom, '{"bomFormat":"CycloneDX","specVersion":"1.5"}\r\n', 'utf8');
    fs.writeFileSync(mockImageTarGz, Buffer.from([0x1f, 0x8b, 0x08, 0x00]));

    const releaseStage = path.join(scratch, 'release-stage');
    pkgRelease.stageReleaseBundle({
      repoRoot: REPO_ROOT,
      target: 'linux-x64',
      version: '0.1.1',
      binaryPath: mockBin,
      webDistDir: mockWebDist,
      sdkUmdPath: mockSdk,
      sdkLegalPath: mockSdkLegal,
      noticesPath: mockNotices,
      sbomPath: mockSbom,
      outStageDir: releaseStage,
    });

    expect(fs.readFileSync(path.join(releaseStage, 'THIRD_PARTY_NOTICES.txt'), 'utf8')).toBe(
      `NOTICES\n${copyrightLine}\n`,
    );
    expect(
      fs.readFileSync(path.join(releaseStage, 'web-dist', 'THIRD_PARTY_NOTICES.txt'), 'utf8'),
    ).toBe(`NOTICES\n${copyrightLine}\n`);
    expect(
      fs.readFileSync(
        path.join(releaseStage, 'web-dist', 'statics', 'XCadSDK.js.LEGAL.txt'),
        'utf8',
      ),
    ).toBe(`SDK LEGAL\n${copyrightLine}\n`);
    expect(fs.readFileSync(path.join(releaseStage, 'SBOM.cdx.json'), 'utf8')).toBe(
      '{"bomFormat":"CycloneDX","specVersion":"1.5"}\n',
    );

    const dockerStage = path.join(scratch, 'docker-stage');
    pkgDocker.stageDockerOfflineBundle({
      repoRoot: REPO_ROOT,
      version: '0.1.1',
      arch: 'amd64',
      imageTarGzPath: mockImageTarGz,
      noticesPath: mockNotices,
      sbomPath: mockSbom,
      outStageDir: dockerStage,
    });

    expect(fs.readFileSync(path.join(dockerStage, 'THIRD_PARTY_NOTICES.txt'), 'utf8')).toBe(
      `NOTICES\n${copyrightLine}\n`,
    );
    expect(fs.readFileSync(path.join(dockerStage, 'SBOM.cdx.json'), 'utf8')).toBe(
      '{"bomFormat":"CycloneDX","specVersion":"1.5"}\n',
    );
  });
});
