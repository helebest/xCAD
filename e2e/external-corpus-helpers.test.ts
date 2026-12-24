import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';

const helpers = (await import(
  new URL('./external-corpus-helpers.ts', import.meta.url).href
)) as typeof import('./external-corpus-helpers');

test('validateOpenApiLayoutsResponse passes valid HTTP 200 camelCase response with matching counts and bounded bbox', () => {
  const uploadLayouts = [
    { layoutId: 'lay-model', layoutIndex: 0, name: 'Model', isPaper: false, primCount: 420 },
    { layoutId: 'lay-paper', layoutIndex: 1, name: 'Layout1', isPaper: true, primCount: 0 },
  ];

  const apiBody = {
    docId: 'doc-1',
    revId: 'rev-1',
    revNo: 1,
    layouts: [
      {
        layoutId: 'lay-model',
        layoutIndex: 0,
        name: 'Model',
        isPaper: false,
        primCount: 420,
        conversionState: 'ready',
        xcfUrl: '/api/v1/drawings/doc-1/layouts/lay-model/xcf',
        originWcs: [500_000, -250_000],
        bboxWcs: [-5_000_000, -2_000_000, 5_000_000, 2_000_000],
        insunits: 4,
      },
      {
        layoutId: 'lay-paper',
        layoutIndex: 1,
        name: 'Layout1',
        isPaper: true,
        primCount: 0,
        conversionState: 'ready',
        xcfUrl: '/api/v1/drawings/doc-1/layouts/lay-paper/xcf',
        originWcs: null,
        bboxWcs: null,
        insunits: 4,
      },
    ],
  };

  const result = helpers.validateOpenApiLayoutsResponse(200, apiBody, uploadLayouts);
  assert.equal(result.ok, true);
  assert.deepEqual(result.failures, []);
  assert.equal(result.layouts.length, 2);
  assert.deepEqual(result.layouts[0]?.originWcs, [500_000, -250_000]);
  assert.deepEqual(result.layouts[0]?.bboxWcs, [-5_000_000, -2_000_000, 5_000_000, 2_000_000]);
  assert.equal(result.layouts[1]?.bboxWcs, null);
});

test('validateOpenApiLayoutsResponse accepts snake_case OpenAPI layout fields', () => {
  const uploadLayouts = [
    { layoutId: 'lay-1', layoutIndex: 0, name: 'Model', isPaper: false, primCount: 15 },
  ];

  const apiBody = {
    doc_id: 'doc-2',
    layouts: [
      {
        layout_id: 'lay-1',
        layout_index: 0,
        name: 'Model',
        is_paper: false,
        prim_count: 15,
        conversion_state: 'ready',
        origin_wcs: [0, 0],
        bbox_wcs: [0, 0, 1000, 500],
      },
    ],
  };

  const result = helpers.validateOpenApiLayoutsResponse(200, apiBody, uploadLayouts);
  assert.equal(result.ok, true);
  assert.deepEqual(result.failures, []);
  assert.deepEqual(result.layouts[0]?.bboxWcs, [0, 0, 1000, 500]);
});

test('validateOpenApiLayoutsResponse fails on non-200 HTTP status', () => {
  const result = helpers.validateOpenApiLayoutsResponse(503, null, [
    { layoutId: 'lay-1', layoutIndex: 0, name: 'Model', isPaper: false, primCount: 10 },
  ]);
  assert.equal(result.ok, false);
  assert.ok(result.failures.some((msg) => msg.includes('503')));
});

test('validateOpenApiLayoutsResponse fails on layout count or primCount mismatch', () => {
  const uploadLayouts = [
    { layoutId: 'lay-1', layoutIndex: 0, name: 'Model', isPaper: false, primCount: 100 },
    { layoutId: 'lay-2', layoutIndex: 1, name: 'Layout1', isPaper: true, primCount: 25 },
  ];

  const apiBody = {
    docId: 'doc-3',
    layouts: [
      {
        layoutId: 'lay-1',
        layoutIndex: 0,
        name: 'Model',
        isPaper: false,
        primCount: 99,
        conversionState: 'ready',
        originWcs: [0, 0],
        bboxWcs: [0, 0, 100, 100],
      },
    ],
  };

  const result = helpers.validateOpenApiLayoutsResponse(200, apiBody, uploadLayouts);
  assert.equal(result.ok, false);
  assert.ok(result.failures.some((msg) => /count mismatch/i.test(msg)));
  assert.ok(result.failures.some((msg) => /primCount mismatch|prim_count mismatch/i.test(msg)));
});

test('validateOpenApiLayoutsResponse fails on non-finite, inverted, or runaway bbox_wcs and bad origin_wcs', () => {
  const uploadLayouts = [
    { layoutId: 'lay-nan', layoutIndex: 0, name: 'BadOrigin', isPaper: false, primCount: 5 },
    { layoutId: 'lay-inv', layoutIndex: 1, name: 'InvertedBbox', isPaper: true, primCount: 5 },
    { layoutId: 'lay-big', layoutIndex: 2, name: 'RunawaySpan', isPaper: true, primCount: 5 },
  ];

  const apiBody = {
    docId: 'doc-4',
    layouts: [
      {
        layoutId: 'lay-nan',
        layoutIndex: 0,
        name: 'BadOrigin',
        isPaper: false,
        primCount: 5,
        conversionState: 'ready',
        originWcs: [Number.NaN, 0],
        bboxWcs: [0, 0, 10, 10],
      },
      {
        layoutId: 'lay-inv',
        layoutIndex: 1,
        name: 'InvertedBbox',
        isPaper: true,
        primCount: 5,
        conversionState: 'ready',
        originWcs: [0, 0],
        bboxWcs: [100, 50, 20, 10],
      },
      {
        layoutId: 'lay-big',
        layoutIndex: 2,
        name: 'RunawaySpan',
        isPaper: true,
        primCount: 5,
        conversionState: 'ready',
        originWcs: [0, 0],
        bboxWcs: [0, 0, 1.5e9, 100],
      },
    ],
  };

  const result = helpers.validateOpenApiLayoutsResponse(200, apiBody, uploadLayouts);
  assert.equal(result.ok, false);
  assert.ok(result.failures.some((msg) => msg.includes('BadOrigin') && /origin/i.test(msg)));
  assert.ok(result.failures.some((msg) => msg.includes('InvertedBbox') && /bbox/i.test(msg)));
  assert.ok(result.failures.some((msg) => msg.includes('RunawaySpan') && /span/i.test(msg)));
});

test('filterDiscoveredCorpusFiles returns all files on empty filter and matches case-insensitively on normalized relative path', () => {
  const rootDir = path.join('corpus-root', 'drawings');
  const files = [
    path.join(rootDir, 'group-a', 'PlanAlpha.dwg'),
    path.join(rootDir, 'group-b', 'SectionBeta.dxf'),
    path.join(rootDir, 'group-b', 'nested', 'DetailGamma.DWG'),
  ];

  assert.deepEqual(helpers.filterDiscoveredCorpusFiles(files, rootDir, ''), files);
  assert.deepEqual(helpers.filterDiscoveredCorpusFiles(files, rootDir, '   '), files);
  assert.deepEqual(helpers.filterDiscoveredCorpusFiles(files, rootDir, 'group-b/NESTED'), [
    files[2],
  ]);
  assert.deepEqual(helpers.filterDiscoveredCorpusFiles(files, rootDir, 'GROUP-B\\section'), [
    files[1],
  ]);
  assert.deepEqual(helpers.filterDiscoveredCorpusFiles(files, rootDir, 'nonexistent'), []);
});

test('loadCorpusExpectations returns null when sidecar file is absent and parses JSON when present', () => {
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-corpus-exp-'));
  try {
    assert.equal(helpers.loadCorpusExpectations(tempDir), null);

    const sidecarPath = path.join(tempDir, 'corpus-expectations.json');
    fs.writeFileSync(
      sidecarPath,
      JSON.stringify({
        byRelativePath: {
          'group-a/plan-alpha.dwg': {
            expectedLayoutCount: 2,
            requiredLayouts: ['Model', 'Sheet1'],
            minPrimCount: 50,
            maxBboxWidth: 50000,
            maxBboxHeight: 30000,
          },
        },
      }),
      'utf8',
    );

    const loaded = helpers.loadCorpusExpectations(tempDir);
    assert.ok(loaded !== null);
    assert.equal(loaded.byRelativePath?.['group-a/plan-alpha.dwg']?.expectedLayoutCount, 2);
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
});

test('evaluateCorpusExpectations is a no-op when manifest is null or unmatched, and checks relativePath and sha256 rules', () => {
  const sha = 'a'.repeat(64);
  const layouts = [
    { name: 'Model', isPaper: false, primCount: 120, bboxWcs: [0, 0, 1000, 500] as [number, number, number, number] },
    { name: 'Sheet1', isPaper: true, primCount: 30, bboxWcs: [0, 0, 841, 594] as [number, number, number, number] },
  ];

  assert.deepEqual(
    helpers.evaluateCorpusExpectations(null, {
      relativePath: 'group-a/plan-alpha.dwg',
      sha256: sha,
      layouts,
    }),
    [],
  );

  const manifest = {
    entries: [
      {
        relativePath: 'group-a/plan-alpha.dwg',
        expectedLayoutCount: 2,
        requiredLayouts: ['Model', 'Sheet1'],
        minPrimCount: 150,
        maxBboxWidth: 2000,
        maxBboxHeight: 1000,
      },
      {
        sha256: sha.toUpperCase(),
        minPrimCount: 100,
      },
    ],
  };

  assert.deepEqual(
    helpers.evaluateCorpusExpectations(manifest, {
      relativePath: 'group-a\\plan-alpha.dwg',
      sha256: sha,
      layouts,
    }),
    [],
  );

  assert.deepEqual(
    helpers.evaluateCorpusExpectations(manifest, {
      relativePath: 'group-z/unmatched.dwg',
      sha256: 'b'.repeat(64),
      layouts,
    }),
    [],
  );
});

test('evaluateCorpusExpectations reports clear failures for every violated expectation field', () => {
  const sha = '0123456789abcdef'.repeat(4);
  const manifest = {
    'group-a/failing.dwg': {
      expectedLayoutCount: 3,
      requiredLayouts: ['Model', 'Sheet2'],
      minPrimCount: 500,
    },
    [sha]: {
      maxBboxWidth: 1000,
      maxBboxHeight: 800,
    },
  };

  const failures = helpers.evaluateCorpusExpectations(manifest, {
    relativePath: 'group-a/failing.dwg',
    sha256: sha,
    layouts: [
      {
        name: 'Model',
        isPaper: false,
        primCount: 100,
        bboxWcs: [0, 0, 2500, 1200],
      },
    ],
  });

  assert.ok(failures.some((m) => m.includes('expectedLayoutCount')));
  assert.ok(failures.some((m) => m.includes('Sheet2')));
  assert.ok(failures.some((m) => m.includes('minPrimCount')));
  assert.ok(failures.some((m) => m.includes('maxBboxWidth')));
  assert.ok(failures.some((m) => m.includes('maxBboxHeight')));
});

test('evaluateCorpusExpectations fails when bbox bounds are required but no layout reported bboxWcs', () => {
  const failures = helpers.evaluateCorpusExpectations(
    { 'group-a/no-bbox.dwg': { maxBboxWidth: 500, maxBboxHeight: 500 } },
    {
      relativePath: 'group-a/no-bbox.dwg',
      layouts: [{ name: 'Model', isPaper: false, primCount: 10, bboxWcs: null }],
    },
  );
  assert.ok(failures.some((m) => m.includes('maxBboxWidth') && m.includes('no layout reported bboxWcs')));
  assert.ok(failures.some((m) => m.includes('maxBboxHeight') && m.includes('no layout reported bboxWcs')));
});

test('loadCorpusExpectations throws a descriptive error on invalid JSON', () => {
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-corpus-bad-'));
  try {
    fs.writeFileSync(path.join(tempDir, 'corpus-expectations.json'), '{not valid json', 'utf8');
    assert.throws(() => helpers.loadCorpusExpectations(tempDir), /corpus-expectations\.json/i);
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
});

test('attachOpenApiLayoutExtents merges bboxWcs and originWcs onto upload layout reports', () => {
  const uploadLayouts = [
    { layoutId: 'id-m', layoutIndex: 0, name: 'Model', isPaper: false, primCount: 20, xcfRawLen: 100, xcfStoredLen: 80 },
    { layoutId: 'id-p1', layoutIndex: 1, name: 'Layout1', isPaper: true, primCount: 12, xcfRawLen: 60, xcfStoredLen: 50 },
    { layoutId: 'id-p2', layoutIndex: 2, name: 'Layout2', isPaper: true, primCount: 8, xcfRawLen: 40, xcfStoredLen: 35 },
  ];

  const validation = helpers.validateOpenApiLayoutsResponse(
    200,
    {
      docId: 'doc-9',
      layouts: [
        {
          layoutId: 'id-m',
          layoutIndex: 0,
          name: 'Model',
          isPaper: false,
          primCount: 20,
          conversionState: 'ready',
          originWcs: [10, 20],
          bboxWcs: [0, 0, 100, 50],
        },
        {
          layoutId: 'id-p1',
          layoutIndex: 1,
          name: 'Layout1',
          isPaper: true,
          primCount: 12,
          conversionState: 'ready',
          originWcs: [0, 0],
          bboxWcs: [0, 0, 420, 297],
        },
        {
          layoutId: 'id-p2',
          layoutIndex: 2,
          name: 'Layout2',
          isPaper: true,
          primCount: 8,
          conversionState: 'ready',
          originWcs: [0, 0],
          bboxWcs: [0, 0, 297, 210],
        },
      ],
    },
    uploadLayouts,
  );

  const merged = helpers.attachOpenApiLayoutExtents(uploadLayouts, validation.layouts);
  assert.equal(merged.length, 3);
  assert.deepEqual(merged[0]?.originWcs, [10, 20]);
  assert.deepEqual(merged[0]?.bboxWcs, [0, 0, 100, 50]);
  assert.deepEqual(merged[2]?.bboxWcs, [0, 0, 297, 210]);
});

test('validateOpenApiLayoutsResponse allows building upload placeholder primCount=0 once OpenAPI layout is ready, and fails if any OpenAPI layout is not ready', () => {
  const uploadLayouts = [
    {
      layoutId: 'lay-m',
      layoutIndex: 0,
      name: 'Model',
      isPaper: false,
      primCount: 250,
      conversionState: 'ready',
    },
    {
      layoutId: 'lay-p1',
      layoutIndex: 1,
      name: 'Layout1',
      isPaper: true,
      primCount: 0,
      conversionState: 'building',
    },
  ];

  const settledBody = {
    docId: 'doc-async-1',
    layouts: [
      {
        layoutId: 'lay-m',
        layoutIndex: 0,
        name: 'Model',
        isPaper: false,
        primCount: 250,
        conversionState: 'ready',
        originWcs: [0, 0],
        bboxWcs: [0, 0, 1000, 500],
      },
      {
        layoutId: 'lay-p1',
        layoutIndex: 1,
        name: 'Layout1',
        isPaper: true,
        primCount: 180,
        conversionState: 'ready',
        originWcs: [0, 0],
        bboxWcs: [0, 0, 841, 594],
      },
    ],
  };

  const okRes = helpers.validateOpenApiLayoutsResponse(200, settledBody, uploadLayouts);
  assert.equal(okRes.ok, true);
  assert.deepEqual(okRes.failures, []);

  const merged = helpers.attachOpenApiLayoutExtents(uploadLayouts, okRes.layouts);
  assert.equal(merged[1]?.primCount, 180);
  assert.equal(merged[1]?.conversionState, 'ready');
  assert.deepEqual(merged[1]?.bboxWcs, [0, 0, 841, 594]);

  const stillBuildingBody = {
    docId: 'doc-async-1',
    layouts: [
      settledBody.layouts[0]!,
      {
        ...settledBody.layouts[1]!,
        primCount: 0,
        conversionState: 'building',
        originWcs: null,
        bboxWcs: null,
      },
    ],
  };
  assert.equal(helpers.hasBuildingOpenApiLayouts(stillBuildingBody), true);
  assert.equal(helpers.hasBuildingOpenApiLayouts(settledBody), false);

  const buildingRes = helpers.validateOpenApiLayoutsResponse(200, stillBuildingBody, uploadLayouts);
  assert.equal(buildingRes.ok, false);
  assert.ok(buildingRes.failures.some((msg) => msg.includes('Layout1') && /conversionState|ready/i.test(msg)));
});

test('validateOpenApiLayoutsResponse and attachOpenApiLayoutExtents reject mismatched layoutId/name without positional fallback', () => {
  const uploadWithIds = [
    { layoutId: 'lay-expected', layoutIndex: 0, name: 'Model', isPaper: false, primCount: 10 },
  ];
  const openApiDifferentId = {
    docId: 'doc-mismatch-1',
    layouts: [
      {
        layoutId: 'lay-other',
        layoutIndex: 0,
        name: 'Model',
        isPaper: false,
        primCount: 10,
        conversionState: 'ready',
        originWcs: [0, 0],
        bboxWcs: [0, 0, 100, 100],
      },
    ],
  };

  const resIdMismatch = helpers.validateOpenApiLayoutsResponse(200, openApiDifferentId, uploadWithIds);
  assert.equal(resIdMismatch.ok, false);
  assert.ok(resIdMismatch.failures.some((msg) => /missing upload layout/i.test(msg)));

  const mergedIdMismatch = helpers.attachOpenApiLayoutExtents(uploadWithIds, resIdMismatch.layouts);
  assert.equal(mergedIdMismatch[0]?.bboxWcs, null);
  assert.equal(mergedIdMismatch[0]?.originWcs, null);

  const uploadNoIds = [
    { name: 'Model', isPaper: false, primCount: 10 },
  ];
  const openApiDifferentName = {
    docId: 'doc-mismatch-2',
    layouts: [
      {
        layoutId: 'lay-x',
        layoutIndex: 0,
        name: 'Sheet99',
        isPaper: true,
        primCount: 10,
        conversionState: 'ready',
        originWcs: [0, 0],
        bboxWcs: [0, 0, 100, 100],
      },
    ],
  };

  const resNameMismatch = helpers.validateOpenApiLayoutsResponse(200, openApiDifferentName, uploadNoIds);
  assert.equal(resNameMismatch.ok, false);
  assert.ok(resNameMismatch.failures.some((msg) => /missing upload layout/i.test(msg)));
});

test('validateOpenApiLayoutsResponse rejects name, isPaper, or layoutIndex mismatch after layoutId match', () => {
  const uploadLayouts = [
    {
      layoutId: 'lay-1',
      layoutIndex: 0,
      name: 'Model',
      isPaper: false,
      primCount: 50,
      conversionState: 'ready',
    },
  ];

  const mismatchedBody = {
    docId: 'doc-meta-mismatch',
    layouts: [
      {
        layoutId: 'lay-1',
        layoutIndex: 2,
        name: 'LayoutRenamed',
        isPaper: true,
        primCount: 50,
        conversionState: 'ready',
        originWcs: [0, 0],
        bboxWcs: [0, 0, 100, 100],
      },
    ],
  };

  const result = helpers.validateOpenApiLayoutsResponse(200, mismatchedBody, uploadLayouts);
  assert.equal(result.ok, false);
  assert.ok(result.failures.some((msg) => /name mismatch/i.test(msg)));
  assert.ok(result.failures.some((msg) => /isPaper mismatch/i.test(msg)));
  assert.ok(result.failures.some((msg) => /layoutIndex mismatch/i.test(msg)));
});

test('validateOpenApiLayoutsResponse rejects missing, negative, or non-integer primCount even when upload was building', () => {
  const uploadLayouts = [
    { layoutId: 'lay-missing', layoutIndex: 0, name: 'MissingPrim', isPaper: true, primCount: 0, conversionState: 'building' },
    { layoutId: 'lay-neg', layoutIndex: 1, name: 'NegPrim', isPaper: true, primCount: 0, conversionState: 'building' },
    { layoutId: 'lay-frac', layoutIndex: 2, name: 'FracPrim', isPaper: true, primCount: 0, conversionState: 'building' },
  ];

  const badPrimBody = {
    docId: 'doc-bad-prim',
    layouts: [
      {
        layoutId: 'lay-missing',
        layoutIndex: 0,
        name: 'MissingPrim',
        isPaper: true,
        conversionState: 'ready',
        originWcs: null,
        bboxWcs: null,
      },
      {
        layoutId: 'lay-neg',
        layoutIndex: 1,
        name: 'NegPrim',
        isPaper: true,
        primCount: -2,
        conversionState: 'ready',
        originWcs: null,
        bboxWcs: null,
      },
      {
        layoutId: 'lay-frac',
        layoutIndex: 2,
        name: 'FracPrim',
        isPaper: true,
        primCount: 3.5,
        conversionState: 'ready',
        originWcs: [0, 0],
        bboxWcs: [0, 0, 10, 10],
      },
    ],
  };

  const result = helpers.validateOpenApiLayoutsResponse(200, badPrimBody, uploadLayouts);
  assert.equal(result.ok, false);
  assert.ok(result.failures.some((msg) => msg.includes('MissingPrim') && /prim_count/i.test(msg)));
  assert.ok(result.failures.some((msg) => msg.includes('NegPrim') && /prim_count/i.test(msg)));
  assert.ok(result.failures.some((msg) => msg.includes('FracPrim') && /prim_count/i.test(msg)));
});
