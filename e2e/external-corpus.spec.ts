import fs from 'node:fs';
import path from 'node:path';
import { expect, test } from '@playwright/test';

const externalDir = process.env.XCAD_EXTERNAL_SAMPLES_DIR?.trim() ?? '';

test.describe('External CAD sample corpus', () => {
  test('renders every external sample drawing without crashing', async ({ page }) => {
    expect(externalDir.length).toBeGreaterThan(0);
    const files = fs
      .readdirSync(externalDir)
      .filter((name) => /\.(dwg|dxf)$/i.test(name))
      .map((name) => path.join(externalDir, name));

    expect(files.length).toBeGreaterThan(0);
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/');
    for (const filePath of files) {
      await page.getByTestId('file-input').setInputFiles(filePath);
      await expect(page.getByTestId('layout-switcher')).toBeVisible({ timeout: 30_000 });
      await expect(page.getByTestId('error-banner')).toHaveCount(0);
    }
    expect(pageErrors).toEqual([]);
  });
});
