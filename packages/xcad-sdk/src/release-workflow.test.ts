import fs from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

const REPO_ROOT = path.resolve(import.meta.dirname, '../../..');
const RELEASE_WORKFLOW_PATH = path.join(REPO_ROOT, '.github/workflows/release.yml');

describe('GitHub Release Tag automated packaging workflow (.github/workflows/release.yml)', () => {
  it('defines tag-triggered cross-platform host & offline-Docker release packaging with SHA256SUMS and zero external registry pushes', () => {
    expect(fs.existsSync(RELEASE_WORKFLOW_PATH)).toBe(true);
    const raw = fs.readFileSync(RELEASE_WORKFLOW_PATH, 'utf8');

    // Must be LF-clean and protected by .gitattributes eol=lf on Windows checkouts
    const gitattributes = fs.readFileSync(path.join(REPO_ROOT, '.gitattributes'), 'utf8');
    expect(gitattributes).toContain('.github/workflows/*.yml text eol=lf');
    expect(raw.includes('\r\n')).toBe(false);

    // Non-reserved tag variable for workflow_dispatch + push
    expect(raw).toContain('XCAD_RELEASE_TAG');
    expect(raw).not.toContain('GITHUB_REF_NAME:');

    // Tag push + manual dispatch triggers
    expect(raw).toContain('tags:');
    expect(raw).toContain('v[0-9]+.[0-9]+.[0-9]*');
    expect(raw).toContain('workflow_dispatch:');

    // Strict version-tag parity enforcement (--require-tag)
    expect(raw).toContain('node scripts/bump-version.mjs --check --require-tag');
    expect(raw).toContain('node scripts/package-release.mjs --target host --require-tag');
    expect(raw).toContain('node scripts/package-docker-offline.mjs');
    expect(raw).toContain('--require-tag');

    // Native 3-runner matrix covering Linux x64, Linux arm64, Windows x64 + amd64/arm64 offline Docker bundles
    expect(raw).toContain('ubuntu-latest');
    expect(raw).toContain('ubuntu-24.04-arm');
    expect(raw).toContain('windows-latest');
    expect(raw).toContain('linux-x64');
    expect(raw).toContain('linux-arm64');
    expect(raw).toContain('windows-x64');

    // Consolidated SHA256SUMS.txt + GitHub Release creation with prerelease awareness
    expect(raw).toContain('SHA256SUMS.txt');
    expect(raw).toContain('contents: write');
    expect(raw).toContain('gh release create');
    expect(raw).toContain('--verify-tag');
    expect(raw).toContain('--generate-notes');

    // Must never push images to Docker Hub or GHCR
    expect(raw).not.toMatch(/docker\s+push\b/i);
    expect(raw).not.toContain('docker/login-action');

    // Dockerfile must use static musl wasm-bindgen on both amd64 & arm64 so Debian bookworm (glibc 2.36) never fails with GLIBC_2.38 on arm64
    const dockerfile = fs.readFileSync(path.join(REPO_ROOT, 'Dockerfile'), 'utf8');
    expect(dockerfile).toContain('x86_64-unknown-linux-musl');
    expect(dockerfile).toContain('aarch64-unknown-linux-musl');
    expect(dockerfile).not.toContain('aarch64-unknown-linux-gnu');
  });
});
