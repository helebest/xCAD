import os from 'node:os';
import path from 'node:path';
import { defineConfig } from '@playwright/test';

const API_PORT = Number(process.env.XCAD_E2E_API_PORT ?? 18090);
const WEB_PORT = Number(process.env.XCAD_E2E_WEB_PORT ?? 14173);
const API_ORIGIN = `http://127.0.0.1:${API_PORT}`;
const WEB_ORIGIN = `http://127.0.0.1:${WEB_PORT}`;

const e2eTempDir =
  process.env.XCAD_E2E_TEMP_DIR ?? path.join(os.tmpdir(), `xcad-e2e-data-${process.pid}`);
process.env.XCAD_E2E_TEMP_DIR = e2eTempDir;

const hasExternalCorpus = Boolean(
  process.env.XCAD_EXTERNAL_SAMPLES_DIR && process.env.XCAD_EXTERNAL_SAMPLES_DIR.trim().length > 0,
);
const hasGoldenBaseline = Boolean(
  process.env.XCAD_GOLDEN_BASELINE_DIR && process.env.XCAD_GOLDEN_BASELINE_DIR.trim().length > 0,
);

const ignoredSpecs: string[] = ['**/*.test.ts'];
if (!hasExternalCorpus) {
  ignoredSpecs.push('**/external-corpus.spec.ts');
}
if (!hasGoldenBaseline) {
  ignoredSpecs.push('**/dwg-golden-parity.spec.ts');
}

export default defineConfig({
  testDir: './e2e',
  testIgnore: ignoredSpecs,
  globalTeardown: './e2e/global-teardown.ts',
  fullyParallel: false,
  forbidOnly: Boolean(process.env.CI),
  retries: 0,
  workers: 1,
  timeout: 60_000,
  expect: {
    timeout: 15_000,
  },
  reporter: [['list']],
  use: {
    baseURL: WEB_ORIGIN,
    viewport: { width: 1280, height: 800 },
    deviceScaleFactor: 1,
    trace: 'retain-on-failure',
    screenshot: 'only-on-failure',
    launchOptions: {
      args: [
        '--enable-unsafe-swiftshader',
        '--use-gl=angle',
        '--use-angle=swiftshader-webgl',
        '--enable-webgl',
        '--ignore-gpu-blocklist',
      ],
    },
  },
  projects: [
    {
      name: 'chromium',
      use: { browserName: 'chromium' },
    },
  ],
  webServer: [
    {
      command: 'node e2e/server-launcher.mjs',
      url: `${API_ORIGIN}/api/v1/health`,
      reuseExistingServer: false,
      timeout: 120_000,
      env: {
        ...process.env,
        XCAD_ADDR: `127.0.0.1:${API_PORT}`,
        XCAD_DATA_DIR: e2eTempDir,
      },
    },
    {
      command: `pnpm --filter @xcad/web exec vite preview --host 127.0.0.1 --port ${WEB_PORT} --strictPort`,
      url: WEB_ORIGIN,
      reuseExistingServer: false,
      timeout: 60_000,
      env: {
        ...process.env,
        XCAD_API_ORIGIN: API_ORIGIN,
        XCAD_PREVIEW_PORT: String(WEB_PORT),
      },
    },
  ],
});
