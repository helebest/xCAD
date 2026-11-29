// @vitest-environment node
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

const repoRoot = path.resolve(import.meta.dirname, '..', '..', '..');
const checkLicensesPath = path.join(repoRoot, 'scripts', 'check-licenses.mjs');
const buildSlicesPath = path.join(repoRoot, 'scripts', 'build-cjk-slices.mjs');

interface CheckLicensesModule {
  auditAssetLicenses: (root?: string) => { checked: number; violations: string[] };
}

interface BuildSlicesModule {
  verifyCjkSlices: (root?: string) => { ok: boolean; errors: string[] };
}

describe('CJK .woff2 slices & assets/LICENSES.json policy gates', () => {
  it('verifies workspace CJK .woff2 slices, SHA256SUMS, OFL.txt, and <8 KiB metrics table offline', async () => {
    const mod = (await import(/* @vite-ignore */ buildSlicesPath)) as BuildSlicesModule;
    const res = mod.verifyCjkSlices(repoRoot);
    expect(res.errors).toEqual([]);
    expect(res.ok).toBe(true);
  });

  it('audits all workspace assets/** against assets/LICENSES.json with zero violations', async () => {
    const mod = (await import(/* @vite-ignore */ checkLicensesPath)) as CheckLicensesModule;
    const res = mod.auditAssetLicenses(repoRoot);
    expect(res.checked).toBeGreaterThanOrEqual(105);
    expect(res.violations).toEqual([]);
  });

  it('enforces OFL-1.1 strictly under assets/fonts-open/ with accompanying OFL.txt and rejects undeclared assets', async () => {
    const mod = (await import(/* @vite-ignore */ checkLicensesPath)) as CheckLicensesModule;
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-asset-lic-'));
    try {
      const assetsDir = path.join(tmp, 'assets');
      fs.mkdirSync(path.join(assetsDir, 'fonts-open', 'cjk-slices'), { recursive: true });
      fs.mkdirSync(path.join(assetsDir, 'patterns-open'), { recursive: true });

      const writeManifest = (entries: Array<{ pattern: string; license: string }>) => {
        fs.writeFileSync(
          path.join(assetsDir, 'LICENSES.json'),
          JSON.stringify({ version: 1, assets: entries }, null, 2),
          'utf8',
        );
      };

      // Case 1: OFL-1.1 font slice without OFL.txt fails.
      fs.writeFileSync(path.join(assetsDir, 'fonts-open', 'cjk-slices', 'slice-0.woff2'), 'w2');
      writeManifest([
        { pattern: 'LICENSES.json', license: 'Apache-2.0' },
        { pattern: 'fonts-open/cjk-slices/*.woff2', license: 'OFL-1.1' },
      ]);
      const missingOfl = mod.auditAssetLicenses(tmp);
      expect(missingOfl.violations.some((v) => v.includes('OFL.txt'))).toBe(true);

      // Case 2: Adding OFL.txt passes.
      fs.writeFileSync(path.join(assetsDir, 'fonts-open', 'cjk-slices', 'OFL.txt'), 'SIL OFL 1.1');
      writeManifest([
        { pattern: 'LICENSES.json', license: 'Apache-2.0' },
        { pattern: 'fonts-open/cjk-slices/OFL.txt', license: 'OFL-1.1' },
        { pattern: 'fonts-open/cjk-slices/*.woff2', license: 'OFL-1.1' },
      ]);
      expect(mod.auditAssetLicenses(tmp).violations).toEqual([]);

      // Case 3: OFL-1.1 outside assets/fonts-open/ is rejected.
      fs.writeFileSync(path.join(assetsDir, 'patterns-open', 'bad.pat'), '*BAD');
      writeManifest([
        { pattern: 'LICENSES.json', license: 'Apache-2.0' },
        { pattern: 'fonts-open/cjk-slices/OFL.txt', license: 'OFL-1.1' },
        { pattern: 'fonts-open/cjk-slices/*.woff2', license: 'OFL-1.1' },
        { pattern: 'patterns-open/bad.pat', license: 'OFL-1.1' },
      ]);
      const nonFontOfl = mod.auditAssetLicenses(tmp);
      expect(nonFontOfl.violations.some((v) => v.includes('assets/fonts-open/'))).toBe(true);

      // Case 4: Undeclared file under assets/** is rejected.
      fs.writeFileSync(path.join(assetsDir, 'patterns-open', 'undeclared.pat'), '*X');
      const undeclared = mod.auditAssetLicenses(tmp);
      expect(undeclared.violations.some((v) => v.includes('undeclared'))).toBe(true);
    } finally {
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });
});
