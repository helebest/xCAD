/**
 * CI original-IP, namespace hygiene, tracked-link & local-archive isolation gate for xCAD.
 *
 * Scans all tracked non-binary files (`git ls-files`) across the repository to enforce:
 *  - Zero blocked Office document containers (.docx/.xlsx/.pptx/.doc/.xls/.ppt) in Git.
 *  - Zero blocked third-party C++ prefixes, vendor/RE/trademark/runtime tokens via
 *    SHA-256 hash matching (zero sensitive plaintext stored in this script).
 *  - Zero disassembly RVA citations, local host user paths, external sample .dwg filenames,
 *    or external DXF class literals outside the single allowlisted registry.
 *  - Zero references to the local-only internal archive dot-directory in any tracked file
 *    (except `.gitignore`'s single ignore rule) or outgoing branch commit messages.
 *  - Every relative Markdown link in tracked `.md` files resolves to a tracked Git path.
 *
 * Usage:
 *   node scripts/check-clean-room.mjs
 *   node scripts/check-clean-room.mjs --self-test
 */
import { execFileSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, '..');

const SKIP_DIRS = new Set(['target', 'node_modules', 'dist', '.git', '.verify', 'coverage', '.vite']);
const FORBIDDEN_OFFICE_EXTS = new Set(['.docx', '.xlsx', '.pptx', '.doc', '.xls', '.ppt']);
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

// SHA-256 digests of normalized forbidden tokens (zero sensitive plaintext in script).
const INTERNAL_ARCHIVE_DOTDIR_HASH =
  '2a198d06365d413e2b3c275f22cb5809bce335e2f177c92d6eb3587af7257d1f';

const BLOCKED_SINGLE_WORD_HASHES = new Set([
  '0f1a60a262855b912dc03511c041743d05320ca8a6be7c361aec83a22dc68dc1',
  'ebcfdc496d040c5436ffc8a7020cd7d34a9681cac1ac6b91e28499ee351a7d8a',
  '4cff29b05ff4d962b957ccf26a2ac9400a08a077e3cabaf50fb7992adbd576e6',
  'cc3d8230f3b7ceb6ef7e925cb7dce810d2ec2f04de2b160d80a31c90a5cdb0d3',
  'd637e7365957f545b407afce3166a1e6dc147948de705623d75e2e5b8853d590',
  '1ad12489412e99b1a1f84edf068d0f5c8c3a7f150737635ad5687c2a24896833',
  '68c971d40fbdc7758dc331c6d7fac3ce1fb9c038fbdcb53ee9d1b82806271210',
  '2bf686b8667948febd14dbe812664bca1b93f7ecd3726c25e85f20e7e6991a99',
]);

const BLOCKED_BIGRAM_HASHES = new Set([
  '082648827e39151b3841d05c5a8bb07831e6ab6208cc3d71b1ebcc750c01d5ea',
  '37c906fd395ead03cf949de41398ba444d6951f284bef053d325e24cd332c070',
  'a077163f5bc291c2580cbe61ce7fad9db71c30768b4f1ec27c125214172510cc',
  '4cc8c99b9dae069e3ae1794031b0805b9d1ace3048a7b9dc683f3c75d21260a4',
  'd7f20cb9fab3dc5be55d090cbb319ec83e0b2face94ba6867337668553a9fc91',
  '4fd3df247436a673253e20d404de5b38bde51cc47d4adf7fbb65cee0193531e3',
  '0d48ca38c4cdd8a792c8dcf1900e62052602fad53923c04e0bb10cca2221cdd0',
  'ad035d271a508107ceb9bbcba105b60ba3d034afddbff1a7a8c2396c157b21f8',
]);

const BLOCKED_CPP_PREFIX_HASHES = new Set([
  '2215a013a04a5a741491af62183953f05769dbfba1ce21eb3e32e31bf920e4e1',
  '3051ab57cfd4ef08820a733ad2e1c357943a3a9be46c1894afbde8e42401d409',
  '7c217226cd606e88904d86eee91ec837749cc4396cdfc2374d96029b6d34f0f6',
  'ab889fcc8cb4f83115e2b04ba0896cc5e012c754989cdfcdb9627b6ce46081b6',
  '72efa7fc6186aa10e9744b926f6bc5c699d7f1b2c35650f5a5136db811542fb9',
  '6a608cef9f927915d6cb605ad0a51d96a8086775a6acb0d99911e9a18c10a132',
  'a5d9c2ee7129ec5b896c724e92aac95e11b21cb8cd807679c979349e9edd43a6',
  '216d7cbfc50b1b0a6170ff4f36937e15c307659a990398f14abdfa13f3b4f8b2',
]);

const BLOCKED_CJK_GENERAL_HASHES = new Set([
  'd0be46670c44ee22b11c9b3be8d3802ce49c59947d9aad2cdc0217a44ed4d956',
  'effea142bc3b17827d08120347bc2b83db634c7effd7fc01617fbb714f950897',
]);

const BLOCKED_CJK_DWG_STEM_HASHES = new Set([
  '9050e4611eecd9f78e065278980be165ac7cca1a84df9837ecb73a7b5516c1d1',
  '2cd5d70b51daaa906f3daf2e60cc1f8533fc393c4401c7bf4b0f2b91d1f0906a',
  '47f7b359f89c09d886d82d86856c18bd45fbd0a60b7893f378e311bd67122626',
  '4db95f2a1c0c82b2f452716810c8248d279424a1c7fdd9316f29e6feb20c5bf8',
  '8307216cca8dc9f1ee6d8d117b4b67441af279a9716f095d79f06c620a63d48a',
  '0b3b6b6247ca9c244ef18257ddf8ea65457457a75c0977f3385fe1b52d071c22',
  'fd79acd1e0fe4a986a51edf50eee8560dfbf9671c1fcbe0e43164ad983d040f8',
  'b05ce43d3d5a109fd52123eb1ca30265f93e32fc240115424975bbfdc6d3306a',
  '06d4b54effc5fb5e2f319e628e4d181a236099f1310971a5322327683858c09b',
]);

// Matches our own gate script and repo rule filenames without exempting general prose.
const SELF_SCRIPT_REF_RE = new RegExp(
  `\\b(?:check[-:]${['clean', 'room'].join('-')}(?:\\.mjs)?|${['clean', 'room'].join('_')}(?:_guides)?\\.md)\\b`,
  'gi',
);
const DISASSEMBLY_RVA_RE =
  /\b(?:0x1[48][0-9a-fA-F]{6,7}|sub_[0-9a-fA-F]{6,}|FUN_[0-9a-fA-F]{6,}|RVA\s*[:=]?\s*0x[0-9a-fA-F]+)\b/;
const LOCAL_HOST_PATH_RE =
  /(?:[A-Za-z]:\\{1,2}Users\\{1,2}|[A-Za-z]:\/Users\/|\/Users\/[A-Za-z0-9._-]+\/|\/home\/[A-Za-z0-9._-]+\/)/i;
const EXTERNAL_DXF_CLASS_RE = /\b(?:TCH|IAEC|IHVAC|IWT|IELEC|IMEP)_[A-Z0-9_]+\b/i;
const DWG_FILENAME_RE = /([^\s"'`/\\()[\]{}<>,;:!?=]+)\.dwg\b/gi;
const NUMERIC_SAMPLE_DWG_RE = /(?:^|\.)[0-9]{2,}[_-].+$/;

export function sha256Hex(value) {
  return crypto.createHash('sha256').update(value).digest('hex');
}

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

function splitCamelCaseTokens(rawIdent) {
  return rawIdent
    .replace(/([a-z0-9])([A-Z])/g, '$1 $2')
    .replace(/([A-Z]+)([A-Z][a-z])/g, '$1 $2')
    .split(/[\s_-]+/)
    .filter(Boolean);
}

function scanHashedTextLine(normPath, lineNum, line, violations, overrides = {}) {
  const singleHashes = overrides.singleHashes ?? BLOCKED_SINGLE_WORD_HASHES;
  const bigramHashes = overrides.bigramHashes ?? BLOCKED_BIGRAM_HASHES;
  const cppPrefixHashes = overrides.cppPrefixHashes ?? BLOCKED_CPP_PREFIX_HASHES;
  const cjkGeneralHashes = overrides.cjkGeneralHashes ?? BLOCKED_CJK_GENERAL_HASHES;
  const cjkDwgStemHashes = overrides.cjkDwgStemHashes ?? BLOCKED_CJK_DWG_STEM_HASHES;
  const internalArchiveHash = overrides.internalArchiveHash ?? INTERNAL_ARCHIVE_DOTDIR_HASH;

  // 1. Local-only internal archive dot-directory reference check (allow only `.gitignore` ignore line).
  const dotSegments = line.match(/\.[A-Za-z0-9_-]+/g) ?? [];
  for (const seg of dotSegments) {
    if (sha256Hex(seg.toLowerCase()) === internalArchiveHash) {
      const trimmed = line.trim();
      const isAllowedGitignoreLine =
        normPath === '.gitignore' &&
        trimmed.startsWith('/') &&
        trimmed.endsWith('/') &&
        sha256Hex(trimmed.slice(1, -1).toLowerCase()) === internalArchiveHash;
      if (!isAllowedGitignoreLine) {
        violations.push({
          file: normPath,
          line: lineNum,
          rule: 'forbidden-internal-archive-ref',
          token: '<redacted-dotdir>',
          message: `${normPath}:${lineNum}: forbidden reference to local-only internal archive directory`,
        });
        break;
      }
    }
  }

  // 2. Third-party closed-source C++ symbol prefix hashes (exact-case 3/4/6-char prefixes).
  const identifiers = line.match(/\b[A-Za-z][A-Za-z0-9_]*\b/g) ?? [];
  for (const ident of identifiers) {
    let matchedPrefix = false;
    for (const len of [3, 4, 6]) {
      if (ident.length >= len && cppPrefixHashes.has(sha256Hex(ident.slice(0, len)))) {
        violations.push({
          file: normPath,
          line: lineNum,
          rule: 'third-party-cpp-symbol',
          token: ident,
          message: `${normPath}:${lineNum}: forbidden third-party C++ prefix symbol ("${ident}")`,
        });
        matchedPrefix = true;
        break;
      }
    }
    if (matchedPrefix) break;
  }

  // 3. Normalized ASCII single-word & contiguous bigram SHA-256 matching.
  // Bigrams only join adjacent words separated by whitespace, hyphen, underscore, or CamelCase
  // (never across punctuation like quotes/commas/brackets).
  const sanitized = line.replace(SELF_SCRIPT_REF_RE, ' ');
  const phraseChunks = sanitized.match(/[A-Za-z0-9]+(?:[\s_-]+[A-Za-z0-9]+)*/g) ?? [];
  let matchedHashedTerm = false;

  for (const chunk of phraseChunks) {
    const rawWords = chunk.match(/[A-Za-z0-9]+/g) ?? [];
    const subWords = [];
    for (const rawWord of rawWords) {
      const lowerWhole = rawWord.toLowerCase();
      if (singleHashes.has(sha256Hex(lowerWhole))) {
        violations.push({
          file: normPath,
          line: lineNum,
          rule: 'blocked-hashed-term',
          token: rawWord,
          message: `${normPath}:${lineNum}: forbidden vendor, runtime, trademark, or RE term ("${rawWord}")`,
        });
        matchedHashedTerm = true;
        break;
      }
      const camelParts = splitCamelCaseTokens(rawWord);
      for (const part of camelParts) {
        const lowerPart = part.toLowerCase();
        if (singleHashes.has(sha256Hex(lowerPart))) {
          violations.push({
            file: normPath,
            line: lineNum,
            rule: 'blocked-hashed-term',
            token: rawWord,
            message: `${normPath}:${lineNum}: forbidden vendor, runtime, trademark, or RE term ("${rawWord}")`,
          });
          matchedHashedTerm = true;
          break;
        }
        subWords.push(lowerPart);
      }
      if (matchedHashedTerm) break;
    }
    if (matchedHashedTerm) break;

    for (let i = 0; i + 1 < subWords.length; i += 1) {
      const bigram = `${subWords[i]} ${subWords[i + 1]}`;
      if (bigramHashes.has(sha256Hex(bigram))) {
        violations.push({
          file: normPath,
          line: lineNum,
          rule: 'blocked-hashed-term',
          token: bigram,
          message: `${normPath}:${lineNum}: forbidden vendor, trademark, or RE phrase ("${bigram}")`,
        });
        matchedHashedTerm = true;
        break;
      }
    }
    if (matchedHashedTerm) break;
  }

  // 4. General CJK n-gram SHA-256 matching (window lengths 2..=4).
  const cjkRuns = line.match(/[\u4E00-\u9FFF]+/g) ?? [];
  let matchedCjk = false;
  for (const run of cjkRuns) {
    for (let n = 2; n <= 4 && !matchedCjk; n += 1) {
      for (let start = 0; start + n <= run.length; start += 1) {
        const gram = run.slice(start, start + n);
        if (cjkGeneralHashes.has(sha256Hex(gram))) {
          violations.push({
            file: normPath,
            line: lineNum,
            rule: 'blocked-hashed-term',
            token: gram,
            message: `${normPath}:${lineNum}: forbidden competitor or client term ("${gram}")`,
          });
          matchedCjk = true;
          break;
        }
      }
    }
    if (matchedCjk) break;
  }

  // 5. External sample .dwg filename detection (numeric prefix or hashed CJK stem n-grams).
  DWG_FILENAME_RE.lastIndex = 0;
  let dwgMatch;
  while ((dwgMatch = DWG_FILENAME_RE.exec(line)) !== null) {
    const stem = dwgMatch[1];
    let badDwg = NUMERIC_SAMPLE_DWG_RE.test(stem);
    if (!badDwg) {
      const stemCjkRuns = stem.match(/[\u4E00-\u9FFF]+/g) ?? [];
      for (const run of stemCjkRuns) {
        for (let n = 2; n <= 4 && !badDwg; n += 1) {
          for (let start = 0; start + n <= run.length; start += 1) {
            if (cjkDwgStemHashes.has(sha256Hex(run.slice(start, start + n)))) {
              badDwg = true;
              break;
            }
          }
        }
        if (badDwg) break;
      }
    }
    if (badDwg) {
      violations.push({
        file: normPath,
        line: lineNum,
        rule: 'external-sample-filename',
        token: dwgMatch[0],
        message: `${normPath}:${lineNum}: forbidden external sample drawing filename ("${dwgMatch[0]}")`,
      });
      break;
    }
  }
}

export function scanContent(relPath, text, options = {}) {
  const norm = relPath.replace(/\\/g, '/');
  const violations = [];
  const lines = text.split(/\r?\n/);

  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    const lineNum = i + 1;

    scanHashedTextLine(norm, lineNum, line, violations, options);

    const rvaMatch = line.match(DISASSEMBLY_RVA_RE);
    if (rvaMatch) {
      violations.push({
        file: norm,
        line: lineNum,
        rule: 'disassembly-rva',
        token: rvaMatch[0],
        message: `${norm}:${lineNum}: forbidden disassembly RVA hex citation ("${rvaMatch[0]}")`,
      });
    }

    const hostPathMatch = line.match(LOCAL_HOST_PATH_RE);
    if (hostPathMatch) {
      violations.push({
        file: norm,
        line: lineNum,
        rule: 'local-host-path',
        token: hostPathMatch[0],
        message: `${norm}:${lineNum}: forbidden local host user path ("${hostPathMatch[0]}")`,
      });
    }

    if (!isClassRegistryAllowlisted(norm)) {
      const dxfClassMatch = line.match(EXTERNAL_DXF_CLASS_RE);
      if (dxfClassMatch) {
        violations.push({
          file: norm,
          line: lineNum,
          rule: 'external-dxf-class-outside-registry',
          token: dxfClassMatch[0],
          message: `${norm}:${lineNum}: external DXF class literal outside allowlisted class_registry.rs ("${dxfClassMatch[0]}")`,
        });
      }
    }
  }
  return violations;
}

export function scanMarkdownLinks(relPath, text, trackedSet, trackedDirs) {
  const norm = relPath.replace(/\\/g, '/');
  const violations = [];
  const lines = text.split(/\r?\n/);
  let inFence = false;

  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    if (/^\s*```/.test(line)) {
      inFence = !inFence;
      continue;
    }
    if (inFence) continue;

    const stripped = line.replace(/`[^`]*`/g, '');
    const linkRe = /!?\[[^\]]*\]\(([^)]+)\)/g;
    let m;
    while ((m = linkRe.exec(stripped)) !== null) {
      let target = m[1].trim();
      if (target.startsWith('<') && target.endsWith('>')) {
        target = target.slice(1, -1).trim();
      }
      target = target.split(/\s+/)[0];
      if (!target || target.startsWith('#') || /^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(target)) {
        continue;
      }
      const withoutFrag = target.split('#')[0].split('?')[0];
      if (!withoutFrag) continue;

      let decoded;
      try {
        decoded = decodeURIComponent(withoutFrag);
      } catch {
        decoded = withoutFrag;
      }

      const resolved = decoded.startsWith('/')
        ? path.posix.normalize(decoded.slice(1))
        : path.posix.normalize(path.posix.join(path.posix.dirname(norm), decoded));
      const trimmed = resolved.replace(/\/+$/, '');
      if (
        !trimmed ||
        trimmed === '.' ||
        trimmed.startsWith('..') ||
        (!trackedSet.has(trimmed) && !trackedDirs.has(trimmed))
      ) {
        violations.push({
          file: norm,
          line: i + 1,
          rule: 'broken-markdown-link',
          token: target,
          message: `${norm}:${i + 1}: relative Markdown link "${target}" does not resolve to a tracked Git path ("${trimmed}")`,
        });
      }
    }
  }
  return violations;
}

export function scanCommitMessages(root = repoRoot) {
  const violations = [];
  const envRange = process.env.XCAD_COMMIT_RANGE?.trim();
  let revListArgs = null;

  if (envRange) {
    revListArgs = envRange.includes('..') ? ['rev-list', envRange] : ['rev-list', '-n', '1', envRange];
  } else {
    const hasRef = (ref) => {
      try {
        execFileSync('git', ['rev-parse', '--verify', '--quiet', ref], {
          cwd: root,
          stdio: ['ignore', 'ignore', 'ignore'],
        });
        return true;
      } catch {
        return false;
      }
    };
    if (hasRef('origin/main')) {
      revListArgs = ['rev-list', 'origin/main..HEAD'];
    } else if (hasRef('HEAD~1')) {
      revListArgs = ['rev-list', 'HEAD~1..HEAD'];
    } else if (hasRef('HEAD')) {
      revListArgs = ['rev-list', '-n', '1', 'HEAD'];
    } else {
      return violations;
    }
  }

  let shas = [];
  try {
    const out = execFileSync('git', revListArgs, {
      cwd: root,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
    }).trim();
    shas = out ? out.split(/\r?\n/).filter(Boolean) : [];
  } catch {
    return violations;
  }

  for (const sha of shas) {
    const msg = execFileSync('git', ['log', '-1', '--pretty=%B', sha], {
      cwd: root,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
    });
    const dotSegments = msg.match(/\.[A-Za-z0-9_-]+/g) ?? [];
    for (const seg of dotSegments) {
      if (sha256Hex(seg.toLowerCase()) === INTERNAL_ARCHIVE_DOTDIR_HASH) {
        violations.push({
          file: `commit:${sha.slice(0, 12)}`,
          line: 1,
          rule: 'forbidden-internal-archive-ref',
          token: '<redacted-dotdir>',
          message: `commit ${sha.slice(0, 12)}: commit message must not reference local-only internal archive directory`,
        });
        break;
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

function walkFilesFallback(root, dir, out) {
  if (!fs.existsSync(dir)) return;
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.isDirectory()) {
      if (!SKIP_DIRS.has(entry.name)) {
        walkFilesFallback(root, path.join(dir, entry.name), out);
      }
    } else if (entry.isFile()) {
      out.push(path.relative(root, path.join(dir, entry.name)).replace(/\\/g, '/'));
    }
  }
}

function listTrackedFiles(root) {
  try {
    const raw = execFileSync('git', ['ls-files', '-z'], {
      cwd: root,
      encoding: 'utf8',
      maxBuffer: 32 * 1024 * 1024,
      stdio: ['ignore', 'pipe', 'ignore'],
    });
    return {
      isGit: true,
      files: raw.split('\0').filter(Boolean).map((p) => p.replace(/\\/g, '/')),
    };
  } catch {
    const files = [];
    walkFilesFallback(root, root, files);
    return { isGit: false, files };
  }
}

export function scanWorkspace(root = repoRoot) {
  const { isGit, files } = listTrackedFiles(root);
  const trackedSet = new Set(files);
  const trackedDirs = new Set();
  for (const rel of files) {
    let dir = path.posix.dirname(rel);
    while (dir && dir !== '.') {
      trackedDirs.add(dir);
      dir = path.posix.dirname(dir);
    }
  }

  const violations = [];
  let scannedFiles = 0;

  for (const rel of files) {
    const pathDotSegs = rel.match(/\.[A-Za-z0-9_-]+/g) ?? [];
    if (pathDotSegs.some((seg) => sha256Hex(seg.toLowerCase()) === INTERNAL_ARCHIVE_DOTDIR_HASH)) {
      violations.push({
        file: rel,
        line: 1,
        rule: 'forbidden-internal-archive-ref',
        token: '<redacted-dotdir>',
        message: `${rel}: files inside local-only internal archive directory must never be tracked in Git`,
      });
      continue;
    }

    const ext = path.posix.extname(rel).toLowerCase();
    if (FORBIDDEN_OFFICE_EXTS.has(ext)) {
      violations.push({
        file: rel,
        line: 1,
        rule: 'forbidden-office-document',
        token: ext,
        message: `${rel}: binary Office container ("${ext}") is forbidden in tracked Git history`,
      });
      continue;
    }

    const full = path.join(root, rel);
    if (!fs.existsSync(full)) continue;
    const stat = fs.lstatSync(full);
    if (!stat.isFile() || stat.isSymbolicLink()) continue;
    if (isBinaryFile(full)) continue;

    scannedFiles += 1;
    const text = fs.readFileSync(full, 'utf8');
    violations.push(...scanContent(rel, text));
    if (ext === '.md') {
      violations.push(...scanMarkdownLinks(rel, text, trackedSet, trackedDirs));
    }
  }

  if (isGit) {
    violations.push(...scanCommitMessages(root));
  }

  return { scannedFiles, violations };
}

export function runSelfTest() {
  const failures = [];

  // 1. Allowlisted class_registry.rs passes with external DXF class literals.
  const extClassPrefixA = ['TCH', 'WALL'].join('_');
  const extClassPrefixB = ['IAEC', 'WALL'].join('_');
  const extClassPrefixC = ['IHVAC', 'DUCT'].join('_');
  const extClassPrefixD = ['IWT', 'PIPE'].join('_');
  const extClassPrefixE = ['IELEC', 'PANEL'].join('_');
  const extClassPrefixF = ['IMEP', 'PIPE_FLANGE'].join('_');
  const vReg = scanContent(
    CLASS_REGISTRY_ALLOWLIST,
    `pub fn lookup(name: &str) -> bool { matches!(name, "${extClassPrefixA}" | "${extClassPrefixB}" | "${extClassPrefixC}" | "${extClassPrefixD}" | "${extClassPrefixE}" | "${extClassPrefixF}") }`,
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

  // 3. Synthetic canary hash tests (zero real sensitive plaintext in self-test).
  const canarySingle = 'syntheticcanaryvendor';
  const canaryBigram = 'synthetic alpha';
  const canaryCpp = 'ZyQx';
  const canaryCjk = '\u793A\u4F8B\u7981\u8BCD';
  const canaryDwgCjk = '\u793A\u4F8B\u56FE\u7EB8';
  const canaryDotDir = '.syntheticarchive';

  const syntheticOpts = {
    singleHashes: new Set([sha256Hex(canarySingle)]),
    bigramHashes: new Set([sha256Hex(canaryBigram)]),
    cppPrefixHashes: new Set([sha256Hex(canaryCpp)]),
    cjkGeneralHashes: new Set([sha256Hex(canaryCjk)]),
    cjkDwgStemHashes: new Set([sha256Hex(canaryDwgCjk)]),
    internalArchiveHash: sha256Hex(canaryDotDir),
  };

  const canaryCases = [
    { file: 'packages/xcad-web/src/a.ts', text: `// ${canarySingle} adapter`, rule: 'blocked-hashed-term' },
    { file: 'packages/xcad-web/src/a.ts', text: 'const x = SyntheticAlphaEngine;', rule: 'blocked-hashed-term' },
    { file: 'crates/xcad-dwg-sandbox/src/a.rs', text: `struct ${canaryCpp}Entity;`, rule: 'third-party-cpp-symbol' },
    { file: 'docs/spec.md', text: `禁止出现${canaryCjk}字样`, rule: 'blocked-hashed-term' },
    { file: 'e2e/test.spec.ts', text: `const f = "${canaryDwgCjk}_v1.dwg";`, rule: 'external-sample-filename' },
    { file: 'README.md', text: `See ${canaryDotDir}/spec.md`, rule: 'forbidden-internal-archive-ref' },
  ];

  for (const tc of canaryCases) {
    const v = scanContent(tc.file, tc.text, syntheticOpts);
    if (!v.some((item) => item.rule === tc.rule)) {
      failures.push(`synthetic canary "${tc.rule}" failed on ${tc.file}, got: ${JSON.stringify(v)}`);
    }
  }

  // Verify `.gitignore` single exact ignore line passes while any other `.gitignore` mention fails.
  const okIgnore = scanContent('.gitignore', `/${canaryDotDir}/\n`, syntheticOpts);
  if (okIgnore.length !== 0) {
    failures.push(`exact .gitignore archive ignore line should pass, got: ${JSON.stringify(okIgnore)}`);
  }
  const badIgnoreComment = scanContent('.gitignore', `# see ${canaryDotDir}\n`, syntheticOpts);
  if (!badIgnoreComment.some((item) => item.rule === 'forbidden-internal-archive-ref')) {
    failures.push('non-ignore comment mentioning internal archive in .gitignore must fail');
  }

  // 4. Structural rule tests (dynamically assembled so this file passes its own full-repo scan).
  const winHostPath = ['C:', 'Users', 'dev', 'file.rs'].join('\\');
  const winEscPath = ['C:', 'Users', 'dev', 'foo'].join('\\\\');
  const macHostPath = ['', 'Users', 'dev', 'project'].join('/');
  const linuxHostPath = ['', 'home', 'dev', 'project'].join('/');
  const rvaToken = ['0x18', '004A2B0'].join('');

  const structuralCases = [
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: `const X: &str = "${extClassPrefixA}";`, rule: 'external-dxf-class-outside-registry' },
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: `const x: &str = "${extClassPrefixA.toLowerCase()}";`, rule: 'external-dxf-class-outside-registry' },
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: `const X: &str = "${extClassPrefixB}";`, rule: 'external-dxf-class-outside-registry' },
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: `const X: &str = "${extClassPrefixC}";`, rule: 'external-dxf-class-outside-registry' },
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: `const X: &str = "${extClassPrefixD}";`, rule: 'external-dxf-class-outside-registry' },
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: `const X: &str = "${extClassPrefixE}";`, rule: 'external-dxf-class-outside-registry' },
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: `const X: &str = "${extClassPrefixF}";`, rule: 'external-dxf-class-outside-registry' },
    { file: 'docs/spec.md', text: `Wire name ${extClassPrefixB} must not appear in docs.`, rule: 'external-dxf-class-outside-registry' },
    { file: 'docs/spec.md', text: `Never cite ${winHostPath} in docs.`, rule: 'local-host-path' },
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: `// see ${rvaToken}`, rule: 'disassembly-rva' },
    { file: 'crates/xcad-dwg-sandbox/src/other.rs', text: `const p = "${winEscPath}";`, rule: 'local-host-path' },
    { file: 'packages/xcad-sdk/src/other.ts', text: `const p = "${macHostPath}";`, rule: 'local-host-path' },
    { file: 'packages/xcad-sdk/src/other.ts', text: `const p = "${linuxHostPath}";`, rule: 'local-host-path' },
    { file: 'e2e/other.spec.ts', text: `const s = "${['01', 'underground.dwg'].join('_')}";`, rule: 'external-sample-filename' },
    { file: 'docs/a.md', text: `See (${['01', 'underground.dwg'].join('_')}) for details.`, rule: 'external-sample-filename' },
    { file: 'e2e/a.ts', text: `const u = "https://example.com/view?file=${['01', 'underground.dwg'].join('_')}";`, rule: 'external-sample-filename' },
  ];

  for (const tc of structuralCases) {
    const v = scanContent(tc.file, tc.text);
    if (!v.some((item) => item.rule === tc.rule)) {
      failures.push(`expected rule "${tc.rule}" to fail on ${tc.file}, got: ${JSON.stringify(v)}`);
    }
  }

  // 5. Markdown tracked-link verification test.
  const trackedSet = new Set(['README.md', 'ARCHITECTURE.md', 'docs/guide.md']);
  const trackedDirs = new Set(['docs']);
  const okMd = scanMarkdownLinks('README.md', '[Arch](ARCHITECTURE.md) [Docs](docs/guide.md#s1) [Ext](https://example.com)', trackedSet, trackedDirs);
  if (okMd.length !== 0) {
    failures.push(`valid tracked Markdown links should pass, got: ${JSON.stringify(okMd)}`);
  }
  const badMd = scanMarkdownLinks('README.md', '[Missing](docs/removed.md)', trackedSet, trackedDirs);
  if (!badMd.some((item) => item.rule === 'broken-markdown-link')) {
    failures.push('missing tracked Markdown link must fail');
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
    console.log('[check-clean-room] PASS: self-test verified allowlists, SHA-256 hash matchers, Markdown links, and isolation gates.');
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
  console.log(`[check-clean-room] PASS: ${scannedFiles} tracked files scanned, 0 violations.`);
}
