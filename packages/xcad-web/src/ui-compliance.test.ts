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

  it('defines eye-care gray theme in foundation.css with color-scheme: dark and #252a32 canvas backdrop', () => {
    const foundationCss = fs.readFileSync(path.join(srcRoot, 'styles', 'foundation.css'), 'utf8');
    expect(foundationCss).toMatch(/:root\[data-theme='gray'\]/);
    expect(foundationCss).toMatch(/#252a32/i);
    expect(foundationCss).not.toMatch(/color-scheme\s*:\s*gray/i);
    // Guard against meta[content='dark'] overriding data-theme='gray'.
    expect(foundationCss).toMatch(/:not\(\[data-theme='gray'\]\)/);

    const indexHtml = fs.readFileSync(path.join(webRoot, 'index.html'), 'utf8');
    expect(indexHtml).toContain("savedScheme === 'gray'");
    expect(indexHtml).not.toMatch(/setAttribute\(['"]content['"]\s*,\s*['"]gray['"]\)/);
  });

  it('forbids transitions/animations >= 300ms (ms or s, including foundation.css) and uppercase text-transform across UI files', () => {
    const files = collectSourceFiles(srcRoot);
    const violations: string[] = [];

    const timingDeclRegex =
      /(?:transition(?:-duration)?|animation(?:-duration)?|--transition-[a-z0-9-]+)\s*:\s*([^;}{]+)/gi;
    const durationTokenRegex = /(\d+(?:\.\d+)?)(ms|s)\b/gi;

    for (const file of files) {
      const content = fs.readFileSync(file, 'utf8');
      const rel = path.relative(webRoot, file).replace(/\\/g, '/');
      if (
        path.normalize(file) !== path.normalize(path.join(srcRoot, 'styles', 'foundation.css')) &&
        /text-transform\s*:\s*uppercase/i.test(content)
      ) {
        violations.push(`${rel}: forbidden uppercase text-transform`);
      }

      for (const declMatch of content.matchAll(timingDeclRegex)) {
        const value = declMatch[1] ?? '';
        for (const durMatch of value.matchAll(durationTokenRegex)) {
          const rawNum = Number(durMatch[1]);
          const unit = (durMatch[2] ?? '').toLowerCase();
          const ms = unit === 's' ? rawNum * 1000 : rawNum;
          if (Number.isFinite(ms) && ms >= 300) {
            violations.push(`${rel}: transition/animation duration >= 300ms ("${durMatch[0]}")`);
          }
        }
      }
    }
    expect(violations).toEqual([]);
  });

  it('decouples :focus-visible keyboard outlines from 1px precision amber text-input focus borders (F5)', () => {
    const foundationCss = fs.readFileSync(path.join(srcRoot, 'styles', 'foundation.css'), 'utf8');
    expect(foundationCss).toMatch(
      /:where\(button,\s*a,\s*summary,\s*\[tabindex\]\):focus-visible\s*\{[^}]*outline:\s*2px solid var\(--color-focus-accent-border\)/,
    );
    expect(foundationCss).toMatch(
      /:where\(\s*input:not\(\[type='checkbox'\]\):not\(\[type='radio'\]\):not\(\[type='range'\]\):not\(\[type='file'\]\),\s*textarea,\s*select\s*\):focus-visible\s*\{[^}]*outline:\s*none;[^}]*border-color:\s*var\(--color-focus-accent-border\)/,
    );
    expect(foundationCss).not.toMatch(
      /:where\(button,\s*input,\s*select,\s*textarea,\s*a,\s*summary,\s*\[tabindex\]\):focus-visible/,
    );

    const inputVue = fs.readFileSync(
      path.join(srcRoot, 'components', 'ui', 'input', 'Input.vue'),
      'utf8',
    );
    expect(inputVue).toContain('focus:outline-none');
    expect(inputVue).toContain('focus:border-focus-accent-border');
  });
});
