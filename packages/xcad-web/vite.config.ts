import fs from 'node:fs';
import path from 'node:path';
import tailwindcss from '@tailwindcss/vite';
import vue from '@vitejs/plugin-vue';
import { defineConfig, type Plugin } from 'vite';

const apiTarget = process.env.XCAD_API_ORIGIN ?? 'http://127.0.0.1:8090';
const oflLicensePath = path.resolve(import.meta.dirname, '../../assets/fonts-open/OFL.txt');

/** Emits the SIL OFL 1.1 license notice alongside the bundled CJK font per OFL Condition 2. */
function emitOpenFontLicensePlugin(): Plugin {
  return {
    name: 'xcad-emit-ofl-license',
    generateBundle() {
      if (fs.existsSync(oflLicensePath)) {
        this.emitFile({
          type: 'asset',
          fileName: 'assets/OFL.txt',
          source: fs.readFileSync(oflLicensePath, 'utf8'),
        });
      }
    },
  };
}

export default defineConfig({
  plugins: [vue(), tailwindcss(), emitOpenFontLicensePlugin()],
  resolve: {
    alias: {
      '@xcad/sdk': path.resolve(import.meta.dirname, '../xcad-sdk/src/index.ts'),
      'xcad-wasm-worker': path.resolve(import.meta.dirname, '../xcad-wasm-worker/src/index.ts'),
    },
  },
  worker: {
    format: 'es',
  },
  server: {
    host: '127.0.0.1',
    port: 5173,
    strictPort: true,
    fs: {
      allow: [path.resolve(import.meta.dirname, '../..')],
    },
    proxy: {
      '/api': {
        target: apiTarget,
        changeOrigin: true,
      },
      '/ws': {
        target: apiTarget,
        ws: true,
        changeOrigin: true,
      },
      '/healthz': {
        target: apiTarget,
        changeOrigin: true,
      },
    },
  },
  preview: {
    host: '127.0.0.1',
    port: Number(process.env.XCAD_PREVIEW_PORT ?? 4173),
    strictPort: true,
    proxy: {
      '/api': {
        target: apiTarget,
        changeOrigin: true,
      },
      '/ws': {
        target: apiTarget,
        ws: true,
        changeOrigin: true,
      },
      '/healthz': {
        target: apiTarget,
        changeOrigin: true,
      },
    },
  },
});
