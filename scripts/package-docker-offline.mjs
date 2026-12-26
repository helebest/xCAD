#!/usr/bin/env node
/**
 * Air-gapped / offline Docker deployment bundle packager for xCAD.
 *
 * Usage:
 *   node scripts/package-docker-offline.mjs [--arch amd64|arm64|all] [--require-tag] [--out-dir dist-release]
 */
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pipeline } from 'node:stream/promises';
import { pathToFileURL } from 'node:url';
import zlib from 'node:zlib';
import { detectGitContext, verifyVersionParity } from './bump-version.mjs';
import { generateThirdPartyComplianceArtifacts } from './generate-third-party-notices.mjs';
import { createTarGzArchive, normalizeLfText, updateSha256Sums } from './package-release.mjs';

const VALID_ARCHES = new Set(['amd64', 'arm64']);

export function resolveDefaultArch(nodeArch = process.arch) {
  if (nodeArch === 'arm64') return 'arm64';
  return 'amd64';
}

export function formatDockerImageTag(version, arch) {
  if (!VALID_ARCHES.has(arch)) {
    throw new Error(`Unsupported Docker architecture: "${arch}" (expected amd64 or arm64)`);
  }
  const safeVersion = String(version).replace(/\+/g, '_');
  return `xcad:v${safeVersion}-${arch}`;
}

export function stripComposeBuildBlock(composeText) {
  const lines = normalizeLfText(composeText).split('\n');
  const out = [];
  let skippingIndent = null;

  for (const line of lines) {
    if (skippingIndent !== null) {
      if (line.trim() === '') {
        continue;
      }
      const indent = line.length - line.trimStart().length;
      if (indent > skippingIndent) {
        continue;
      }
      skippingIndent = null;
    }

    const m = line.match(/^(\s*)build\s*:/);
    if (m) {
      skippingIndent = m[1].length;
      continue;
    }
    out.push(line);
  }

  return `${out.join('\n').replace(/\n+$/, '')}\n`;
}

export function rewriteEnvImageTag(envText, imageTag) {
  const normalized = normalizeLfText(envText);
  if (/^#?\s*XCAD_IMAGE=.*$/m.test(normalized)) {
    return normalized.replace(/^#?\s*XCAD_IMAGE=.*$/m, `XCAD_IMAGE=${imageTag}`);
  }
  const suffix = normalized.endsWith('\n') ? '' : '\n';
  return `${normalized}${suffix}XCAD_IMAGE=${imageTag}\n`;
}

export async function gzipFileStream(srcPath, dstPath) {
  fs.mkdirSync(path.dirname(dstPath), { recursive: true });
  await pipeline(
    fs.createReadStream(srcPath),
    zlib.createGzip({ level: 9 }),
    fs.createWriteStream(dstPath),
  );
}

export function stageDockerOfflineBundle({
  repoRoot,
  version,
  arch,
  gitSha = 'unknown',
  gitTag = null,
  imageTarGzPath,
  noticesPath = null,
  sbomPath = null,
  outStageDir,
}) {
  if (!VALID_ARCHES.has(arch)) {
    throw new Error(`Unsupported Docker architecture: "${arch}" (expected amd64 or arm64)`);
  }

  if (fs.existsSync(outStageDir)) {
    fs.rmSync(outStageDir, { recursive: true, force: true });
  }
  fs.mkdirSync(outStageDir, { recursive: true });

  const imageTag = formatDockerImageTag(version, arch);
  const imageFileName = `xcad-v${version}-${arch}.tar.gz`;

  // 1. Exported image archive
  const imagesDir = path.join(outStageDir, 'images');
  fs.mkdirSync(imagesDir, { recursive: true });
  fs.copyFileSync(imageTarGzPath, path.join(imagesDir, imageFileName));

  // 2. docker-compose.yml (strip build: for air-gapped offline hosts) & .env.example (pin image tag)
  const composeRaw = fs.readFileSync(path.join(repoRoot, 'docker-compose.yml'), 'utf8');
  fs.writeFileSync(
    path.join(outStageDir, 'docker-compose.yml'),
    stripComposeBuildBlock(composeRaw),
    'utf8',
  );

  const envRaw = fs.readFileSync(path.join(repoRoot, '.env.example'), 'utf8');
  fs.writeFileSync(
    path.join(outStageDir, '.env.example'),
    rewriteEnvImageTag(envRaw, imageTag),
    'utf8',
  );

  // 3. Optional external Nginx HTTPS template
  const configDir = path.join(outStageDir, 'config');
  fs.mkdirSync(configDir, { recursive: true });
  const nginxRaw = fs.readFileSync(
    path.join(repoRoot, 'deploy', 'nginx', 'nginx-https.conf.example'),
    'utf8',
  );
  fs.writeFileSync(
    path.join(configDir, 'nginx-https.conf.example'),
    normalizeLfText(nginxRaw),
    'utf8',
  );

  // 4. One-click deploy scripts (Linux LF + Windows PowerShell)
  const deployShRaw = fs.readFileSync(path.join(repoRoot, 'deploy', 'docker', 'deploy.sh'), 'utf8');
  const deployShDst = path.join(outStageDir, 'deploy.sh');
  fs.writeFileSync(deployShDst, normalizeLfText(deployShRaw), 'utf8');
  if (process.platform !== 'win32') {
    fs.chmodSync(deployShDst, 0o755);
  }
  fs.copyFileSync(
    path.join(repoRoot, 'deploy', 'docker', 'deploy.ps1'),
    path.join(outStageDir, 'deploy.ps1'),
  );

  // 5. License, third-party notices, SBOM, README-DEPLOY.md, and BUILD_INFO.json
  const licenseRaw = fs.readFileSync(path.join(repoRoot, 'LICENSE'), 'utf8');
  fs.writeFileSync(path.join(outStageDir, 'LICENSE'), normalizeLfText(licenseRaw), 'utf8');

  const resolvedNotices =
    noticesPath ??
    (fs.existsSync(path.join(repoRoot, 'THIRD_PARTY_NOTICES.txt'))
      ? path.join(repoRoot, 'THIRD_PARTY_NOTICES.txt')
      : null);
  if (resolvedNotices && fs.existsSync(resolvedNotices)) {
    const noticesRaw = fs.readFileSync(resolvedNotices, 'utf8');
    fs.writeFileSync(
      path.join(outStageDir, 'THIRD_PARTY_NOTICES.txt'),
      normalizeLfText(noticesRaw),
      'utf8',
    );
  }

  const resolvedSbom =
    sbomPath ??
    (fs.existsSync(path.join(repoRoot, 'SBOM.cdx.json'))
      ? path.join(repoRoot, 'SBOM.cdx.json')
      : null);
  if (resolvedSbom && fs.existsSync(resolvedSbom)) {
    const sbomRaw = fs.readFileSync(resolvedSbom, 'utf8');
    fs.writeFileSync(
      path.join(outStageDir, 'SBOM.cdx.json'),
      normalizeLfText(sbomRaw),
      'utf8',
    );
  }

  const readmeRaw = fs.readFileSync(path.join(repoRoot, 'deploy', 'README-DEPLOY.md'), 'utf8');
  fs.writeFileSync(
    path.join(outStageDir, 'README-DEPLOY.md'),
    normalizeLfText(readmeRaw),
    'utf8',
  );

  const buildInfo = {
    name: 'xcad-docker-offline',
    version,
    gitSha,
    gitTag,
    arch,
    platform: `linux/${arch}`,
    imageTag,
    imageFile: `images/${imageFileName}`,
    builtAt: new Date().toISOString(),
  };
  fs.writeFileSync(
    path.join(outStageDir, 'BUILD_INFO.json'),
    `${JSON.stringify(buildInfo, null, 2)}\n`,
    'utf8',
  );

  return {
    stageDir: outStageDir,
    imageTag,
    imageFileName,
    buildInfo,
  };
}

function parseCliArgs(argv) {
  let archArg = resolveDefaultArch();
  let requireTag = false;
  let outDir = 'dist-release';

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--arch' && argv[i + 1]) {
      archArg = argv[i + 1];
      i += 1;
    } else if (arg.startsWith('--arch=')) {
      archArg = arg.slice('--arch='.length);
    } else if (arg === '--require-tag') {
      requireTag = true;
    } else if (arg === '--out-dir' && argv[i + 1]) {
      outDir = argv[i + 1];
      i += 1;
    } else if (arg.startsWith('--out-dir=')) {
      outDir = arg.slice('--out-dir='.length);
    } else if (arg === '--help' || arg === '-h') {
      console.log(
        'Usage: node scripts/package-docker-offline.mjs [--arch amd64|arm64|all] [--require-tag] [--out-dir dist-release]',
      );
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }

  return { archArg, requireTag, outDir };
}

async function main() {
  const repoRoot = path.resolve(import.meta.dirname, '..');
  const opts = parseCliArgs(process.argv.slice(2));

  const gitCtx = detectGitContext(repoRoot);
  const parity = verifyVersionParity(repoRoot, {
    gitTag: gitCtx.gitTag,
    isDirty: gitCtx.isDirty,
    requireTag: opts.requireTag,
  });
  if (!parity.ok) {
    console.error('[package-docker-offline] Version parity check FAILED:');
    for (const err of parity.errors) console.error(`  - ${err}`);
    process.exit(1);
  }
  const version = parity.version;

  let arches;
  if (opts.archArg === 'all') {
    arches = ['amd64', 'arm64'];
  } else if (VALID_ARCHES.has(opts.archArg)) {
    arches = [opts.archArg];
  } else {
    throw new Error(`Invalid --arch value: "${opts.archArg}"`);
  }

  const outDir = path.resolve(repoRoot, opts.outDir);
  fs.mkdirSync(outDir, { recursive: true });
  const tempWorkDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-docker-offline-'));
  const producedArchives = [];

  try {
    console.log(
      '[package-docker-offline] Generating THIRD_PARTY_NOTICES.txt and CycloneDX 1.5 SBOM.cdx.json...',
    );
    const compliance = generateThirdPartyComplianceArtifacts({
      repoRoot,
      outDir: path.join(tempWorkDir, 'legal'),
    });

    for (const arch of arches) {
      const imageTag = formatDockerImageTag(version, arch);
      const rawImageTar = path.join(tempWorkDir, `xcad-v${version}-${arch}.tar`);
      const imageTarGz = path.join(tempWorkDir, `xcad-v${version}-${arch}.tar.gz`);

      console.log(`[package-docker-offline] Building ${imageTag} (linux/${arch})...`);
      execFileSync(
        'docker',
        [
          'buildx',
          'build',
          '--platform',
          `linux/${arch}`,
          '--build-arg',
          `XCAD_GIT_SHA=${gitCtx.gitSha}`,
          '-t',
          imageTag,
          '--output',
          `type=docker,dest=${rawImageTar}`,
          '.',
        ],
        { cwd: repoRoot, stdio: 'inherit' },
      );

      console.log(`[package-docker-offline] Compressing ${path.basename(imageTarGz)}...`);
      await gzipFileStream(rawImageTar, imageTarGz);
      fs.rmSync(rawImageTar, { force: true });

      const bundleName = `xcad-docker-v${version}-${arch}`;
      const stageDir = path.join(tempWorkDir, 'stage', bundleName);
      stageDockerOfflineBundle({
        repoRoot,
        version,
        arch,
        gitSha: gitCtx.gitSha,
        gitTag: gitCtx.gitTag,
        imageTarGzPath: imageTarGz,
        noticesPath: compliance.noticesPath,
        sbomPath: compliance.sbomPath,
        outStageDir: stageDir,
      });

      const archivePath = path.join(outDir, `${bundleName}.tar.gz`);
      await createTarGzArchive(stageDir, archivePath, {
        rootDirName: bundleName,
        executableMatcher: (relPosix) => relPosix === 'deploy.sh',
      });
      producedArchives.push(archivePath);
      console.log(`[package-docker-offline] Wrote ${archivePath}`);
    }

    const sumsPath = updateSha256Sums(outDir, producedArchives);
    console.log(`[package-docker-offline] Updated ${sumsPath}`);
  } finally {
    fs.rmSync(tempWorkDir, { recursive: true, force: true });
  }
}

const isDirectRun =
  process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url;

if (isDirectRun) {
  main().catch((err) => {
    console.error(
      `[package-docker-offline] ERROR: ${err instanceof Error ? err.message : String(err)}`,
    );
    process.exit(1);
  });
}
