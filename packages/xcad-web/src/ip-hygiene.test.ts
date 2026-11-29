import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { describe, expect, it } from 'vitest';

const gateScriptName = ['check', 'clean', 'room'].join('-') + '.mjs';
const gateScriptUrl = pathToFileURL(
  path.resolve(import.meta.dirname, '..', '..', '..', 'scripts', gateScriptName),
).href;

interface GateModule {
  isClassRegistryAllowlisted: (relPath: string) => boolean;
  isPatAliasAllowlisted: (relPath: string) => boolean;
  runSelfTest: () => { ok: boolean; failures: string[] };
  scanContent: (relPath: string, text: string) => Array<{ rule: string; message: string }>;
  scanWorkspace: () => { scannedFiles: number; violations: Array<{ message: string }> };
}

describe('original-IP & namespace static gate', () => {
  it('passes built-in self-test verifying allowlists and forbidden token detection', async () => {
    const mod = (await import(gateScriptUrl)) as GateModule;
    const result = mod.runSelfTest();
    expect(result.failures).toEqual([]);
    expect(result.ok).toBe(true);
  });

  it('allowlists only class_registry.rs for external DXF class keys and pat.rs/.pat for hatch aliases', async () => {
    const mod = (await import(gateScriptUrl)) as GateModule;
    const classKey = ['TCH', 'WALL'].join('_');
    expect(mod.isClassRegistryAllowlisted('crates/xcad-dwg-sandbox/src/aec/class_registry.rs')).toBe(
      true,
    );
    expect(
      mod.scanContent('crates/xcad-dwg-sandbox/src/aec/class_registry.rs', `const K = "${classKey}";`),
    ).toEqual([]);
    expect(
      mod
        .scanContent('crates/xcad-dwg-sandbox/src/proxy_graphics.rs', `const K = "${classKey}";`)
        .map((v) => v.rule),
    ).toContain('external-dxf-class-outside-registry');

    expect(mod.isPatAliasAllowlisted('crates/xcad-vectorizer/src/pat.rs')).toBe(true);
    expect(mod.isPatAliasAllowlisted('assets/patterns-open/xcad-standard.pat')).toBe(true);
  });

  it('rejects forbidden third-party prefixes, disassembly RVAs, host paths, and competitor terms', async () => {
    const mod = (await import(gateScriptUrl)) as GateModule;
    const cppSym = ['Od', 'Db', 'Polyline'].join('');
    const rvaLit = ['0x18', '004A2B0'].join('');
    const winPath = ['C:', 'Users', 'dev', 'file.txt'].join('\\');
    const compName = ['GStar', 'CAD'].join('');

    expect(mod.scanContent('crates/xcad-core/src/lib.rs', cppSym).length).toBeGreaterThan(0);
    expect(mod.scanContent('crates/xcad-core/src/lib.rs', `// ${rvaLit}`).length).toBeGreaterThan(0);
    expect(mod.scanContent('packages/xcad-sdk/src/index.ts', winPath).length).toBeGreaterThan(0);
    expect(mod.scanContent('e2e/sample.spec.ts', compName).length).toBeGreaterThan(0);
  });

  it('reports zero violations across the entire repository workspace', async () => {
    const mod = (await import(gateScriptUrl)) as GateModule;
    const { scannedFiles, violations } = mod.scanWorkspace();
    expect(scannedFiles).toBeGreaterThan(0);
    expect(violations).toEqual([]);
  });
});
