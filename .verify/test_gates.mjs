#!/usr/bin/env node
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import * as nodeModule from 'node:module';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const SOURCE_REPO = path.resolve(import.meta.dirname, '..');
const VERIFY_FILES = [
  'gate.json',
  'checks.json',
  'triggers.mjs',
  'commit_gate.mjs',
  'stop_gate.mjs',
  'git_guard.mjs',
];

function git(cwd, args, extraEnv = {}) {
  return execFileSync('git', args, {
    cwd,
    encoding: 'utf8',
    env: { ...process.env, ...extraEnv },
    stdio: ['ignore', 'pipe', 'pipe'],
  }).trim();
}

function tryGit(cwd, args, extraEnv = {}) {
  try {
    const stdout = execFileSync('git', args, {
      cwd,
      encoding: 'utf8',
      env: { ...process.env, ...extraEnv },
      stdio: ['ignore', 'pipe', 'pipe'],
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

  fs.mkdirSync(path.join(tmpDir, '.githooks'), { recursive: true });
  for (const hook of ['pre-commit', 'commit-msg', 'pre-push']) {
    const dest = path.join(tmpDir, '.githooks', hook);
    fs.copyFileSync(path.join(SOURCE_REPO, '.githooks', hook), dest);
    try {
      fs.chmodSync(dest, 0o755);
    } catch {
      // Ignore on platforms without POSIX chmod
    }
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

function setGateConfig(repoDir, mode, protectMain = true) {
  fs.writeFileSync(
    path.join(repoDir, '.verify', 'gate.json'),
    `${JSON.stringify({ mode, protectMain }, null, 2)}\n`,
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
    // Switch to topic branch for normal commit gate tests
    git(repoDir, ['checkout', '-b', 'feat/test']);
    fs.writeFileSync(path.join(repoDir, 'crates', 'xcad-core', 'src', 'lib.rs'), 'pub fn b() {}\n', 'utf8');

    // 1. off mode allows unverified commit
    setGateConfig(repoDir, 'off');
    let out = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-1',
        toolCall: { name: 'run_command', input: { CommandLine: 'git commit -m "wip"' } },
      }).stdout,
    );
    assert.equal(out.decision, 'allow');

    // 2. observe mode logs would-block but allows on topic branch
    setGateConfig(repoDir, 'observe');
    out = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-1',
        toolCall: { name: 'run_command', input: { CommandLine: 'git commit -m "wip"' } },
      }).stdout,
    );
    assert.equal(out.decision, 'allow');
    assert.match(fs.readFileSync(path.join(repoDir, '.verify', 'gate.log'), 'utf8'), /would-block/);

    // 3. enforce mode denies locked file edits & unverified commits twice, allows on 3rd try
    setGateConfig(repoDir, 'enforce');
    const lockedEdit = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-lock',
        toolCall: { name: 'edit_file', input: { Path: path.join(repoDir, '.verify', 'checks.json') } },
      }).stdout,
    );
    assert.equal(lockedEdit.decision, 'deny');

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

    // 11. Regression: combined short flags (-am / -sm) and PowerShell `n newlines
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

function testMainProtectionAndGitHooks() {
  const repoDir = initTempVerifyRepo('protect-main');
  const bareRemote = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-pm-remote-'));
  try {
    git(bareRemote, ['init', '--bare', '-b', 'main']);
    git(repoDir, ['remote', 'add', 'origin', bareRemote]);
    git(repoDir, ['push', '-u', 'origin', 'main']);

    // Activate .githooks via core.hooksPath inside temp repo
    git(repoDir, ['config', 'core.hooksPath', '.githooks']);

    // Even in observe mode + PASS evidence, direct commit on `main` is denied (with no 3rd-try bypass)
    setGateConfig(repoDir, 'observe', true);
    fs.writeFileSync(
      path.join(repoDir, '.verify', 'evidence.md'),
      'VERDICT: PASS\nTESTS: rust(1 passed, 0 failed, 0 skipped); web(1 passed, 0 failed, 0 skipped)\nVerified-by: e2e\n',
      'utf8',
    );
    fs.writeFileSync(path.join(repoDir, 'crates', 'xcad-core', 'src', 'lib.rs'), 'pub fn m() {}\n', 'utf8');

    for (let attempt = 1; attempt <= 4; attempt += 1) {
      const commitOnMain = JSON.parse(
        runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
          conversationId: 'conv-pm-main',
          toolCall: {
            name: 'run_command',
            input: { CommandLine: 'git commit -am "feat: direct on main\n\nVerified-by: e2e"' },
          },
        }).stdout,
      );
      assert.equal(commitOnMain.decision, 'deny', `commit on main attempt ${attempt} must deny`);
    }

    // Bare `git push` while on `main` is denied
    const barePushOnMain = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-pm-push',
        toolCall: { name: 'run_command', input: { CommandLine: 'git push' } },
      }).stdout,
    );
    assert.equal(barePushOnMain.decision, 'deny');

    // Real git pre-commit hook blocks commit on `main`
    const realCommitOnMain = tryGit(repoDir, ['commit', '-am', 'feat: direct on main']);
    assert.notEqual(realCommitOnMain.status, 0, '.githooks/pre-commit must block commit on main');
    assert.match(realCommitOnMain.stderr, /Direct commits on 'main' are forbidden/);

    // Switch to topic branch `feat/test`
    git(repoDir, ['checkout', '-b', 'feat/test']);

    // commit_gate blocks direct pushes targeting main/master or --no-verify
    const blockedPushCmds = [
      'git push origin main',
      'git push origin HEAD:main',
      'git push origin feat/test:main',
      'git push origin +HEAD:refs/heads/main',
      'git push --no-verify origin feat/test',
      'XCAD_ALLOW_MAIN_PUSH=1 git push origin feat/test',
      'git push --repo origin main',
      'git push --repo=origin main',
      'env XCAD_ALLOW_MAIN_PUSH=1 git push origin feat/test',
      'env -i XCAD_ALLOW_MAIN_PUSH=1 git push origin main',
    ];
    for (const cmd of blockedPushCmds) {
      const dialectEnv = cmd.startsWith('env ') ? { XCAD_SHELL_DIALECT: 'posix' } : {};
      const res = JSON.parse(
        runNodeScript(
          repoDir,
          '.verify/commit_gate.mjs',
          [],
          {
            conversationId: 'conv-pm-push-blocked',
            toolCall: { name: 'run_command', input: { CommandLine: cmd } },
          },
          dialectEnv,
        ).stdout,
      );
      assert.equal(res.decision, 'deny', `expected deny for: ${cmd}`);
    }

    // commit_gate blocks combined -nm / -nm<msg> (--no-verify) without conflating -m"son..."
    for (const cmd of [
      'git commit -nm "wip"',
      'git commit -nm"feat: ok\n\nVerified-by: e2e"',
    ]) {
      const res = JSON.parse(
        runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
          conversationId: 'conv-pm-nm-blocked',
          toolCall: { name: 'run_command', input: { CommandLine: cmd } },
        }).stdout,
      );
      assert.equal(res.decision, 'deny', `expected deny for: ${cmd}`);
    }

    const nonFlagNInsideMsg = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-pm-msg-son',
        toolCall: {
          name: 'run_command',
          input: { CommandLine: 'git commit -m"son\n\nVerified-by: e2e"' },
        },
      }).stdout,
    );
    assert.equal(
      nonFlagNInsideMsg.decision,
      'allow',
      'message containing "n" after -m must NOT be misclassified as -n/--no-verify',
    );

    // commit_gate allows topic branch push on feat/test
    for (const allowedCmd of [
      'git push -u origin feat/test',
      'git push origin HEAD',
      'git push --repo=origin feat/test',
    ]) {
      const res = JSON.parse(
        runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
          conversationId: 'conv-pm-push-ok',
          toolCall: { name: 'run_command', input: { CommandLine: allowedCmd } },
        }).stdout,
      );
      assert.equal(res.decision, 'allow', `expected allow for: ${allowedCmd}`);
    }

    // Real git pre-commit allows commit on `feat/test`
    const realCommitOnTopic = tryGit(repoDir, [
      'commit',
      '-am',
      'feat: topic commit\n\nVerified-by: unit',
    ]);
    assert.equal(
      realCommitOnTopic.status,
      0,
      `.githooks/pre-commit should allow topic commit: ${realCommitOnTopic.stderr}`,
    );

    // Real git pre-push blocks `git push origin feat/test:main`
    const realPushToMain = tryGit(repoDir, ['push', 'origin', 'feat/test:main']);
    assert.notEqual(realPushToMain.status, 0, '.githooks/pre-push must block push to refs/heads/main');
    assert.match(realPushToMain.stderr, /refs\/heads\/main/);

    // Real git pre-push allows `git push -u origin feat/test`
    const realPushTopic = tryGit(repoDir, ['push', '-u', 'origin', 'feat/test']);
    assert.equal(
      realPushTopic.status,
      0,
      `.githooks/pre-push should allow topic branch push: ${realPushTopic.stderr}`,
    );
  } finally {
    fs.rmSync(repoDir, { recursive: true, force: true });
    fs.rmSync(bareRemote, { recursive: true, force: true });
  }
}

function testStopGateModes() {
  const repoDir = initTempVerifyRepo('stop-gate');
  try {
    fs.writeFileSync(path.join(repoDir, 'crates', 'xcad-core', 'src', 'lib.rs'), 'pub fn c() {}\n', 'utf8');

    setGateConfig(repoDir, 'enforce');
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

    setGateConfig(repoDir, 'observe');
    out = JSON.parse(
      runNodeScript(repoDir, '.verify/stop_gate.mjs', [], {
        conversationId: 's-obs',
        terminationReason: 'NO_TOOL_CALL',
        fullyIdle: true,
      }).stdout,
    );
    assert.equal(out.decision, 'stop');

    setGateConfig(repoDir, 'enforce');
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

function testEnforceGitHooks() {
  const repoDir = initTempVerifyRepo('enforce-git-hooks');
  const bareRemote = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-enforce-remote-'));
  try {
    git(bareRemote, ['init', '--bare', '-b', 'main']);
    git(repoDir, ['remote', 'add', 'origin', bareRemote]);
    git(repoDir, ['push', '-u', 'origin', 'main']);
    git(repoDir, ['config', 'core.hooksPath', '.githooks']);
    git(repoDir, ['checkout', '-b', 'feat/enforce-hooks']);

    setGateConfig(repoDir, 'enforce', true);

    // Locked patterns protect .verify/*.mjs, .verify/gate.json, .githooks/**, and scripts/check-*.mjs,
    // while allowing .verify/proof/** runtime probe scripts.
    for (const lockedRel of [
      '.verify/gate.json',
      '.verify/new_gate.mjs',
      '.githooks/commit-msg',
      'scripts/check-licenses.mjs',
    ]) {
      const editRes = JSON.parse(
        runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
          conversationId: 'conv-lock-expanded',
          toolCall: { name: 'edit_file', input: { Path: path.join(repoDir, lockedRel) } },
        }).stdout,
      );
      assert.equal(editRes.decision, 'deny', `expected PreToolUse deny for ${lockedRel}`);
    }

    const proofProbeEdit = JSON.parse(
      runNodeScript(repoDir, '.verify/commit_gate.mjs', [], {
        conversationId: 'conv-proof-probe',
        toolCall: {
          name: 'write_file',
          input: { Path: path.join(repoDir, '.verify', 'proof', 'run-1', 'probe.mjs') },
        },
      }).stdout,
    );
    assert.equal(
      proofProbeEdit.decision,
      'allow',
      '.verify/*.mjs must not block .verify/proof/** probe scripts',
    );

    const libPath = path.join(repoDir, 'crates', 'xcad-core', 'src', 'lib.rs');
    const evidencePath = path.join(repoDir, '.verify', 'evidence.md');
    fs.writeFileSync(libPath, 'pub fn enforced_1() {}\n', 'utf8');

    // 1. Missing .verify/evidence.md is blocked by .githooks/commit-msg
    const missingEv = tryGit(repoDir, [
      'commit',
      '-am',
      'feat: missing evidence\n\nVerified-by: unit',
    ]);
    assert.notEqual(missingEv.status, 0, 'commit-msg must reject missing .verify/evidence.md');
    assert.match(missingEv.stderr, /missing \.verify\/evidence\.md/);

    // 2. Explicit waiver Verified-by: none - <reason> passes without .verify/evidence.md
    const waiverCommit = tryGit(repoDir, [
      'commit',
      '-am',
      'docs: waiver commit\n\nVerified-by: none - docs only',
    ]);
    assert.equal(waiverCommit.status, 0, `waiver commit should pass: ${waiverCommit.stderr}`);

    // 3. Stale .verify/evidence.md is blocked by .githooks/commit-msg
    fs.writeFileSync(
      evidencePath,
      'VERDICT: PASS\nTESTS: rust(1 passed, 0 failed, 0 skipped); web(1 passed, 0 failed, 0 skipped)\nVerified-by: unit\n',
      'utf8',
    );
    const pastTime = new Date(Date.now() - 5000);
    fs.utimesSync(evidencePath, pastTime, pastTime);
    fs.writeFileSync(libPath, 'pub fn enforced_2() {}\n', 'utf8');

    const staleEv = tryGit(repoDir, [
      'commit',
      '-am',
      'feat: stale evidence\n\nVerified-by: unit',
    ]);
    assert.notEqual(staleEv.status, 0, 'commit-msg must reject stale .verify/evidence.md');
    assert.match(staleEv.stderr, /stale/);

    // 4. Fresh PASS evidence without Verified-by: trailer in commit message is blocked
    fs.writeFileSync(
      evidencePath,
      'VERDICT: PASS\nTESTS: rust(1 passed, 0 failed, 0 skipped); web(1 passed, 0 failed, 0 skipped)\nVerified-by: unit\n',
      'utf8',
    );
    const missingTrailer = tryGit(repoDir, ['commit', '-am', 'feat: forgot trailer']);
    assert.notEqual(missingTrailer.status, 0, 'commit-msg must reject missing Verified-by trailer');
    assert.match(missingTrailer.stderr, /Verified-by:/);

    // 5. Fresh PASS evidence + valid Verified-by: trailer succeeds and pushes cleanly
    const validCommit = tryGit(repoDir, [
      'commit',
      '-am',
      'feat: verified topic commit\n\nVerified-by: unit',
    ]);
    assert.equal(validCommit.status, 0, `valid commit should pass: ${validCommit.stderr}`);

    const validPush = tryGit(repoDir, ['push', '-u', 'origin', 'feat/enforce-hooks']);
    assert.equal(validPush.status, 0, `valid push should pass: ${validPush.stderr}`);

    // 6. Staged locked file without Locked-files-authorized: trailer is blocked by commit-msg,
    //    and allowed when Locked-files-authorized: trailer is supplied.
    fs.appendFileSync(path.join(repoDir, '.verify', 'checks.json'), '\n', 'utf8');
    fs.writeFileSync(
      evidencePath,
      'VERDICT: PASS\nTESTS: rust(1 passed, 0 failed, 0 skipped); web(1 passed, 0 failed, 0 skipped)\nVerified-by: unit\n',
      'utf8',
    );

    const unauthorizedLocked = tryGit(repoDir, [
      'commit',
      '-am',
      'chore: tamper checks\n\nVerified-by: unit',
    ]);
    assert.notEqual(
      unauthorizedLocked.status,
      0,
      'commit-msg must block locked file edit without Locked-files-authorized trailer',
    );
    assert.match(unauthorizedLocked.stderr, /Locked-files-authorized/);

    const authorizedLocked = tryGit(repoDir, [
      'commit',
      '-am',
      'chore: update checks\n\nLocked-files-authorized: gate self-test\nVerified-by: unit',
    ]);
    assert.equal(
      authorizedLocked.status,
      0,
      `authorized locked file commit should pass: ${authorizedLocked.stderr}`,
    );
    assert.equal(tryGit(repoDir, ['push', 'origin', 'feat/enforce-hooks']).status, 0);

    // 7. A commit created with --no-verify (missing Verified-by:) is caught locally by .githooks/pre-push
    fs.writeFileSync(libPath, 'pub fn bypassed() {}\n', 'utf8');
    git(repoDir, ['commit', '--no-verify', '-am', 'feat: bypassed commit-msg']);
    const bypassedPush = tryGit(repoDir, ['push', 'origin', 'feat/enforce-hooks']);
    assert.notEqual(
      bypassedPush.status,
      0,
      '.githooks/pre-push must block --no-verify commits missing Verified-by trailer',
    );
    assert.match(bypassedPush.stderr, /missing a valid Verified-by: trailer/);

    // 8. A --no-verify commit WITH Verified-by: trailer is still blocked by pre-push when
    //    .verify/evidence.md is missing or FAIL (while pure waiver branches pass without evidence.md).
    git(repoDir, ['checkout', '-b', 'feat/waiver-push', 'origin/main']);
    fs.rmSync(evidencePath, { force: true });
    fs.writeFileSync(libPath, 'pub fn doc_only() {}\n', 'utf8');
    assert.equal(
      tryGit(repoDir, ['commit', '-am', 'docs: waiver branch\n\nVerified-by: none - docs']).status,
      0,
    );
    assert.equal(
      tryGit(repoDir, ['push', '-u', 'origin', 'feat/waiver-push']).status,
      0,
      'pure waiver branch push should succeed without .verify/evidence.md',
    );

    git(repoDir, ['checkout', '-b', 'feat/missing-ev-push', 'origin/main']);
    fs.rmSync(evidencePath, { force: true });
    fs.writeFileSync(libPath, 'pub fn forged_trailer() {}\n', 'utf8');
    git(repoDir, ['commit', '--no-verify', '-am', 'feat: forged trailer\n\nVerified-by: unit']);
    const missingEvPush = tryGit(repoDir, ['push', '-u', 'origin', 'feat/missing-ev-push']);
    assert.notEqual(
      missingEvPush.status,
      0,
      'pre-push must block non-waived push when .verify/evidence.md is missing',
    );
    assert.match(missingEvPush.stderr, /missing \.verify\/evidence\.md/);

    fs.writeFileSync(
      evidencePath,
      'VERDICT: FAIL\nTESTS: rust(0 passed, 1 failed, 0 skipped); web(1 passed, 0 failed, 0 skipped)\nVerified-by: unit\n',
      'utf8',
    );
    const failEvPush = tryGit(repoDir, ['push', '-u', 'origin', 'feat/missing-ev-push']);
    assert.notEqual(
      failEvPush.status,
      0,
      'pre-push must block non-waived push when .verify/evidence.md is FAIL',
    );
    assert.match(failEvPush.stderr, /does not contain VERDICT: PASS/);

    // 9. Merge commit modifying a locked file only inside merge resolution (--no-verify)
    //    is blocked by pre-push without Locked-files-authorized:, and allowed when authorized.
    git(repoDir, ['checkout', '-b', 'feat/merge-side', 'origin/main']);
    fs.writeFileSync(path.join(repoDir, 'side.txt'), 'side\n', 'utf8');
    git(repoDir, ['add', 'side.txt']);
    git(repoDir, [
      'commit',
      '--no-verify',
      '-m',
      'feat: side commit\n\nLocked-files-authorized: merge test\nVerified-by: unit',
    ]);

    git(repoDir, ['checkout', '-b', 'feat/merge-mainline', 'origin/main']);
    fs.writeFileSync(path.join(repoDir, 'mainline.txt'), 'mainline\n', 'utf8');
    git(repoDir, ['add', 'mainline.txt']);
    git(repoDir, [
      'commit',
      '--no-verify',
      '-m',
      'feat: mainline commit\n\nLocked-files-authorized: merge test\nVerified-by: unit',
    ]);

    git(repoDir, ['merge', '--no-commit', '--no-ff', 'feat/merge-side']);
    fs.appendFileSync(path.join(repoDir, '.verify', 'checks.json'), '\n', 'utf8');
    git(repoDir, ['add', '.verify/checks.json']);
    git(repoDir, ['commit', '--no-verify', '-m', 'chore: evil merge\n\nVerified-by: unit']);

    fs.writeFileSync(
      evidencePath,
      'VERDICT: PASS\nTESTS: rust(1 passed, 0 failed, 0 skipped); web(1 passed, 0 failed, 0 skipped)\nVerified-by: unit\n',
      'utf8',
    );
    const evilMergePush = tryGit(repoDir, ['push', '-u', 'origin', 'feat/merge-mainline']);
    assert.notEqual(
      evilMergePush.status,
      0,
      'pre-push must block merge commit editing locked file without Locked-files-authorized',
    );
    assert.match(evilMergePush.stderr, /Locked-files-authorized/);

    git(repoDir, [
      'commit',
      '--amend',
      '--no-verify',
      '-m',
      'chore: authorized merge\n\nLocked-files-authorized: merge test\nVerified-by: unit',
    ]);
    assert.equal(
      tryGit(repoDir, ['push', '-u', 'origin', 'feat/merge-mainline']).status,
      0,
      'authorized merge commit should pass pre-push',
    );

    // 10. Clean `git merge origin/main` (taking upstream locked-file update) passes without false positive,
    //     while `git merge -s ours origin/main` (reverting upstream locked-file update) is blocked.
    git(repoDir, ['checkout', '-b', 'feat/clean-sync', 'origin/main']);
    fs.writeFileSync(libPath, 'pub fn before_upstream() {}\n', 'utf8');
    fs.writeFileSync(
      evidencePath,
      'VERDICT: PASS\nTESTS: rust(1 passed, 0 failed, 0 skipped); web(1 passed, 0 failed, 0 skipped)\nVerified-by: unit\n',
      'utf8',
    );
    assert.equal(
      tryGit(repoDir, ['commit', '-am', 'feat: before upstream\n\nVerified-by: unit']).status,
      0,
    );
    git(repoDir, ['branch', 'feat/ours-revert', 'feat/clean-sync']);

    const otherClone = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-other-clone-'));
    try {
      git(otherClone, ['clone', '-b', 'main', bareRemote, '.']);
      git(otherClone, ['config', 'user.name', 'Upstream']);
      git(otherClone, ['config', 'user.email', 'upstream@example.com']);
      const upstreamChecksPath = path.join(otherClone, '.verify', 'checks.json');
      const checksObj = JSON.parse(fs.readFileSync(upstreamChecksPath, 'utf8'));
      checksObj.checks.push({
        id: 'upstream-lock-sync-test',
        when: ['never/**'],
        check: 'noop',
        why: 'test upstream locked file sync',
      });
      fs.writeFileSync(upstreamChecksPath, `${JSON.stringify(checksObj, null, 2)}\n`, 'utf8');
      git(otherClone, ['add', '.verify/checks.json']);
      git(otherClone, [
        'commit',
        '-m',
        'chore: upstream checks update\n\nLocked-files-authorized: upstream\nVerified-by: none - fixture',
      ]);
      git(otherClone, ['push', 'origin', 'main']);

      git(repoDir, ['fetch', 'origin']);

      // 10a. Clean sync merge with origin/main passes without Locked-files-authorized
      git(repoDir, ['checkout', 'feat/clean-sync']);
      git(repoDir, [
        'merge',
        '--no-ff',
        '--no-verify',
        'origin/main',
        '-m',
        'chore: sync origin/main\n\nVerified-by: unit',
      ]);
      fs.writeFileSync(
        evidencePath,
        'VERDICT: PASS\nTESTS: rust(1 passed, 0 failed, 0 skipped); web(1 passed, 0 failed, 0 skipped)\nVerified-by: unit\n',
        'utf8',
      );
      const cleanSyncPush = tryGit(repoDir, ['push', '-u', 'origin', 'feat/clean-sync']);
      assert.equal(
        cleanSyncPush.status,
        0,
        `clean merge of origin/main should not false-flag upstream locked file: ${cleanSyncPush.stderr}`,
      );

      // 10b. `-s ours` merge reverting origin/main's locked-file update is blocked
      git(repoDir, ['checkout', 'feat/ours-revert']);
      git(repoDir, [
        'merge',
        '-s',
        'ours',
        '--no-ff',
        '--no-verify',
        'origin/main',
        '-m',
        'chore: revert upstream checks via ours\n\nVerified-by: unit',
      ]);
      fs.writeFileSync(
        evidencePath,
        'VERDICT: PASS\nTESTS: rust(1 passed, 0 failed, 0 skipped); web(1 passed, 0 failed, 0 skipped)\nVerified-by: unit\n',
        'utf8',
      );
      const oursRevertPush = tryGit(repoDir, ['push', '-u', 'origin', 'feat/ours-revert']);
      assert.notEqual(
        oursRevertPush.status,
        0,
        'pre-push must block -s ours merge that reverts upstream locked-file change',
      );
      assert.match(oursRevertPush.stderr, /Locked-files-authorized/);

      // 11. Force-push when remote branch moved to an unfetched SHA fails closed instead of returning []
      git(otherClone, ['fetch', 'origin']);
      git(otherClone, ['checkout', '-b', 'feat/clean-sync', 'origin/feat/clean-sync']);
      fs.writeFileSync(path.join(otherClone, 'remote-advance.txt'), 'remote\n', 'utf8');
      git(otherClone, ['add', 'remote-advance.txt']);
      git(otherClone, ['commit', '-m', 'feat: remote advance\n\nVerified-by: unit']);
      git(otherClone, ['push', 'origin', 'feat/clean-sync']);

      // Back in repoDir (WITHOUT fetching otherClone's commit!), create an unverified commit and force-push
      git(repoDir, ['checkout', 'feat/clean-sync']);
      fs.writeFileSync(libPath, 'pub fn force_unverified() {}\n', 'utf8');
      git(repoDir, ['commit', '--no-verify', '-am', 'feat: unverified force push']);
      const unfetchedForcePush = tryGit(repoDir, ['push', '--force', 'origin', 'feat/clean-sync']);
      assert.notEqual(
        unfetchedForcePush.status,
        0,
        'pre-push must fail closed when remoteSha is absent locally during force-push',
      );
      assert.match(unfetchedForcePush.stderr, /unable to enumerate outgoing commits/);
    } finally {
      fs.rmSync(otherClone, { recursive: true, force: true });
    }
  } finally {
    fs.rmSync(repoDir, { recursive: true, force: true });
    fs.rmSync(bareRemote, { recursive: true, force: true });
  }
}

async function loadPiHarnessModule({ forceTranspile = false } = {}) {
  const harnessPath = path.join(SOURCE_REPO, '.pi', 'extensions', 'harness.ts');
  if (!forceTranspile) {
    try {
      return await import(pathToFileURL(harnessPath).href);
    } catch (err) {
      if (err?.code !== 'ERR_UNKNOWN_FILE_EXTENSION') {
        throw err;
      }
    }
  }

  const tsSource = fs.readFileSync(harnessPath, 'utf8');
  let jsCode = null;
  try {
    const tsPkg = await import('typescript');
    const ts = tsPkg.default ?? tsPkg;
    jsCode = ts.transpileModule(tsSource, {
      compilerOptions: {
        module: ts.ModuleKind.ES2022,
        target: ts.ScriptTarget.ES2022,
      },
    }).outputText;
  } catch (tsErr) {
    if (typeof nodeModule.stripTypeScriptTypes === 'function') {
      jsCode = nodeModule.stripTypeScriptTypes(tsSource);
    } else {
      throw tsErr;
    }
  }

  const verifyUrlPrefix = `${pathToFileURL(path.join(SOURCE_REPO, '.verify')).href}/`;
  const rewritten = jsCode.replace(/(['"])\.\.\/\.\.\/\.verify\//g, `$1${verifyUrlPrefix}`);
  const tmpMjs = path.join(
    os.tmpdir(),
    `xcad-pi-harness-${process.pid}-${Date.now()}-${Math.random().toString(16).slice(2)}.mjs`,
  );
  fs.writeFileSync(tmpMjs, rewritten, 'utf8');
  try {
    return await import(pathToFileURL(tmpMjs).href);
  } finally {
    fs.rmSync(tmpMjs, { force: true });
  }
}

async function testPiHarnessExtension() {
  const repoDir = initTempVerifyRepo('pi-harness');
  const outsideDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-pi-outside-'));
  try {
    setGateConfig(repoDir, 'enforce', true);

    // Seed .agents/rules with an always_on rule, a glob rule, and an outside symlink (must be ignored)
    const rulesDir = path.join(repoDir, '.agents', 'rules');
    fs.mkdirSync(rulesDir, { recursive: true });
    fs.writeFileSync(
      path.join(rulesDir, 'clean_room.md'),
      [
        '---',
        'trigger: always_on',
        'description: "Original IP rules"',
        '---',
        '100% original implementation required.',
        '',
      ].join('\n'),
      'utf8',
    );
    fs.writeFileSync(
      path.join(rulesDir, 'rust_rules.md'),
      [
        '---',
        'trigger: glob',
        'description: "Rust coding rules"',
        'globs: "*.rs, Cargo.toml"',
        '---',
        'No production unwrap.',
        '',
      ].join('\n'),
      'utf8',
    );
    const secretOutside = path.join(outsideDir, 'outside.md');
    fs.writeFileSync(secretOutside, 'OUTSIDE_SECRET_CONTENT\n', 'utf8');
    try {
      fs.symlinkSync(secretOutside, path.join(rulesDir, 'escaped.md'));
      fs.symlinkSync(rulesDir, path.join(rulesDir, 'loop_dir'));
    } catch {
      // Symlinks may require elevated privileges on non-dev Windows runners
    }

    const piExtDir = path.join(repoDir, '.pi', 'extensions');
    fs.mkdirSync(piExtDir, { recursive: true });
    fs.writeFileSync(path.join(piExtDir, 'harness.ts'), '// placeholder\n', 'utf8');
    git(repoDir, ['add', '.']);
    git(repoDir, [
      'commit',
      '-m',
      'chore: add rules and pi harness fixture\n\nLocked-files-authorized: test fixture\nVerified-by: none - test fixture',
    ]);

    const { createXcadPiHarness } = await loadPiHarnessModule();
    // Also exercise the Node 22.0..22.17 transpilation fallback explicitly
    const transpiledMod = await loadPiHarnessModule({ forceTranspile: true });
    assert.equal(typeof transpiledMod.createXcadPiHarness, 'function');
    const handlers = new Map();
    const fakePi = {
      on(eventName, handler) {
        handlers.set(eventName, handler);
      },
    };
    createXcadPiHarness(repoDir)(fakePi);

    const beforeStart = handlers.get('before_agent_start');
    const onToolCall = handlers.get('tool_call');
    const beforeSettle = handlers.get('agent_before_settle');
    assert.ok(beforeStart && onToolCall && beforeSettle, 'all 3 Pi lifecycle handlers must register');

    const notifications = [];
    const makeCtx = (sessionId, overrides = {}) => ({
      cwd: repoDir,
      hasUI: true,
      isProjectTrusted: () => true,
      sessionManager: { getSessionId: () => sessionId },
      ui: {
        notify(msg, level) {
          notifications.push({ msg, level });
        },
      },
      ...overrides,
    });

    // 1. before_agent_start injects always_on body + glob index, ignores escaped symlinks, and respects trust/cwd
    const untrustedSections = {};
    await beforeStart(
      { systemPrompt: 'base', systemPromptOptions: { sections: untrustedSections } },
      makeCtx('pi-s1', { isProjectTrusted: () => false }),
    );
    assert.equal(untrustedSections.xcad_rules, undefined, 'untrusted project must not load workspace rules');

    const outsideSections = {};
    await beforeStart(
      { systemPrompt: 'base', systemPromptOptions: { sections: outsideSections } },
      makeCtx('pi-s1', { cwd: outsideDir }),
    );
    assert.equal(outsideSections.xcad_rules, undefined, 'outside cwd must not load xCAD rules');

    const trustedSections = {};
    await beforeStart(
      { systemPrompt: 'base', systemPromptOptions: { sections: trustedSections } },
      makeCtx('pi-s1'),
    );
    assert.match(trustedSections.xcad_rules, /100% original implementation required\./);
    assert.match(trustedSections.xcad_rules, /\.agents\/rules\/rust_rules\.md/);
    assert.match(trustedSections.xcad_rules, /\*\.rs, Cargo\.toml/);
    assert.doesNotMatch(trustedSections.xcad_rules, /OUTSIDE_SECRET_CONTENT/);

    // 2. tool_call blocks self-edits to .pi/extensions/harness.ts and @-prefixed / file:// locked paths
    const selfEditBlock = await onToolCall(
      { toolName: 'edit', input: { path: '.pi/extensions/harness.ts', edits: [] } },
      makeCtx('pi-lock'),
    );
    assert.equal(selfEditBlock?.block, true, '.pi/extensions/harness.ts must self-lock against edit');

    const atPrefixBlock = await onToolCall(
      { toolName: 'write', input: { path: '@.verify/checks.json', content: '{}' } },
      makeCtx('pi-lock'),
    );
    assert.equal(atPrefixBlock?.block, true, '@-prefixed locked path must be normalized and blocked');

    const fileUrlTarget = pathToFileURL(path.join(repoDir, '.verify', 'gate.json')).href;
    const fileUrlBlock = await onToolCall(
      { toolName: 'edit', input: { path: fileUrlTarget, edits: [] } },
      makeCtx('pi-lock'),
    );
    assert.equal(fileUrlBlock?.block, true, 'file:// locked path must be normalized and blocked');

    // Commit on main is blocked via bash tool
    const mainCommitBlock = await onToolCall(
      { toolName: 'bash', input: { command: 'git commit -m "feat: direct on main"' } },
      makeCtx('pi-main'),
    );
    assert.equal(mainCommitBlock?.block, true, 'bash commit on main must be blocked');

    // Topic branch unverified commit is blocked, PowerShell backtick waiver commit is allowed
    git(repoDir, ['checkout', '-b', 'feat/pi-topic']);
    fs.writeFileSync(path.join(repoDir, 'crates', 'xcad-core', 'src', 'lib.rs'), 'pub fn pi() {}\n', 'utf8');

    const unverifiedBashCommit = await onToolCall(
      { toolName: 'bash', input: { command: 'git commit -am "feat: wip"' } },
      makeCtx('pi-topic-1'),
    );
    assert.equal(unverifiedBashCommit?.block, true, 'unverified bash commit on topic branch must be blocked');

    const unverifiedPsCommit = await onToolCall(
      { toolName: 'powershell', input: { command: 'git commit -am "feat: ps-unverified"' } },
      makeCtx('pi-topic-ps-deny'),
    );
    assert.equal(unverifiedPsCommit?.block, true, 'unverified powershell commit must reach commit gate and block');

    const psWaiverCommit = await onToolCall(
      {
        toolName: 'powershell',
        input: { command: 'git commit -am "docs: ps`n`nVerified-by: none - docs"' },
      },
      makeCtx('pi-topic-ps'),
    );
    assert.equal(psWaiverCommit, undefined, 'powershell tool must use powershell dialect for `n newlines');
    assert.match(
      fs.readFileSync(path.join(repoDir, '.verify', 'gate.log'), 'utf8'),
      /waiver-allow pi-topic-ps: docs/,
      'powershell waiver commit must log waiver-allow in gate.log',
    );

    // Reject .agents/rules directory symlink pointing outside workspace
    const externalRulesRepo = initTempVerifyRepo('pi-ext-rules-escape');
    try {
      fs.mkdirSync(path.join(externalRulesRepo, '.agents'), { recursive: true });
      const extRulesTarget = path.join(outsideDir, 'ext-rules');
      fs.mkdirSync(extRulesTarget, { recursive: true });
      fs.writeFileSync(path.join(extRulesTarget, 'leak.md'), 'LEAKED_RULE_BODY\n', 'utf8');
      let linkedRulesDir = false;
      try {
        fs.symlinkSync(
          extRulesTarget,
          path.join(externalRulesRepo, '.agents', 'rules'),
          process.platform === 'win32' ? 'junction' : 'dir',
        );
        linkedRulesDir = true;
      } catch {
        linkedRulesDir = false;
      }
      if (linkedRulesDir) {
        assert.equal(
          transpiledMod.buildWorkspaceRulesSection(externalRulesRepo),
          null,
          'rules root symlink outside workspace must be rejected',
        );
      }
    } finally {
      fs.rmSync(externalRulesRepo, { recursive: true, force: true });
    }

    // 3. agent_before_settle skips aborted / non-idle runs, enforces 3 continuations on normal completed
    //    turns (where Pi passes canContinue: false before custom_message draft is committed), and stops on PASS
    const abortedSettle = await beforeSettle(
      {
        outcome: 'aborted',
        entries: [],
        continue: false,
        context: { canContinue: false, pendingMessages: [] },
      },
      makeCtx('pi-stop'),
    );
    assert.equal(abortedSettle, undefined, 'aborted run must not be forced to continue');

    for (let attempt = 1; attempt <= 3; attempt += 1) {
      const cont = await beforeSettle(
        {
          outcome: 'completed',
          entries: [],
          continue: false,
          context: { canContinue: false, pendingMessages: [] },
        },
        makeCtx('pi-stop'),
      );
      assert.equal(cont?.continue, true, `dirty workspace attempt ${attempt} must request continuation`);
      assert.equal(cont?.entries?.length, 1);
      assert.equal(cont?.entries?.[0]?.customType, 'xcad-verify-stop-gate');
    }

    const fourthSettle = await beforeSettle(
      {
        outcome: 'completed',
        entries: [],
        continue: false,
        context: { canContinue: false, pendingMessages: [] },
      },
      makeCtx('pi-stop'),
    );
    assert.equal(fourthSettle, undefined, '4th settle after 3 blocks must escalate to NEEDS-HUMAN.md and settle');
    assert.ok(fs.existsSync(path.join(repoDir, '.verify', 'NEEDS-HUMAN.md')));

    fs.writeFileSync(
      path.join(repoDir, '.verify', 'evidence.md'),
      'VERDICT: PASS\nTESTS: rust(1 passed, 0 failed, 0 skipped); web(1 passed, 0 failed, 0 skipped)\nVerified-by: unit\n',
      'utf8',
    );
    const passSettle = await beforeSettle(
      {
        outcome: 'completed',
        entries: [],
        continue: false,
        context: { canContinue: false, pendingMessages: [] },
      },
      makeCtx('pi-stop-pass'),
    );
    assert.equal(passSettle, undefined, 'fresh VERDICT: PASS evidence must allow Pi to settle cleanly');

    // 4. Untracked file inside a newly added directory invalidates earlier PASS evidence
    const oldTime = new Date(Date.now() - 5000);
    fs.utimesSync(path.join(repoDir, '.verify', 'evidence.md'), oldTime, oldTime);
    fs.mkdirSync(path.join(repoDir, 'src-extra'), { recursive: true });
    fs.writeFileSync(path.join(repoDir, 'src-extra', 'new_untracked.rs'), 'pub fn u() {}\n', 'utf8');
    const untrackedDirCont = await beforeSettle(
      {
        outcome: 'completed',
        entries: [],
        continue: false,
        context: { canContinue: false, pendingMessages: [] },
      },
      makeCtx('pi-untracked-subdir'),
    );
    assert.equal(
      untrackedDirCont?.continue,
      true,
      'untracked file in newly created directory must mark earlier PASS evidence stale',
    );
    fs.rmSync(path.join(repoDir, 'src-extra'), { recursive: true, force: true });

    // 5. Clean-workspace settle clears prior retry counter so a subsequent dirty task starts fresh
    git(repoDir, ['checkout', '--', 'crates/xcad-core/src/lib.rs']);
    fs.rmSync(path.join(repoDir, '.verify', 'evidence.md'), { force: true });
    fs.writeFileSync(
      path.join(repoDir, '.verify', '.tries'),
      `${JSON.stringify({ 'pi-clean-reset': 3 }, null, 2)}\n`,
      'utf8',
    );
    const cleanSettle = await beforeSettle(
      {
        outcome: 'completed',
        entries: [],
        continue: false,
        context: { canContinue: false, pendingMessages: [] },
      },
      makeCtx('pi-clean-reset'),
    );
    assert.equal(cleanSettle, undefined);
    fs.writeFileSync(path.join(repoDir, 'crates', 'xcad-core', 'src', 'lib.rs'), 'pub fn after_clean() {}\n', 'utf8');
    const afterCleanCont = await beforeSettle(
      {
        outcome: 'completed',
        entries: [],
        continue: false,
        context: { canContinue: false, pendingMessages: [] },
      },
      makeCtx('pi-clean-reset'),
    );
    assert.equal(
      afterCleanCont?.continue,
      true,
      'clean settle must reset session retry count so subsequent dirty work gets a fresh budget',
    );

    // 6. Pre-verification file deletion passes, while post-verification deletion-only diff invalidates PASS evidence
    git(repoDir, ['checkout', '--', 'crates/xcad-core/src/lib.rs']);
    const delFileA = path.join(repoDir, 'crates', 'xcad-core', 'src', 'to_delete_a.rs');
    const delFileB = path.join(repoDir, 'crates', 'xcad-core', 'src', 'to_delete_b.rs');
    fs.writeFileSync(delFileA, 'pub fn a() {}\n', 'utf8');
    fs.writeFileSync(delFileB, 'pub fn b() {}\n', 'utf8');
    git(repoDir, ['add', '.']);
    git(repoDir, ['commit', '-m', 'chore: seed deletable files\n\nVerified-by: none - fixture']);

    fs.unlinkSync(delFileA);
    const afterDelTime = new Date(Date.now() + 2000);
    fs.writeFileSync(
      path.join(repoDir, '.verify', 'evidence.md'),
      'VERDICT: PASS\nTESTS: rust(1 passed, 0 failed, 0 skipped); web(1 passed, 0 failed, 0 skipped)\nVerified-by: unit\n',
      'utf8',
    );
    fs.utimesSync(path.join(repoDir, '.verify', 'evidence.md'), afterDelTime, afterDelTime);
    const verifiedDeletionSettle = await beforeSettle(
      {
        outcome: 'completed',
        entries: [],
        continue: false,
        context: { canContinue: false, pendingMessages: [] },
      },
      makeCtx('pi-del-check'),
    );
    assert.equal(verifiedDeletionSettle, undefined, 'already-verified file deletion must be accepted');

    // Now make evidence older than the next deletion (both disk unlink and index-only git rm --cached)
    const beforeSecondDel = new Date(Date.now() - 5000);
    fs.utimesSync(path.join(repoDir, '.verify', 'evidence.md'), beforeSecondDel, beforeSecondDel);
    fs.unlinkSync(delFileB);
    const unverifiedDelCont = await beforeSettle(
      {
        outcome: 'completed',
        entries: [],
        continue: false,
        context: { canContinue: false, pendingMessages: [] },
      },
      makeCtx('pi-del-check'),
    );
    assert.equal(
      unverifiedDelCont?.continue,
      true,
      'deletion performed after PASS evidence must invalidate earlier PASS evidence',
    );

    assert.ok(notifications.length > 0, 'UI warnings should be emitted when hasUI is true');
  } finally {
    fs.rmSync(repoDir, { recursive: true, force: true });
    fs.rmSync(outsideDir, { recursive: true, force: true });
  }
}

testTriggersAndStaleMain();
testCommitGateModes();
testMainProtectionAndGitHooks();
testEnforceGitHooks();
testStopGateModes();
await testPiHarnessExtension();
console.log('ALL VERIFY GATE TESTS PASSED (triggers, commit_gate, protect_main, git_hooks, stop_gate, pi_harness)');
