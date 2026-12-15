/**
 * CI original-IP & namespace hygiene gate for xCAD.
 *
 * Scans `crates/**`, `packages/**`, `assets/**`, `e2e/**`, and `docs/**` (skipping build artifacts
 * and binary files) to forbid third-party closed-source C++ symbol prefixes, disassembly
 * RVA citations, local host paths, competitor/RE terms, external sample filenames, and
 * external DXF class name literals outside the single allowlisted registry.
 *
 * Usage:
 *   node scripts/check-clean-room.mjs
 *   node scripts/check-clean-room.mjs --self-test
 */
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, '..');
const SCAN_ROOTS = ['crates', 'packages', 'assets', 'e2e', 'docs'];
const SKIP_DIRS = new Set(['target', 'node_modules', 'dist', '.git', '.verify', 'coverage', '.vite', '.impeccable']);
const BINARY_EXTS = new Set([
  '.wasm',
  '.cwasm',
  '.png',
  '.jpg',
  '.jpeg',
  '.gif',
  '.bmp',
  '.ico',
  '.ttf',
  '.ttc',
  '.otf',
  '.woff',
  '.woff2',
  '.shx',
  '.dwg',
  '.tar',
  '.xz',
  '.gz',
  '.zip',
  '.sqlite',
  '.db',
  '.bin',
]);

const CLASS_REGISTRY_ALLOWLIST = 'crates/xcad-dwg-sandbox/src/aec/class_registry.rs';
const PAT_ALIAS_ALLOWLIST_FILE = 'crates/xcad-vectorizer/src/pat.rs';
const PAT_ALIAS_ALLOWLIST_DIR = 'assets/patterns-open/';

const FORBIDDEN_RULES = [
  {
    id: 'third-party-cpp-symbol',
    regex: /\b(?:OdDb|OdGi|OdGe|ItDb|TDb|IcDb|McGi|GrData)[A-Za-z0-9_]*/,
    description: 'forbidden third-party closed-source C++ class/prefix symbol',
  },
  {
    id: 'disassembly-rva',
    regex: /\b(?:0x1[48][0-9a-fA-F]{6,7}|sub_[0-9a-fA-F]{6,}|FUN_[0-9a-fA-F]{6,}|RVA\s*[:=]?\s*0x[0-9a-fA-F]+)\b/,
    description: 'forbidden disassembly RVA hex citation',
  },
  {
    id: 'local-host-path',
    regex: /(?:[A-Za-z]:\\{1,2}Users\\{1,2}|[A-Za-z]:\/Users\/|\/Users\/[A-Za-z0-9._-]+\/|\/home\/[A-Za-z0-9._-]+\/)/i,
    description: 'forbidden local host user path',
  },
  {
    id: 'competitor-or-re-term',
    regex: /(?:\bGStarCAD\b|浩辰|\bDirty\s+Room\b|\bClean-Room\b|\brea-workshop\b|\bCISDI\b|中冶赛迪)/i,
    description: 'forbidden competitor or reverse-engineering term',
  },
  {
    id: 'external-sample-filename',
    regex: /(?:(?:地下室|车位|建筑平面|结构平面|机电综合|人防|给排水|电气|暖通)[^"'`\s/\\]*\.dwg|\b[0-9]{2,}[_-][^"'`\s/\\]+\.dwg\b)/i,
    description: 'forbidden external sample drawing filename',
  },
  {
    id: 'external-dxf-class-outside-registry',
    regex: /\b(?:TCH|IAEC|IHVAC|IWT|IELEC|IMEP)_[A-Z0-9_]+\b/i,
    description: 'external DXF class literal outside allowlisted class_registry.rs',
    allowlisted: (relPath) => relPath === CLASS_REGISTRY_ALLOWLIST,
  },
];

export function isPatAliasAllowlisted(relPath) {
  const norm = relPath.replace(/\\/g, '/');
  return (
    norm === PAT_ALIAS_ALLOWLIST_FILE ||
    (norm.startsWith(PAT_ALIAS_ALLOWLIST_DIR) && norm.endsWith('.pat'))
  );
}

export function isClassRegistryAllowlisted(relPath) {
  return relPath.replace(/\\/g, '/') === CLASS_REGISTRY_ALLOWLIST;
}

export function scanContent(relPath, text) {
  const norm = relPath.replace(/\\/g, '/');
  const violations = [];
  const lines = text.split(/\r?\n/);

  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    for (const rule of FORBIDDEN_RULES) {
      if (rule.allowlisted && rule.allowlisted(norm)) {
        continue;
      }
      const match = line.match(rule.regex);
      if (match) {
        violations.push({
          file: norm,
          line: i + 1,
          rule: rule.id,
          token: match[0],
          message: `${norm}:${i + 1}: ${rule.description} ("${match[0]}")`,
        });
      }
    }
  }
  return violations;
}

function isBinaryFile(fullPath) {
  const ext = path.extname(fullPath).toLowerCase();
  if (BINARY_EXTS.has(ext)) return true;
  let fd;
  try {
    fd = fs.openSync(fullPath, 'r');
    const buf = Buffer.alloc(4096);
    const bytesRead = fs.readSync(fd, buf, 0, buf.length, 0);
    for (let i = 0; i < bytesRead; i += 1) {
      if (buf[i] === 0) return true;
    }
    return false;
  } finally {
    if (fd !== undefined) fs.closeSync(fd);
  }
}

function walkFiles(dir, out) {
  if (!fs.existsSync(dir)) return;
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.isDirectory()) {
      if (!SKIP_DIRS.has(entry.name)) {
        walkFiles(path.join(dir, entry.name), out);
      }
    } else if (entry.isFile()) {
      const full = path.join(dir, entry.name);
      if (!isBinaryFile(full)) {
        out.push(full);
      }
    }
  }
}

export function scanWorkspace(root = repoRoot) {
  const files = [];
  for (const sub of SCAN_ROOTS) {
    walkFiles(path.join(root, sub), files);
  }
  const violations = [];
  for (const full of files) {
    const rel = path.relative(root, full).replace(/\\/g, '/');
    const text = fs.readFileSync(full, 'utf8');
    violations.push(...scanContent(rel, text));
  }
  return { scannedFiles: files.length, violations };
}

export function runSelfTest() {
  const failures = [];

  // 1. Allowlisted class_registry.rs passes with external DXF class literals.
  const vReg = scanContent(
    CLASS_REGISTRY_ALLOWLIST,
    'pub fn lookup(name: &str) -> bool { matches!(name, "TCH_WALL" | "TCH_OPENING" | "IAEC_WALL" | "IHVAC_DUCT" | "IWT_PIPE" | "IELEC_PANEL" | "IMEP_PIPE_FLANGE") }',
  );
  if (vReg.length !== 0) {
    failures.push(`allowlisted class_registry.rs should pass, got: ${JSON.stringify(vReg)}`);
  }

  // 2. Allowlisted pat.rs and assets/patterns-open/*.pat pass with standard CAD .pat aliases.
  const vPatRs = scanContent(
    PAT_ALIAS_ALLOWLIST_FILE,
    'const ALIASES: &[&str] = &["ANSI31", "AR-B816", "JIS_LC_20", "SOLID"];',
  );
  const vPatAsset = scanContent(
    'assets/patterns-open/xcad-standard.pat',
    '*ANSI31, 45-degree diagonal hatch\n45, 0,0, 0,0.125\n',
  );
  if (!isPatAliasAllowlisted(PAT_ALIAS_ALLOWLIST_FILE) || vPatRs.length !== 0 || vPatAsset.length !== 0) {
    failures.push('allowlisted .pat files should pass');
  }

  // 3. Non-allowlisted files (including docs/) MUST fail on forbidden symbols, RVAs, host paths, RE terms, and external class literals.
  const mustFailCases = [
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: 'const X: &str = "TCH_WALL";', rule: 'external-dxf-class-outside-registry' },
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: 'const x: &str = "tch_wall";', rule: 'external-dxf-class-outside-registry' },
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: 'const X: &str = "IAEC_WALL";', rule: 'external-dxf-class-outside-registry' },
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: 'const X: &str = "IHVAC_DUCT";', rule: 'external-dxf-class-outside-registry' },
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: 'const X: &str = "IWT_PIPE";', rule: 'external-dxf-class-outside-registry' },
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: 'const X: &str = "IELEC_BOX";', rule: 'external-dxf-class-outside-registry' },
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: 'const X: &str = "IMEP_PIPE_FLANGE";', rule: 'external-dxf-class-outside-registry' },
    { file: 'docs/spec.md', text: 'Wire name IAEC_OPENING must not appear in docs.', rule: 'external-dxf-class-outside-registry' },
    { file: 'docs/spec.md', text: 'Never cite C:\\Users\\dev\\file.rs in docs.', rule: 'local-host-path' },
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: 'struct OdDbEntity;', rule: 'third-party-cpp-symbol' },
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: 'fn test() { /* OdGiGeometry */ }', rule: 'third-party-cpp-symbol' },
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: '// see 0x18004A2B0', rule: 'disassembly-rva' },
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: '// C:\\Users\\dev\\Project\\foo', rule: 'local-host-path' },
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: 'const p = "C:\\\\Users\\\\dev\\\\foo";', rule: 'local-host-path' },
    { file: 'packages/xcad-sdk/src/other.ts', text: 'const p = "/Users/dev/project";', rule: 'local-host-path' },
    { file: 'packages/xcad-sdk/src/other.ts', text: 'const p = "/home/dev/project";', rule: 'local-host-path' },
    { file: 'packages/xcad-web/src/other.ts', text: '// GStarCAD comparison', rule: 'competitor-or-re-term' },
    { file: 'e2e/other.spec.ts', text: 'const s = "01_underground.dwg";', rule: 'external-sample-filename' },
  ];

  for (const tc of mustFailCases) {
    const v = scanContent(tc.file, tc.text);
    if (!v.some((item) => item.rule === tc.rule)) {
      failures.push(`expected rule "${tc.rule}" to fail on ${tc.file}, got: ${JSON.stringify(v)}`);
    }
  }

  return { ok: failures.length === 0, failures };
}

const isDirectRun =
  process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url;

if (isDirectRun) {
  const args = process.argv.slice(2);
  if (args.includes('--self-test')) {
    const res = runSelfTest();
    if (!res.ok) {
      console.error('[check-clean-room] SELF-TEST FAILED:');
      for (const f of res.failures) console.error(`  - ${f}`);
      process.exit(1);
    }
    console.log('[check-clean-room] PASS: self-test verified allowlists and forbidden token detection.');
    process.exit(0);
  }

  const { scannedFiles, violations } = scanWorkspace(repoRoot);
  if (violations.length > 0) {
    console.error(`[check-clean-room] FAILED (${violations.length} violation(s) across ${scannedFiles} files):`);
    for (const v of violations) {
      console.error(`  - ${v.message}`);
    }
    process.exit(1);
  }
  console.log(`[check-clean-room] PASS: ${scannedFiles} files scanned, 0 violations.`);
}
