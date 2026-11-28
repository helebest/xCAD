import fs from 'node:fs';

/**
 * Cleans up the E2E temporary `XCAD_DATA_DIR` after Playwright stops `webServer`,
 * preventing leaked `xcad-e2e-data-*` folders in `%TEMP%` on Windows when `taskkill`
 * terminates the server launcher before its signal handler runs.
 */
export default async function globalTeardown(): Promise<void> {
  const dir = process.env.XCAD_E2E_TEMP_DIR;
  if (!dir || !fs.existsSync(dir)) return;

  for (let attempt = 0; attempt < 10; attempt += 1) {
    try {
      fs.rmSync(dir, { recursive: true, force: true });
      return;
    } catch {
      await new Promise((r) => setTimeout(r, 150));
    }
  }
}
