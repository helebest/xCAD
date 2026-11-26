#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import {
  LOCKED_PATTERNS,
  isVerifyRuntimeArtifact,
  matchesAnyGlob,
  toPosixPath,
} from './triggers.mjs';

function readStdin() {
  try {
    return fs.readFileSync(0, 'utf8');
  } catch {
    return '';
  }
}

function getShellDialect() {
  const override = process.env.XCAD_SHELL_DIALECT?.trim().toLowerCase();
  if (override === 'powershell' || override === 'posix') {
    return override;
  }
  return process.platform === 'win32' ? 'powershell' : 'posix';
}

function normalizeForCompare(p) {
  const resolved = path.resolve(p);
  return process.platform === 'win32' ? resolved.toLowerCase() : resolved;
}

function isInsideRepo(repoRoot, targetPath, baseCwd) {
  if (!targetPath || typeof targetPath !== 'string') return false;
  const resolved = path.isAbsolute(targetPath)
    ? path.resolve(targetPath)
    : path.resolve(baseCwd || repoRoot, targetPath);
  const rel = path.relative(normalizeForCompare(repoRoot), normalizeForCompare(resolved));
  return rel === '' || (!rel.startsWith('..') && !path.isAbsolute(rel));
}

function relPosixInRepo(repoRoot, targetPath, baseCwd) {
  const resolved = path.isAbsolute(targetPath)
    ? path.resolve(targetPath)
    : path.resolve(baseCwd || repoRoot, targetPath);
  return toPosixPath(path.relative(repoRoot, resolved));
}

function readGateMode(repoRoot) {
  const gatePath = path.join(repoRoot, '.verify', 'gate.json');
  if (!fs.existsSync(gatePath)) return 'observe';
  try {
    const parsed = JSON.parse(fs.readFileSync(gatePath, 'utf8'));
    return parsed.mode ?? 'observe';
  } catch {
    return 'observe';
  }
}

function appendGateLog(repoRoot, mode, kind, conversationId, detail) {
  const logPath = path.join(repoRoot, '.verify', 'gate.log');
  const line = `${new Date().toISOString()} ${mode} ${kind} ${conversationId}: ${detail}\n`;
  fs.appendFileSync(logPath, line, 'utf8');
}

function readTries(triesPath) {
  if (!fs.existsSync(triesPath)) return {};
  try {
    const parsed = JSON.parse(fs.readFileSync(triesPath, 'utf8'));
    return typeof parsed === 'object' && parsed !== null ? parsed : {};
  } catch {
    return {};
  }
}

function writeTries(triesPath, data) {
  fs.writeFileSync(triesPath, `${JSON.stringify(data, null, 2)}\n`, 'utf8');
}

function appendNeedsHuman(repoRoot, conversationId, reasons) {
  const needsHumanPath = path.join(repoRoot, '.verify', 'NEEDS-HUMAN.md');
  const block = [
    `## Commit Gate Escalation (${new Date().toISOString()})`,
    `- Conversation: \`${conversationId}\``,
    `- Reasons: ${reasons.join('; ')}`,
    '- Action: Review `.verify/evidence.md` and `.verify/gate.log` before finalizing commit.',
    '',
  ].join('\n');
  fs.appendFileSync(needsHumanPath, block, 'utf8');
}

function getLatestDirtyMtimeMs(repoRoot, excludedAbsPaths = new Set()) {
  let out = '';
  try {
    out = execFileSync('git', ['status', '--porcelain', '-z'], {
      cwd: repoRoot,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
    });
  } catch {
    return 0;
  }

  let latest = 0;
  const tokens = out.split('\0').filter(Boolean);
  for (let i = 0; i < tokens.length; i += 1) {
    const entry = tokens[i];
    const status = entry.slice(0, 2);
    const filePath = entry.slice(3);
    if (status.includes('R') || status.includes('C')) {
      i += 1;
    }
    const norm = toPosixPath(filePath);
    if (!norm || isVerifyRuntimeArtifact(norm)) continue;
    const abs = path.join(repoRoot, norm);
    if (excludedAbsPaths.has(normalizeForCompare(abs))) {
      continue;
    }
    if (fs.existsSync(abs)) {
      try {
        const stat = fs.statSync(abs);
        if (stat.isFile() && stat.mtimeMs > latest) {
          latest = stat.mtimeMs;
        }
      } catch {
        // Ignore transient stat error
      }
    }
  }
  return latest;
}

/**
 * Splits a shell or PowerShell command string into sequential command segments
 * on unquoted `;`, `&&`, `||`, `&`, `|`, and newlines.
 */
function splitCommandSegments(commandLine, dialect) {
  const segments = [];
  let current = '';
  let quote = null;

  for (let i = 0; i < commandLine.length; i += 1) {
    const ch = commandLine[i];
    const next = commandLine[i + 1];

    if (dialect === 'powershell') {
      if (quote === "'") {
        current += ch;
        if (ch === "'" && next === "'") {
          current += next;
          i += 1;
        } else if (ch === "'") {
          quote = null;
        }
        continue;
      }

      if (quote === '"') {
        if (ch === '`' && i + 1 < commandLine.length) {
          current += ch + next;
          i += 1;
          continue;
        }
        current += ch;
        if (ch === '"') quote = null;
        continue;
      }

      if (ch === '`' && i + 1 < commandLine.length) {
        if (next === '\r' && commandLine[i + 2] === '\n') {
          current += '`\r\n';
          i += 2;
        } else {
          current += ch + next;
          i += 1;
        }
        continue;
      }

      if (ch === "'" || ch === '"') {
        quote = ch;
        current += ch;
        continue;
      }
    } else {
      if (quote === "'") {
        current += ch;
        if (ch === "'") quote = null;
        continue;
      }

      if (quote === "$'") {
        if (ch === '\\' && i + 1 < commandLine.length) {
          current += ch + next;
          i += 1;
          continue;
        }
        current += ch;
        if (ch === "'") quote = null;
        continue;
      }

      if (quote === '"') {
        if (ch === '\\' && i + 1 < commandLine.length) {
          current += ch + next;
          i += 1;
          continue;
        }
        current += ch;
        if (ch === '"') quote = null;
        continue;
      }

      if (ch === '\\' && i + 1 < commandLine.length) {
        current += ch + next;
        i += 1;
        continue;
      }

      if (ch === '$' && next === "'") {
        quote = "$'";
        current += "$'";
        i += 1;
        continue;
      }

      if (ch === "'" || ch === '"') {
        quote = ch;
        current += ch;
        continue;
      }
    }

    if (ch === '\r' || ch === '\n' || ch === ';') {
      if (current.trim()) segments.push(current.trim());
      current = '';
      continue;
    }

    if ((ch === '&' && next === '&') || (ch === '|' && next === '|')) {
      if (current.trim()) segments.push(current.trim());
      current = '';
      i += 1;
      continue;
    }

    if (ch === '&' || ch === '|') {
      if (current.trim()) segments.push(current.trim());
      current = '';
      continue;
    }

    current += ch;
  }

  if (current.trim()) segments.push(current.trim());
  return segments;
}

function expandPowerShellBacktick(segment, index) {
  const next = segment[index + 1];
  if (next === '\r' && segment[index + 2] === '\n') {
    return { value: '', advance: 2 };
  }
  if (next === '\n') {
    return { value: '', advance: 1 };
  }
  switch (next) {
    case 'n':
      return { value: '\n', advance: 1 };
    case 'r':
      return { value: '\r', advance: 1 };
    case 't':
      return { value: '\t', advance: 1 };
    case '0':
      return { value: '\0', advance: 1 };
    case 'a':
      return { value: '\x07', advance: 1 };
    case 'b':
      return { value: '\b', advance: 1 };
    case 'f':
      return { value: '\f', advance: 1 };
    case 'v':
      return { value: '\v', advance: 1 };
    default:
      return { value: next, advance: 1 };
  }
}

function expandAnsiCEscape(ch) {
  switch (ch) {
    case 'n':
      return '\n';
    case 'r':
      return '\r';
    case 't':
      return '\t';
    case '\\':
      return '\\';
    case "'":
      return "'";
    case '"':
      return '"';
    default:
      return ch;
  }
}

/**
 * Tokenizes a single command segment into unquoted argv strings using the active shell dialect.
 */
function tokenizeSegment(segment, dialect) {
  const tokens = [];
  let current = '';
  let hasToken = false;
  let quote = null;

  for (let i = 0; i < segment.length; i += 1) {
    const ch = segment[i];
    const next = segment[i + 1];

    if (dialect === 'powershell') {
      if (quote === "'") {
        if (ch === "'" && next === "'") {
          current += "'";
          i += 1;
        } else if (ch === "'") {
          quote = null;
        } else {
          current += ch;
        }
        hasToken = true;
        continue;
      }

      if (quote === '"') {
        if (ch === '`' && i + 1 < segment.length) {
          const expanded = expandPowerShellBacktick(segment, i);
          current += expanded.value;
          i += expanded.advance;
        } else if (ch === '"') {
          quote = null;
        } else {
          current += ch;
        }
        hasToken = true;
        continue;
      }

      if (ch === '`' && i + 1 < segment.length) {
        const expanded = expandPowerShellBacktick(segment, i);
        current += expanded.value;
        i += expanded.advance;
        hasToken = true;
        continue;
      }

      if (ch === "'" || ch === '"') {
        quote = ch;
        hasToken = true;
        continue;
      }
    } else {
      if (quote === "'") {
        if (ch === "'") {
          quote = null;
        } else {
          current += ch;
        }
        hasToken = true;
        continue;
      }

      if (quote === "$'") {
        if (ch === '\\' && i + 1 < segment.length) {
          current += expandAnsiCEscape(next);
          i += 1;
        } else if (ch === "'") {
          quote = null;
        } else {
          current += ch;
        }
        hasToken = true;
        continue;
      }

      if (quote === '"') {
        if (ch === '\\' && i + 1 < segment.length) {
          if (next === '\n') {
            i += 1;
          } else if (next === '"' || next === '\\' || next === '$' || next === '`') {
            current += next;
            i += 1;
          } else {
            current += ch;
          }
        } else if (ch === '"') {
          quote = null;
        } else {
          current += ch;
        }
        hasToken = true;
        continue;
      }

      if (ch === '\\' && i + 1 < segment.length) {
        if (next === '\r' && segment[i + 2] === '\n') {
          i += 2;
        } else if (next === '\n') {
          i += 1;
        } else {
          current += next;
          i += 1;
          hasToken = true;
        }
        continue;
      }

      if (ch === '$' && next === "'") {
        quote = "$'";
        i += 1;
        hasToken = true;
        continue;
      }

      if (ch === "'" || ch === '"') {
        quote = ch;
        hasToken = true;
        continue;
      }
    }

    if (/\s/.test(ch)) {
      if (hasToken) {
        tokens.push(current);
        current = '';
        hasToken = false;
      }
      continue;
    }

    current += ch;
    hasToken = true;
  }

  if (hasToken) tokens.push(current);
  return tokens;
}

const GIT_GLOBAL_OPTS_WITH_ARG = new Set([
  '-C',
  '-c',
  '--git-dir',
  '--work-tree',
  '--namespace',
  '--super-prefix',
  '--exec-path',
  '--config-env',
  '--list-cmds',
]);

function resolveShellPath(baseDir, rawPath, dialect) {
  const cleaned = dialect === 'powershell' ? rawPath.replace(/\\/g, '/') : rawPath;
  return path.resolve(baseDir, cleaned);
}

function extractDirectoryChange(tokens, currentDir, dialect) {
  if (tokens.length === 0) return null;
  const cmdLower = tokens[0].toLowerCase();

  if (cmdLower === 'cd' || cmdLower === 'chdir') {
    for (let i = 1; i < tokens.length; i += 1) {
      const arg = tokens[i];
      if (arg.toLowerCase() === '/d') continue;
      return resolveShellPath(currentDir, arg, dialect);
    }
    return null;
  }

  if (
    cmdLower === 'set-location' ||
    cmdLower === 'sl' ||
    cmdLower === 'push-location' ||
    cmdLower === 'pushd'
  ) {
    for (let i = 1; i < tokens.length; i += 1) {
      const arg = tokens[i];
      const lower = arg.toLowerCase();
      if ((lower === '-path' || lower === '-literalpath') && i + 1 < tokens.length) {
        return resolveShellPath(currentDir, tokens[i + 1], dialect);
      }
      if (arg.startsWith('-')) continue;
      return resolveShellPath(currentDir, arg, dialect);
    }
  }

  return null;
}

function parseGitCommitInvocations(commandLine, initialDir, repoRoot, dialect) {
  const segments = splitCommandSegments(commandLine, dialect);
  let currentDir = initialDir;
  const commits = [];

  for (const segment of segments) {
    const rawTokens = tokenizeSegment(segment, dialect);
    if (rawTokens.length === 0) continue;

    let idx = 0;
    while (idx < rawTokens.length && /^[A-Za-z_][A-Za-z0-9_]*=/.test(rawTokens[idx])) {
      idx += 1;
    }
    const tokens = rawTokens.slice(idx);
    if (tokens.length === 0) continue;

    const changedDir = extractDirectoryChange(tokens, currentDir, dialect);
    if (changedDir) {
      currentDir = changedDir;
      continue;
    }

    const binName = path.basename(tokens[0].replace(/\\/g, '/')).toLowerCase();
    if (binName !== 'git' && binName !== 'git.exe') {
      continue;
    }

    let gitWorkingDir = currentDir;
    let gitDirTarget = null;
    let subcommand = null;
    let subIdx = -1;

    for (let i = 1; i < tokens.length; i += 1) {
      const tok = tokens[i];
      if (tok === '--') {
        if (i + 1 < tokens.length) {
          subcommand = tokens[i + 1];
          subIdx = i + 1;
        }
        break;
      }

      if (GIT_GLOBAL_OPTS_WITH_ARG.has(tok)) {
        const val = i + 1 < tokens.length ? tokens[i + 1] : '';
        if (tok === '-C' && val) {
          gitWorkingDir = resolveShellPath(gitWorkingDir, val, dialect);
        } else if (tok === '--work-tree' && val) {
          gitWorkingDir = resolveShellPath(gitWorkingDir, val, dialect);
        } else if (tok === '--git-dir' && val) {
          gitDirTarget = resolveShellPath(gitWorkingDir, val, dialect);
        }
        i += 1;
        continue;
      }

      if (tok.startsWith('-C') && tok.length > 2) {
        gitWorkingDir = resolveShellPath(gitWorkingDir, tok.slice(2), dialect);
        continue;
      }
      if (tok.startsWith('--work-tree=')) {
        gitWorkingDir = resolveShellPath(gitWorkingDir, tok.slice('--work-tree='.length), dialect);
        continue;
      }
      if (tok.startsWith('--git-dir=')) {
        gitDirTarget = resolveShellPath(gitWorkingDir, tok.slice('--git-dir='.length), dialect);
        continue;
      }
      if (tok.startsWith('-')) {
        continue;
      }

      subcommand = tok;
      subIdx = i;
      break;
    }

    if (subcommand !== 'commit') {
      continue;
    }

    const commitTokens = tokens.slice(subIdx + 1);
    const messages = [];
    const messageFileAbsPaths = [];

    for (let i = 0; i < commitTokens.length; i += 1) {
      const tok = commitTokens[i];
      if (tok === '--') break;

      if (tok === '-m' || tok === '--message' || /^-[apvqsnioNeS]+m$/.test(tok)) {
        if (i + 1 < commitTokens.length) {
          messages.push(commitTokens[i + 1]);
          i += 1;
        }
        continue;
      }

      if (tok.startsWith('--message=')) {
        messages.push(tok.slice('--message='.length));
        continue;
      }

      const inlineMsgMatch = tok.match(/^-[apvqsnioNeS]*m(.+)$/s);
      if (inlineMsgMatch) {
        messages.push(inlineMsgMatch[1]);
        continue;
      }

      if (tok === '-F' || tok === '--file' || /^-[apvqsnioNeS]+F$/.test(tok)) {
        if (i + 1 < commitTokens.length) {
          const filePath = resolveShellPath(gitWorkingDir, commitTokens[i + 1], dialect);
          messageFileAbsPaths.push(normalizeForCompare(filePath));
          if (fs.existsSync(filePath)) {
            messages.push(fs.readFileSync(filePath, 'utf8'));
          }
          i += 1;
        }
        continue;
      }

      if (tok.startsWith('--file=')) {
        const filePath = resolveShellPath(gitWorkingDir, tok.slice('--file='.length), dialect);
        messageFileAbsPaths.push(normalizeForCompare(filePath));
        if (fs.existsSync(filePath)) {
          messages.push(fs.readFileSync(filePath, 'utf8'));
        }
        continue;
      }

      const inlineFileMatch = tok.match(/^-[apvqsnioNeS]*F(.+)$/s);
      if (inlineFileMatch) {
        const filePath = resolveShellPath(gitWorkingDir, inlineFileMatch[1], dialect);
        messageFileAbsPaths.push(normalizeForCompare(filePath));
        if (fs.existsSync(filePath)) {
          messages.push(fs.readFileSync(filePath, 'utf8'));
        }
      }
    }

    const targetsRepo =
      isInsideRepo(repoRoot, gitWorkingDir, currentDir) ||
      (gitDirTarget !== null && isInsideRepo(repoRoot, gitDirTarget, currentDir));

    commits.push({
      targetsRepo,
      gitWorkingDir,
      messageText: messages.join('\n\n'),
      messageFileAbsPaths,
    });
  }

  return commits;
}

function parseVerifiedByLines(text) {
  const results = [];
  for (const line of text.split(/\r?\n/)) {
    const m = line.match(/^\s*Verified-by:[ \t]*(.*)$/i);
    if (!m) continue;
    const value = m[1].trim();
    if (!value || /^<.*>$/.test(value)) {
      results.push({ valid: false, waiverReason: null });
      continue;
    }
    if (/^none\b/i.test(value)) {
      const waiverMatch = value.match(/^none[ \t]*-[ \t]*(.+)$/i);
      const reason = waiverMatch ? waiverMatch[1].trim() : '';
      if (reason && !/^<.*>$/.test(reason)) {
        results.push({ valid: true, waiverReason: reason });
      } else {
        results.push({ valid: false, waiverReason: null });
      }
      continue;
    }
    results.push({ valid: true, waiverReason: null });
  }
  return results;
}

function hasValidWaiver(text) {
  return parseVerifiedByLines(text).find((r) => r.valid && r.waiverReason)?.waiverReason ?? null;
}

function hasValidRegularTrailer(text) {
  return parseVerifiedByLines(text).some((r) => r.valid && !r.waiverReason);
}

export function evaluateCommitGate(payload, repoRoot) {
  const mode = readGateMode(repoRoot);
  if (mode === 'off') {
    return { decision: 'allow' };
  }

  const toolName =
    payload?.toolCall?.name ?? payload?.tool_name ?? payload?.toolName ?? payload?.name ?? '';
  const toolInput =
    payload?.toolCall?.input ??
    payload?.toolCall?.args ??
    payload?.tool_input ??
    payload?.toolInput ??
    payload?.input ??
    {};
  const conversationId =
    payload?.conversationId ?? payload?.conversation_id ?? payload?.sessionId ?? 'default';
  const cwd = payload?.cwd ?? payload?.workingDirectory ?? '';

  if (toolName === 'write_file' || toolName === 'edit_file') {
    const targetPath =
      toolInput?.Path ?? toolInput?.path ?? toolInput?.TargetFile ?? toolInput?.file_path ?? '';
    if (!targetPath || !isInsideRepo(repoRoot, targetPath, cwd)) {
      return { decision: 'allow' };
    }
    const rel = relPosixInRepo(repoRoot, targetPath, cwd);
    if (matchesAnyGlob(rel, LOCKED_PATTERNS)) {
      appendGateLog(repoRoot, mode, 'locked-file', conversationId, rel);
      if (mode === 'enforce') {
        return {
          decision: 'deny',
          reason: `Locked verification file cannot be edited: ${rel}`,
        };
      }
    }
    return { decision: 'allow' };
  }

  if (toolName !== 'run_command') {
    return { decision: 'allow' };
  }

  const commandLine =
    toolInput?.CommandLine ?? toolInput?.command ?? toolInput?.cmd ?? '';
  if (!commandLine) {
    return { decision: 'allow' };
  }

  const dialect = getShellDialect();
  const initialDir = cwd ? path.resolve(cwd) : repoRoot;
  const repoCommits = parseGitCommitInvocations(commandLine, initialDir, repoRoot, dialect).filter(
    (c) => c.targetsRepo,
  );
  if (repoCommits.length === 0) {
    return { decision: 'allow' };
  }

  const reasons = [];
  const allWaived = repoCommits.every((c) => hasValidWaiver(c.messageText) !== null);
  if (allWaived) {
    const waiverSummary = repoCommits
      .map((c) => hasValidWaiver(c.messageText))
      .filter(Boolean)
      .join(' | ');
    appendGateLog(repoRoot, mode, 'waiver-allow', conversationId, waiverSummary);
    return { decision: 'allow' };
  }

  const excludedMessageFiles = new Set();
  for (const commit of repoCommits) {
    for (const p of commit.messageFileAbsPaths) {
      excludedMessageFiles.add(p);
    }
  }

  const evidencePath = path.join(repoRoot, '.verify', 'evidence.md');
  if (!fs.existsSync(evidencePath)) {
    reasons.push('missing .verify/evidence.md');
  } else {
    const evStat = fs.statSync(evidencePath);
    const latestDirty = getLatestDirtyMtimeMs(repoRoot, excludedMessageFiles);
    if (latestDirty > evStat.mtimeMs + 10) {
      reasons.push('.verify/evidence.md is stale (older than modified files)');
    }
    const evText = fs.readFileSync(evidencePath, 'utf8');
    if (!/^VERDICT:\s*PASS\b/m.test(evText)) {
      reasons.push('.verify/evidence.md does not contain VERDICT: PASS');
    }
    const skipMatches = [...evText.matchAll(/(\d+)\s+skipped/gi)];
    for (const m of skipMatches) {
      if (Number(m[1]) > 0) {
        reasons.push(`skipped tests must be 0 (found ${m[0]})`);
        break;
      }
    }
    if (!hasValidRegularTrailer(evText)) {
      reasons.push('.verify/evidence.md is missing a valid Verified-by: trailer');
    }
  }

  for (const commit of repoCommits) {
    if (!hasValidRegularTrailer(commit.messageText) && !hasValidWaiver(commit.messageText)) {
      reasons.push(
        'git commit message must include a non-empty Verified-by: trailer (or Verified-by: none - <reason>)',
      );
      break;
    }
  }

  if (reasons.length === 0) {
    return { decision: 'allow' };
  }

  appendGateLog(repoRoot, mode, 'would-block', conversationId, reasons.join('; '));

  if (mode !== 'enforce') {
    return { decision: 'allow' };
  }

  const triesPath = path.join(repoRoot, '.verify', '.tries-commit');
  const tries = readTries(triesPath);
  const nextTry = (Number(tries[conversationId]) || 0) + 1;

  if (nextTry >= 3) {
    delete tries[conversationId];
    writeTries(triesPath, tries);
    appendNeedsHuman(repoRoot, conversationId, reasons);
    appendGateLog(
      repoRoot,
      mode,
      '3rd-try-allow',
      conversationId,
      `Allowed on attempt ${nextTry}: ${reasons.join('; ')}`,
    );
    return { decision: 'allow' };
  }

  tries[conversationId] = nextTry;
  writeTries(triesPath, tries);
  return {
    decision: 'deny',
    reason: `Verify gate blocked commit (attempt ${nextTry}/2 before human escalation): ${reasons.join('; ')}`,
  };
}

function main() {
  const repoRoot = path.resolve(import.meta.dirname, '..');
  const raw = readStdin();
  let payload = {};
  if (raw.trim()) {
    try {
      payload = JSON.parse(raw);
    } catch {
      payload = {};
    }
  }
  const result = evaluateCommitGate(payload, repoRoot);
  process.stdout.write(`${JSON.stringify(result)}\n`);
}

const isEntrypoint =
  process.argv[1] &&
  path.resolve(process.argv[1]) === path.resolve(import.meta.filename);
if (isEntrypoint) {
  main();
}
