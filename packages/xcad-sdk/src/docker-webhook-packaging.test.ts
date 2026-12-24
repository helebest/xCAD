import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';

const REPO_ROOT = path.resolve(import.meta.dirname, '../../..');
const tempDirs: string[] = [];

afterEach(() => {
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop();
    if (dir && fs.existsSync(dir)) {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  }
});

describe('Docker integrated-mode webhook bridge & SSRF compose wiring regression', () => {
  it('wires host.docker.internal:host-gateway and XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY in docker-compose.yml, .env.example, offline bundle, and CI smoke', async () => {
    const compose = fs.readFileSync(path.join(REPO_ROOT, 'docker-compose.yml'), 'utf8');
    expect(compose).toContain('extra_hosts:');
    expect(compose).toContain('host.docker.internal:host-gateway');
    expect(compose).toContain('XCAD_OPENAPI_ALLOWED_HOSTS');
    expect(compose).toContain('XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY');

    const envExample = fs.readFileSync(path.join(REPO_ROOT, '.env.example'), 'utf8');
    expect(envExample).toContain('XCAD_OPENAPI_ALLOWED_HOSTS');
    expect(envExample).toContain('XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY');
    expect(envExample).toContain('host.docker.internal');

    // Offline Docker bundle staging must preserve extra_hosts & XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY after stripping build:
    const offlineMod = await import(
      pathToFileURL(path.join(REPO_ROOT, 'scripts', 'package-docker-offline.mjs')).href
    );
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-offline-hook-'));
    tempDirs.push(tmp);
    const fakeImgTarGz = path.join(tmp, 'xcad-v0.1.0-amd64.tar.gz');
    fs.writeFileSync(fakeImgTarGz, 'mock-tar-gz', 'utf8');
    const stageDir = path.join(tmp, 'stage');
    offlineMod.stageDockerOfflineBundle({
      repoRoot: REPO_ROOT,
      arch: 'amd64',
      version: '0.1.0',
      gitSha: '1234567',
      gitTag: null,
      imageTarGzPath: fakeImgTarGz,
      outStageDir: stageDir,
    });
    const stagedCompose = fs.readFileSync(path.join(stageDir, 'docker-compose.yml'), 'utf8');
    expect(stagedCompose).not.toContain('build:');
    expect(stagedCompose).toContain('host.docker.internal:host-gateway');
    expect(stagedCompose).toContain('XCAD_OPENAPI_ALLOW_PRIVATE_NOTIFY');

    // GitHub Actions CI Docker smoke must exercise cross-container /openapi/v1/conversions + full 4-way (Host/Docker) matrix
    const ciYml = fs.readFileSync(path.join(REPO_ROOT, '.github/workflows/ci.yml'), 'utf8');
    expect(ciYml).toContain('host.docker.internal:host-gateway');
    expect(ciYml).toContain('/openapi/v1/conversions');
    expect(ciYml).toContain('verify-docker-4way-matrix.mjs');
    expect(fs.existsSync(path.join(REPO_ROOT, 'scripts/verify-docker-4way-matrix.mjs'))).toBe(true);
  });
});
