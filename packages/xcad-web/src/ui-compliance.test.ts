import fs from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

const webRoot = path.resolve(import.meta.dirname, '..');
const srcRoot = path.join(webRoot, 'src');

function collectSourceFiles(dir: string): string[] {
  const results: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      results.push(...collectSourceFiles(full));
    } else if (/\.(vue|css|ts)$/.test(entry.name) && !entry.name.endsWith('.test.ts')) {
      results.push(full);
    }
  }
  return results;
}

describe('@xcad/web ui_design_rules.md static compliance', () => {
  it('locks @remixicon/vue to exact Apache-2.0 version 4.8.0 (no ^ or ~)', () => {
    const pkg = JSON.parse(fs.readFileSync(path.join(webRoot, 'package.json'), 'utf8')) as {
      dependencies?: Record<string, string>;
    };
    expect(pkg.dependencies?.['@remixicon/vue']).toBe('4.8.0');
  });

  it('forbids hardcoded hex/rgb/rgba, bold/600/700/<strong>, gradients, and raw font names outside foundation.css', () => {
    const files = collectSourceFiles(srcRoot);
    const nonFoundationFiles = files.filter(
      (f) => path.normalize(f) !== path.normalize(path.join(srcRoot, 'styles', 'foundation.css')),
    );
    expect(nonFoundationFiles.length).toBeGreaterThan(0);

    const forbiddenPatterns: Array<{ name: string; regex: RegExp }> = [
      { name: 'hex color literal', regex: /#[0-9a-fA-F]{3,8}\b/ },
      { name: 'rgb() / rgba() literal', regex: /\brgba?\s*\(/i },
      { name: 'hsl() / hsla() literal', regex: /\bhsla?\s*\(/i },
      { name: 'bold/600/700 font-weight', regex: /font-weight\s*:\s*(600|700|800|900|bold|bolder)\b/i },
      { name: '<strong> or <b> tag', regex: /<\s*(strong|b)\b/i },
      { name: 'CSS gradient', regex: /\b(linear|radial|conic)-gradient\s*\(/i },
      { name: 'raw pixel border-radius', regex: /border-radius\s*:\s*\d+(?:\.\d+)?(?:px|rem|em|%)/i },
      {
        name: 'raw font-family name',
        regex: /\b(Inter|Arial|Helvetica|system-ui|SFMono|JetBrains|PingFang|Microsoft YaHei|sans-serif|monospace)\b/,
      },
    ];

    const violations: string[] = [];
    for (const file of nonFoundationFiles) {
      const content = fs.readFileSync(file, 'utf8');
      const rel = path.relative(webRoot, file).replace(/\\/g, '/');
      for (const rule of forbiddenPatterns) {
        const match = content.match(rule.regex);
        if (match) {
          violations.push(`${rel}: forbidden ${rule.name} ("${match[0]}")`);
        }
      }
    }

    expect(violations).toEqual([]);
  });
});
