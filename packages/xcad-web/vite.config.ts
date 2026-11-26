import path from 'node:path';
import vue from '@vitejs/plugin-vue';
import { defineConfig } from 'vite';

export default defineConfig({
  plugins: [vue()],
  resolve: {
    alias: {
      '@xcad/sdk': path.resolve(import.meta.dirname, '../xcad-sdk/src/index.ts'),
      'xcad-wasm-worker': path.resolve(import.meta.dirname, '../xcad-wasm-worker/src/index.ts'),
    },
  },
  server: {
    host: '127.0.0.1',
    port: 5173,
    strictPort: true,
  },
});
