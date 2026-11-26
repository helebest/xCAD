import path from 'node:path';
import { defineConfig } from 'vitest/config';

export default defineConfig({
  resolve: {
    alias: {
      'xcad-wasm-worker': path.resolve(import.meta.dirname, '../xcad-wasm-worker/src/index.ts'),
    },
  },
  test: {
    environment: 'node',
  },
});
