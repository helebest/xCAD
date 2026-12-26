import path from 'node:path';
import vue from '@vitejs/plugin-vue';
import { defineConfig } from 'vitest/config';

export default defineConfig({
  plugins: [vue()],
  resolve: {
    alias: {
      '@xcad/sdk': path.resolve(import.meta.dirname, '../xcad-sdk/src/index.ts'),
      'xcad-wasm-worker': path.resolve(import.meta.dirname, '../xcad-wasm-worker/src/index.ts'),
    },
  },
  test: {
    environment: 'happy-dom',
    environmentOptions: {
      happyDOM: {
        settings: {
          enableIframePageLoading: true,
        },
      },
    },
    testTimeout: 15_000,
    hookTimeout: 15_000,
  },
});
