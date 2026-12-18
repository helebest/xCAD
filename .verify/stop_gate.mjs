#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { getNearestExistingAncestorMtimeMs } from './commit_gate.mjs';
import { isVerifyRuntimeArtifact, toPosixPath } from './triggers.mjs';

function readStdin() {
  try {
    return fs.readFileSync(0, 'utf8');
  } catch {
    return '';
  }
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

function clearTriesForConversation(triesPath, conversationId) {
  if (!fs.existsSync(triesPath)) return;
  const tries = readTries(triesPath);
  if (conversationId in tries) {
    delete tries[conversationId];
    writeTries(triesPath, tries);
  }
}

function appendNeedsHuman(repoRoot, conversationId, reasons) {
  const needsHumanPath = path.join(repoRoot, '.verify', 'NEEDS-HUMAN.md');
  const convLine = `- Conversation: \`${conversationId}\``;
  const reasonLine = `- Reasons: ${reasons.join('; ')}`;
  if (fs.existsSync(needsHumanPath)) {
    try {
      const existing = fs.readFileSync(needsHumanPath, 'utf8').trimEnd();
      const sections = existing.split(/\r?\n(?=## )/);
      const tail = sections[sections.length - 1] ?? '';
      if (tail.includes('## Stop Gate Escalation') && tail.includes(convLine) && tail.includes(reasonLine)) {
        return;
      }
    } catch {
      // Proceed to append
    }
  }
  const block = [
    `## Stop Gate Escalation (${new Date().toISOString()})`,
    convLine,
    reasonLine,
    '- Action: Verification failed 3 times. Inspect `.verify/evidence.md` and `.verify/gate.log`.',
    '',
  ].join('\n');
  fs.appendFileSync(needsHumanPath, block, 'utf8');
}

function getDirtyNonRuntimeEntries(repoRoot) {
  let out = '';
  try {
    out = execFileSync('git', ['status', '--porcelain', '--untracked-files=all', '-z'], {
      cwd: repoRoot,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
    });
  } catch {
    return [];
  }

  const dirty = [];
  const tokens = out.split('\0').filter(Boolean);
  for (let i = 0; i < tokens.length; i += 1) {
    const entry = tokens[i];
    const status = entry.slice(0, 2);
    const filePath = entry.slice(3);
    if (status.includes('R') || status.includes('C')) {
      i += 1;
    }
    const norm = toPosixPath(filePath);
    if (norm && !isVerifyRuntimeArtifact(norm)) {
      dirty.push({ rel: norm, isDeleted: status.includes('D') });
    }
  }
  return dirty;
}

function checkAndRecordEvidenceSnapshot(repoRoot, evMtimeMs, dirtyEntries) {
  const snapshotPath = path.join(repoRoot, '.verify', '.tries-evidence');
  const currentMap = {};
  for (const item of dirtyEntries) {
    currentMap[item.rel] = item.isDeleted ? 'deleted' : 'present';
  }

  const roundedMtime = Math.round(evMtimeMs);
  if (fs.existsSync(snapshotPath)) {
    try {
      const saved = JSON.parse(fs.readFileSync(snapshotPath, 'utf8'));
      if (saved && saved.evMtimeMs === roundedMtime && saved.entries && typeof saved.entries === 'object') {
        for (const [rel, state] of Object.entries(currentMap)) {
          if (saved.entries[rel] !== state) {
            return false;
          }
        }
      }
    } catch {
      // Ignore malformed snapshot cache
    }
  }

  return { snapshotPath, payload: { evMtimeMs: roundedMtime, entries: currentMap } };
}

export function evaluateStopGate(payload, repoRoot) {
  const terminationReason = payload?.terminationReason ?? payload?.termination_reason ?? '';
  const fullyIdle = payload?.fullyIdle ?? payload?.fully_idle;
  if (terminationReason !== 'NO_TOOL_CALL' || fullyIdle === false) {
    return { decision: 'stop' };
  }

  const mode = readGateMode(repoRoot);
  if (mode === 'off') {
    return { decision: 'stop' };
  }

  const conversationId =
    payload?.conversationId ?? payload?.conversation_id ?? payload?.sessionId ?? 'default';
  const triesPath = path.join(repoRoot, '.verify', '.tries');

  const dirtyEntries = getDirtyNonRuntimeEntries(repoRoot);
  if (dirtyEntries.length === 0) {
    clearTriesForConversation(triesPath, conversationId);
    return { decision: 'stop' };
  }

  const reasons = [];
  let pendingSnapshot = null;
  const evidencePath = path.join(repoRoot, '.verify', 'evidence.md');
  if (!fs.existsSync(evidencePath)) {
    reasons.push('missing .verify/evidence.md');
  } else {
    const evStat = fs.statSync(evidencePath);
    let latestDirty = 0;
    for (const item of dirtyEntries) {
      const abs = path.join(repoRoot, item.rel);
      if (fs.existsSync(abs)) {
        try {
          const stat = fs.statSync(abs);
          if (stat.isFile() && stat.mtimeMs > latestDirty) {
            latestDirty = stat.mtimeMs;
          }
        } catch {
          // Ignore transient stat error
        }
      } else if (item.isDeleted) {
        const ancestorMtime = getNearestExistingAncestorMtimeMs(repoRoot, abs);
        if (ancestorMtime > latestDirty) {
          latestDirty = ancestorMtime;
        }
      }
    }
    const snapshotCheck = checkAndRecordEvidenceSnapshot(repoRoot, evStat.mtimeMs, dirtyEntries);
    if (latestDirty > evStat.mtimeMs + 10 || snapshotCheck === false) {
      reasons.push('.verify/evidence.md is stale (older than modified files)');
    } else {
      pendingSnapshot = snapshotCheck;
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
  }

  if (reasons.length === 0) {
    if (pendingSnapshot) {
      try {
        fs.writeFileSync(
          pendingSnapshot.snapshotPath,
          `${JSON.stringify(pendingSnapshot.payload, null, 2)}\n`,
          'utf8',
        );
      } catch {
        // Non-fatal runtime snapshot cache write
      }
    }
    clearTriesForConversation(triesPath, conversationId);
    return { decision: 'stop' };
  }

  appendGateLog(repoRoot, mode, 'stop-would-block', conversationId, reasons.join('; '));

  if (mode !== 'enforce') {
    return { decision: 'stop' };
  }

  const tries = readTries(triesPath);
  const current = Number(tries[conversationId]) || 0;
  if (current >= 3) {
    appendNeedsHuman(repoRoot, conversationId, reasons);
    delete tries[conversationId];
    writeTries(triesPath, tries);
    appendGateLog(
      repoRoot,
      mode,
      'stop-escalated',
      conversationId,
      `Allowed stop after 3 failed verify attempts: ${reasons.join('; ')}`,
    );
    return { decision: 'stop' };
  }

  tries[conversationId] = current + 1;
  writeTries(triesPath, tries);

  return {
    decision: 'continue',
    reason:
      'Not done: no fresh VERDICT: PASS in .verify/evidence.md. Use the verify skill, fix what fails, then finish.',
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
  const result = evaluateStopGate(payload, repoRoot);
  process.stdout.write(`${JSON.stringify(result)}\n`);
}

const isEntrypoint =
  process.argv[1] &&
  path.resolve(process.argv[1]) === path.resolve(import.meta.filename);
if (isEntrypoint) {
  main();
}
