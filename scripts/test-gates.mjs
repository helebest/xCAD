#!/usr/bin/env node
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const SOURCE_REPO = path.resolve(import.meta.dirname, '..');
const VERIFY_FILES = [
  'gate.json',
  'checks.json',
  'triggers.mjs',
  'commit_gate.mjs',
  'stop_gate.mjs',
];

function git(cwd, args) {
  return execFileSync('git', args, {
    cwd,
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
  }).trim();
}

function runNodeScript(cwd, relScript, args = [], stdinJson = null, envOverride = {}) {
  const scriptPath = path.join(cwd, relScript);
  try {
    const stdout = execFileSync(process.execPath, [scriptPath, ...args], {
      cwd,
      input: stdinJson === null ? undefined : JSON.stringify(stdinJson),
      encoding: 'utf8',
      env: { ...process.env, ...envOverride },
      stdio: ['pipe', 'pipe', 'pipe'],
    });
    return { status: 0, stdout, stderr: '' };
  } catch (err) {
    return {
      status: err.status ?? 1,
      stdout: err.stdout ?? '',
      stderr: err.stderr ?? '',
    };
  }
}

function initTempVerifyRepo(name) {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), `xcad-gate-${name}-`));
  git(tmpDir, ['init', '-b', 'main']);
  git(tmpDir, ['config', 'user.name', 'xCAD Test']);
  git(tmpDir, ['config', 'user.email', 'xcad-test@example.com']);

  const verifyDir = path.join(tmpDir, '.verify');
  fs.mkdirSync(verifyDir, { recursive: true });
  for (const file of VERIFY_FILES) {
    fs.copyFileSync(path.join(SOURCE_REPO, '.verify', file), path.join(verifyDir, file));
  }
  fs.mkdirSync(path.join(tmpDir, '.agents', 'skills', 'verify'), { recursive: true });
  fs.writeFileSync(path.join(tmpDir, '.agents', 'hooks.json'), '{}\n', 'utf8');
  fs.writeFileSync(path.join(tmpDir, '.agents', 'skills', 'verify', 'SKILL.md'), '# verify\n', 'utf8');
  fs.mkdirSync(path.join(tmpDir, 'crates', 'xcad-core', 'src'), { recursive: true });
  fs.writeFileSync(path.join(tmpDir, 'crates', 'xcad-core', 'src', 'lib.rs'), 'pub fn a() {}\n', 'utf8');
  fs.writeFileSync(
    path.join(tmpDir, '.gitignore'),
    '/.verify/evidence.md\n/.verify/proof/\n/.verify/gate.log\n/.verify/.tries*\n/.verify/NEEDS-HUMAN.md\n',
    'utf8',
  );

  git(tmpDir, ['add', '.']);
  git(tmpDir, ['commit', '-m', 'chore: initial baseline\n\nVerified-by: none - test fixture']);
  return tmpDir;
}

function setGateMode(repoDir, mode) {
  fs.writeFileSync(
    path.join(repoDir, '.verify', 'gate.json'),
    JSON.stringify({ mode }, null, 2),
    'utf8',
  );
}

function testTriggersAndStaleMain() {
  const repoDir = initTempVerifyRepo('triggers');
  const bareRemote = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-remote-'));
  try {
    git(bareRemote, ['init', '--bare', '-b', 'main']);
    git(repoDir, ['remote', 'add', 'origin', bareRemote]);
    git(repoDir, ['push', '-u', 'origin', 'main']);

    // Advance origin/main via a second clone so local `main` becomes stale,
    // and modify checks.json legitimately on origin/main.
    const upstreamClone = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-upstream-'));
    try {
      git(upstreamClone, ['clone', '-b', 'main', bareRemote, '.']);
      git(upstreamClone, ['config', 'user.name', 'Upstream']);
      git(upstreamClone, ['config', 'user.email', 'upstream@example.com']);
      const checksPath = path.join(upstreamClone, '.verify', 'checks.json');
      const checksData = JSON.parse(fs.readFileSync(checksPath, 'utf8'));
      checksData.checks.push({
        id: 'upstream-custom-check',
        when: ['crates/xcad-core/**'],
        check: 'Verify upstream custom rule',
        why: 'Ensure origin/main newer checks are honored even if local main is stale',
      });
      fs.writeFileSync(checksPath, JSON.stringify(checksData, null, 2), 'utf8');
      git(upstreamClone, ['add', '.verify/checks.json']);
      git(upstreamClone, ['commit', '-m', 'chore: update checks upstream']);
      git(upstreamClone, ['push', 'origin', 'main']);
    } finally {
      fs.rmSync(upstreamClone, { recursive: true, force: true });
    }

    // Fetch origin/main in repoDir WITHOUT updating local `main`, then branch from origin/main
    git(repoDir, ['fetch', 'origin']);
    git(repoDir, ['checkout', '-b', 'feat/core-edit', 'origin/main']);
    fs.writeFileSync(
      path.join(repoDir, 'crates', 'xcad-core', 'src', 'lib.rs'),
      'pub fn a() -> u32 { 1 }\n',
      'utf8',
    );

    const res = runNodeScript(repoDir, '.verify/triggers.mjs', ['--json'], null, {
      XCAD_VERIFY_BASE: '',
    });
    assert.equal(res.status, 0, `triggers failed: ${res.stdout} ${res.stderr}`);
    const parsed = JSON.parse(res.stdout);
    assert.equal(parsed.baseRef, 'origin/main', 'must prefer newer origin/main over stale local main');
    assert.equal(parsed.lockedChanged.length, 0, 'must NOT false-flag upstream checks.json update');
    const ids = parsed.triggeredChecks.map((c) => c.id);
    assert.ok(ids.includes('secrets'), 'secrets check must trigger');
    assert.ok(ids.includes('xcf-wire-compat'), 'xcf-wire-compat check must trigger');
    assert.ok(ids.includes('upstream-custom-check'), 'upstream check from origin/main must trigger');

    // Locked file tamper detection
    fs.appendFileSync(path.join(repoDir, '.verify', 'checks.json'), '\n', 'utf8');
    const lockedRes = runNodeScript(repoDir, '.verify/triggers.mjs', [], null, {
      XCAD_VERIFY_BASE: '',
    });
    assert.equal(lockedRes.status, 1, 'tampering checks.json must fail without --allow-locked');
    assert.match(lockedRes.stdout, /FAIL locked file changed: \.verify\/checks\.json/);

    const allowedRes = runNodeScript(repoDir, '.verify/triggers.mjs', ['--allow-locked'], null, {
      XCAD_VERIFY_BASE: '',
    });
    assert.equal(allowedRes.status, 0, '--allow-locked must allow locked file edit');
    git(repoDir, ['checkout', '--', '.verify/checks.json']);

    // Secret detection on added diff line (construct synthetic token dynamically)
    const fakeToken = ['ghp', 'ABCDEF1234567890abcdef123456'].join('_');
    fs.writeFileSync(
      path.join(repoDir, 'crates', 'xcad-core', 'src', 'lib.rs'),
      `pub fn token() -> &'static str { "${fakeToken}" }\n`,
      'utf8',
    );
    const secretRes = runNodeScript(repoDir, '.verify/triggers.mjs', [], null, {
      XCAD_VERIFY_BASE: '',
    });
    assert.equal(secretRes.status, 1, 'secret in diff must fail triggers.mjs');
    assert.match(secretRes.stdout, /FAIL secret detected/);

    // Empty-tree base check (4b825dc642cb6eb9a060e54bf8d69288fbee4904) scans all files in root commit
    const emptyTree = '4b825dc642cb6eb9a060e54bf8d69288fbee4904';
    const emptyTreeSecretRes = runNodeScript(
      repoDir,
      '.verify/triggers.mjs',
      ['--allow-locked'],
      null,
      { XCAD_VERIFY_BASE: emptyTree },
    );
    assert.equal(emptyTreeSecretRes.status, 1, 'empty-tree base must still catch secrets');
    assert.match(emptyTreeSecretRes.stdout, /FAIL secret detected/);

    git(repoDir, ['checkout', '--', 'crates/xcad-core/src/lib.rs']);
    const emptyTreeLockedRes = runNodeScript(repoDir, '.verify/triggers.mjs', [], null, {
      XCAD_VERIFY_BASE: emptyTree,
    });
    assert.equal(
      emptyTreeLockedRes.status,
      1,
      'empty-tree base without --allow-locked must flag locked files',
    );
    assert.match(emptyTreeLockedRes.stdout, /FAIL locked file changed/);

    const emptyTreeAllowedRes = runNodeScript(
      repoDir,
      '.verify/triggers.mjs',
      ['--allow-locked', '--json'],
      null,
      { XCAD_VERIFY_BASE: emptyTree },
    );
    assert.equal(emptyTreeAllowedRes.status, 0, 'empty-tree base with --allow-locked must pass');
    const emptyParsed = JSON.parse(emptyTreeAllowedRes.stdout);
    assert.equal(emptyParsed.mergeBase, emptyTree);
    assert.ok(emptyParsed.changedFiles.includes('crates/xcad-core/src/lib.rs'));
  } finally {
    fs.rmSync(repoDir, { recursive: true, force: true });
    fs.rmSync(bareRemote, { recursive: true, force: true });
  }
}

function testCommitGateModes() {
  const repoDir = initTempVerifyRepo('commit-gate');
  try {
    fs.writeFileSync(path.join(repoDir, 'crates', 'xcad-core', 'src', 'lib.rs'), 'pub fn b() {}\n', 'utf8');

    // 1. off mode allows unverified commit
    setGateMode(repoDir, 'off');
    let out = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-1',
        toolCall: { name: 'run_command', input: { CommandLine: 'git commit -m "wip"' } },
      }).stdout,
    );
    assert.equal(out.decision, 'allow');

    // 2. observe mode logs would-block but allows
    setGateMode(repoDir, 'observe');
    out = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-1',
        toolCall: { name: 'run_command', input: { CommandLine: 'git commit -m "wip"' } },
      }).stdout,
    );
    assert.equal(out.decision, 'allow');
    assert.match(fs.readFileSync(path.join(repoDir, '.verify', 'gate.log'), 'utf8'), /would-block/);

    // 3. enforce mode denies locked file edits & unverified commits twice, allows on 3rd try
    setGateMode(repoDir, 'enforce');
    const lockedEdit = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-lock',
        toolCall: { name: 'edit_file', input: { Path: path.join(repoDir, '.verify', 'checks.json') } },
      }).stdout,
    );
    assert.equal(lockedEdit.decision, 'deny');

    // Outside repo operation must be allowed even on a locked-sounding path
    const outsideEdit = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-outside',
        toolCall: { name: 'edit_file', input: { Path: path.join(os.tmpdir(), 'other', '.verify', 'checks.json') } },
      }).stdout,
    );
    assert.equal(outsideEdit.decision, 'allow');

    const try1 = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-enforced',
        toolCall: { name: 'run_command', input: { CommandLine: 'git commit -m "wip"' } },
      }).stdout,
    );
    assert.equal(try1.decision, 'deny');

    const try2 = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-enforced',
        toolCall: { name: 'run_command', input: { CommandLine: 'git commit -m "wip"' } },
      }).stdout,
    );
    assert.equal(try2.decision, 'deny');

    const try3 = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-enforced',
        toolCall: { name: 'run_command', input: { CommandLine: 'git commit -m "wip"' } },
      }).stdout,
    );
    assert.equal(try3.decision, 'allow');
    assert.ok(fs.existsSync(path.join(repoDir, '.verify', 'NEEDS-HUMAN.md')));

    // 4. Honest waiver passes immediately in enforce mode
    const waiver = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-waiver',
        toolCall: {
          name: 'run_command',
          input: { CommandLine: 'git commit -m "docs: typo\n\nVerified-by: none - documentation only"' },
        },
      }).stdout,
    );
    assert.equal(waiver.decision, 'allow');

    // 5. Fresh PASS evidence + Verified-by trailer passes in enforce mode
    fs.writeFileSync(
      path.join(repoDir, '.verify', 'evidence.md'),
      [
        'VERDICT: PASS',
        'CHANGE: update lib.rs',
        'TESTS: rust(1 passed, 0 failed, 0 skipped); web(1 passed, 0 failed, 0 skipped)',
        'TRIGGERED: xcf-wire-compat: pass - ok',
        'E2E: verified',
        'NOT CHECKED: none',
        'Verified-by: e2e,unit,checks(1)',
        '',
      ].join('\n'),
      'utf8',
    );
    const verifiedCommit = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-pass',
        toolCall: {
          name: 'run_command',
          input: { CommandLine: 'git commit -m "feat: ok\n\nVerified-by: e2e,unit,checks(1)"' },
        },
      }).stdout,
    );
    assert.equal(verifiedCommit.decision, 'allow');

    // 6. Regression: global git flags before `commit` must be denied in enforce mode
    const noPagerCommit = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-reg-global-1',
        toolCall: {
          name: 'run_command',
          input: { CommandLine: 'git --no-pager commit -m "wip"' },
        },
      }).stdout,
    );
    assert.equal(noPagerCommit.decision, 'deny');

    const configCommit = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-reg-global-2',
        toolCall: {
          name: 'run_command',
          input: { CommandLine: 'git -c user.name="A B" commit -m "wip"' },
        },
      }).stdout,
    );
    assert.equal(configCommit.decision, 'deny');

    // 7. Regression: empty Verified-by: / empty none waiver inside quotes must be denied
    const emptyTrailer = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-reg-empty-1',
        toolCall: {
          name: 'run_command',
          input: { CommandLine: 'git commit -m "feat: x" -m "Verified-by: "' },
        },
      }).stdout,
    );
    assert.equal(emptyTrailer.decision, 'deny');

    const emptyWaiver = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-reg-empty-2',
        toolCall: {
          name: 'run_command',
          input: { CommandLine: 'git commit -m "Verified-by: none -   "' },
        },
      }).stdout,
    );
    assert.equal(emptyWaiver.decision, 'deny');

    // 8. Regression: cd / Set-Location from external cwd into repoDir must be gated
    const cdCommit = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-reg-cd-1',
        cwd: os.tmpdir(),
        toolCall: {
          name: 'run_command',
          input: { CommandLine: `cd "${repoDir}" && git commit -m "wip"` },
        },
      }).stdout,
    );
    assert.equal(cdCommit.decision, 'deny');

    const setLocCommit = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-reg-cd-2',
        cwd: os.tmpdir(),
        toolCall: {
          name: 'run_command',
          input: { CommandLine: `Set-Location '${repoDir}'; git commit -m 'wip'` },
        },
      }).stdout,
    );
    assert.equal(setLocCommit.decision, 'deny');

    // 9. Regression: PowerShell backtick quote/newline & trailing backslash path lexing
    const psEvidencePath = path.join(repoDir, '.verify', 'evidence.md');
    fs.rmSync(psEvidencePath, { force: true });

    const psEscapedQuoteAndChain = JSON.parse(
      runNodeScript(
        repoDir,
        '.verify/commit_gate.mjs',
        [],
        {
          conversationId: 'conv-reg-ps-1',
          toolCall: {
            name: 'run_command',
            input: { CommandLine: 'echo "hi `" ; echo bye" && git commit -m "wip"' },
          },
        },
        { XCAD_SHELL_DIALECT: 'powershell' },
      ).stdout,
    );
    assert.equal(psEscapedQuoteAndChain.decision, 'deny');

    const psTrailingBackslashCd = JSON.parse(
      runNodeScript(
        repoDir,
        '.verify/commit_gate.mjs',
        [],
        {
          conversationId: 'conv-reg-ps-2',
          cwd: os.tmpdir(),
          toolCall: {
            name: 'run_command',
            input: { CommandLine: `cd "${repoDir}\\" && git commit -m "wip"` },
          },
        },
        { XCAD_SHELL_DIALECT: 'powershell' },
      ).stdout,
    );
    assert.equal(psTrailingBackslashCd.decision, 'deny');

    // 10. Regression: POSIX escaped quote inside "..." must still split on &&
    const posixEscapedQuoteAndChain = JSON.parse(
      runNodeScript(
        repoDir,
        '.verify/commit_gate.mjs',
        [],
        {
          conversationId: 'conv-reg-posix-1',
          toolCall: {
            name: 'run_command',
            input: { CommandLine: 'echo "hi \\" ; echo bye" && git commit -m "wip"' },
          },
        },
        { XCAD_SHELL_DIALECT: 'posix' },
      ).stdout,
    );
    assert.equal(posixEscapedQuoteAndChain.decision, 'deny');

    // 11. Regression: combined short flags (-am / -sm / -vam) and PowerShell `n newlines
    fs.writeFileSync(
      psEvidencePath,
      'VERDICT: PASS\nTESTS: rust(1 passed, 0 failed, 0 skipped); web(1 passed, 0 failed, 0 skipped)\nVerified-by: e2e,unit,checks(1)\n',
      'utf8',
    );

    const psBacktickNewlineAm = JSON.parse(
      runNodeScript(
        repoDir,
        '.verify/commit_gate.mjs',
        [],
        {
          conversationId: 'conv-reg-am-ps',
          toolCall: {
            name: 'run_command',
            input: {
              CommandLine: 'git commit -am "feat: ok`n`nVerified-by: e2e,unit,checks(1)"',
            },
          },
        },
        { XCAD_SHELL_DIALECT: 'powershell' },
      ).stdout,
    );
    assert.equal(psBacktickNewlineAm.decision, 'allow');

    const multilineAmPass = JSON.parse(
      runNodeScript(
        repoDir,
        '.verify/commit_gate.mjs',
        [],
        {
          conversationId: 'conv-reg-am-multi',
          toolCall: {
            name: 'run_command',
            input: { CommandLine: 'git commit -am "feat: ok\n\nVerified-by: e2e"' },
          },
        },
        { XCAD_SHELL_DIALECT: 'posix' },
      ).stdout,
    );
    assert.equal(multilineAmPass.decision, 'allow');

    const waiverAmPass = JSON.parse(
      runNodeScript(
        repoDir,
        '.verify/commit_gate.mjs',
        [],
        {
          conversationId: 'conv-reg-am-waiver',
          toolCall: {
            name: 'run_command',
            input: { CommandLine: 'git commit -am "docs: typo\n\nVerified-by: none - docs"' },
          },
        },
        { XCAD_SHELL_DIALECT: 'posix' },
      ).stdout,
    );
    assert.equal(waiverAmPass.decision, 'allow');

    const unverifiedAmDeny = JSON.parse(
      runNodeScript(
        repoDir,
        '.verify/commit_gate.mjs',
        [],
        {
          conversationId: 'conv-reg-am-deny',
          toolCall: {
            name: 'run_command',
            input: { CommandLine: 'git commit -am "wip"' },
          },
        },
        { XCAD_SHELL_DIALECT: 'powershell' },
      ).stdout,
    );
    assert.equal(unverifiedAmDeny.decision, 'deny');

    const inlineMultilineM = JSON.parse(
      runNodeScript(
        repoDir,
        '.verify/commit_gate.mjs',
        [],
        {
          conversationId: 'conv-reg-inline-m',
          toolCall: {
            name: 'run_command',
            input: { CommandLine: 'git commit -m"feat: ok\n\nVerified-by: e2e"' },
          },
        },
        { XCAD_SHELL_DIALECT: 'posix' },
      ).stdout,
    );
    assert.equal(inlineMultilineM.decision, 'allow');

    const inlineMultilineSm = JSON.parse(
      runNodeScript(
        repoDir,
        '.verify/commit_gate.mjs',
        [],
        {
          conversationId: 'conv-reg-inline-sm',
          toolCall: {
            name: 'run_command',
            input: { CommandLine: 'git commit -sm"feat: ok\n\nVerified-by: e2e"' },
          },
        },
        { XCAD_SHELL_DIALECT: 'powershell' },
      ).stdout,
    );
    assert.equal(inlineMultilineSm.decision, 'allow');

    // -F <msgFile> inside repo newer than evidence.md must not falsely mark evidence stale
    const msgFilePath = path.join(repoDir, 'COMMIT_MSG_TMP.txt');
    fs.writeFileSync(msgFilePath, 'feat: from file\n\nVerified-by: unit\n', 'utf8');
    const fileFlagAllow = JSON.parse(
      runNodeScript(
        repoDir,
        '.verify/commit_gate.mjs',
        [],
        {
          conversationId: 'conv-reg-file-flag',
          toolCall: {
            name: 'run_command',
            input: { CommandLine: 'git commit -aF COMMIT_MSG_TMP.txt' },
          },
        },
        { XCAD_SHELL_DIALECT: 'posix' },
      ).stdout,
    );
    assert.equal(fileFlagAllow.decision, 'allow');
  } finally {
    fs.rmSync(repoDir, { recursive: true, force: true });
  }
}

function testStopGateModes() {
  const repoDir = initTempVerifyRepo('stop-gate');
  try {
    fs.writeFileSync(path.join(repoDir, 'crates', 'xcad-core', 'src', 'lib.rs'), 'pub fn c() {}\n', 'utf8');

    // Non-NO_TOOL_CALL or not fullyIdle must always allow stop
    setGateMode(repoDir, 'enforce');
    let out = JSON.parse(
      runNodeScript(repoDir, '.verify/stop_gate.mjs', [], {
        conversationId: 's-1',
        terminationReason: 'USER_CANCEL',
        fullyIdle: true,
      }).stdout,
    );
    assert.equal(out.decision, 'stop');

    out = JSON.parse(
      runNodeScript(repoDir, '.verify/stop_gate.mjs', [], {
        conversationId: 's-1',
        terminationReason: 'NO_TOOL_CALL',
        fullyIdle: false,
      }).stdout,
    );
    assert.equal(out.decision, 'stop');

    // observe mode logs and stops
    setGateMode(repoDir, 'observe');
    out = JSON.parse(
      runNodeScript(repoDir, '.verify/stop_gate.mjs', [], {
        conversationId: 's-obs',
        terminationReason: 'NO_TOOL_CALL',
        fullyIdle: true,
      }).stdout,
    );
    assert.equal(out.decision, 'stop');

    // enforce mode blocks up to 3 tries, then writes NEEDS-HUMAN.md and stops on 4th
    setGateMode(repoDir, 'enforce');
    for (let i = 1; i <= 3; i += 1) {
      const res = JSON.parse(
        runNodeScript(repoDir, '.verify/stop_gate.mjs', [], {
          conversationId: 's-enf',
          terminationReason: 'NO_TOOL_CALL',
          fullyIdle: true,
        }).stdout,
      );
      assert.equal(res.decision, 'continue', `attempt ${i} should continue`);
    }
    const res4 = JSON.parse(
      runNodeScript(repoDir, '.verify/stop_gate.mjs', [], {
        conversationId: 's-enf',
        terminationReason: 'NO_TOOL_CALL',
        fullyIdle: true,
      }).stdout,
    );
    assert.equal(res4.decision, 'stop', '4th attempt after 3 blocks must escalate and stop');
    assert.ok(fs.existsSync(path.join(repoDir, '.verify', 'NEEDS-HUMAN.md')));

    // Fresh VERDICT: PASS allows stop immediately
    fs.writeFileSync(
      path.join(repoDir, '.verify', 'evidence.md'),
      'VERDICT: PASS\nTESTS: rust(1 passed, 0 failed, 0 skipped); web(1 passed, 0 failed, 0 skipped)\nVerified-by: unit\n',
      'utf8',
    );
    const passOut = JSON.parse(
      runNodeScript(repoDir, '.verify/stop_gate.mjs', [], {
        conversationId: 's-pass',
        terminationReason: 'NO_TOOL_CALL',
        fullyIdle: true,
      }).stdout,
    );
    assert.equal(passOut.decision, 'stop');
  } finally {
    fs.rmSync(repoDir, { recursive: true, force: true });
  }
}

testTriggersAndStaleMain();
testCommitGateModes();
testStopGateModes();
console.log('ALL VERIFY GATE TESTS PASSED (triggers, commit_gate, stop_gate)');
