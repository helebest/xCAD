<script setup lang="ts">
import { onMounted, onUnmounted, ref } from 'vue';
import { SDK_VERSION, XCadClient, type HealthStatus } from '@xcad/sdk';

const props = defineProps<{
  client?: XCadClient;
  apiBaseUrl?: string;
}>();

const ownedClient = !props.client;
const client =
  props.client ??
  new XCadClient({
    baseUrl:
      props.apiBaseUrl ??
      (import.meta.env.VITE_XCAD_API_BASE as string | undefined) ??
      'http://127.0.0.1:8090',
  });

const wasmHandshake = ref<string>('loading...');
const wasmError = ref<string | null>(null);
const serverHealth = ref<HealthStatus | null>(null);
const serverError = ref<string | null>(null);
const isDisposed = ref<boolean>(client.isDisposed());

async function refreshDiagnostics(): Promise<void> {
  if (client.isDisposed()) {
    isDisposed.value = true;
    return;
  }

  try {
    wasmError.value = null;
    wasmHandshake.value = await client.getCoreHandshake();
  } catch (err) {
    wasmError.value = err instanceof Error ? err.message : String(err);
    wasmHandshake.value = 'error';
  }

  try {
    serverError.value = null;
    serverHealth.value = await client.checkServerHealth();
  } catch (err) {
    serverHealth.value = null;
    serverError.value = err instanceof Error ? err.message : String(err);
  }
}

onMounted(() => {
  void refreshDiagnostics();
});

onUnmounted(() => {
  if (ownedClient) {
    client.dispose();
    isDisposed.value = client.isDisposed();
  }
});
</script>

<template>
  <main class="xcad-workbench">
    <header class="xcad-header">
      <h1>xCAD Workbench</h1>
      <p class="xcad-subtitle">Enterprise Browser CAD Viewer &amp; Collaborative Review</p>
    </header>

    <section class="xcad-status-grid">
      <article class="xcad-card" data-testid="sdk-card">
        <h2>@xcad/sdk</h2>
        <p>Version: <strong>{{ SDK_VERSION }}</strong></p>
        <p>Client State: <strong>{{ isDisposed ? 'disposed' : 'active' }}</strong></p>
      </article>

      <article class="xcad-card" data-testid="wasm-card">
        <h2>xcad-core WASM</h2>
        <p v-if="!wasmError">Handshake: <strong>{{ wasmHandshake }}</strong></p>
        <p v-else class="xcad-error">WASM Error: {{ wasmError }}</p>
      </article>

      <article class="xcad-card" data-testid="server-card">
        <h2>xcad-server (/api/v1/health)</h2>
        <template v-if="serverHealth">
          <p>Status: <strong>{{ serverHealth.status }}</strong></p>
          <p>Engine: <strong>{{ serverHealth.engine }}</strong> (XCF v{{ serverHealth.xcfVersion }})</p>
        </template>
        <p v-else class="xcad-error">
          Offline / Unavailable: {{ serverError ?? 'checking...' }}
        </p>
      </article>
    </section>

    <div class="xcad-actions">
      <button type="button" data-testid="refresh-btn" @click="refreshDiagnostics">
        Refresh Status
      </button>
    </div>
  </main>
</template>

<style scoped>
.xcad-workbench {
  font-family: system-ui, -apple-system, sans-serif;
  max-width: 880px;
  margin: 2rem auto;
  padding: 1.5rem;
  color: #111827;
}
.xcad-header h1 {
  margin: 0 0 0.25rem;
  font-size: 1.75rem;
}
.xcad-subtitle {
  margin: 0 0 1.5rem;
  color: #4b5563;
}
.xcad-status-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(240px, 1fr));
  gap: 1rem;
}
.xcad-card {
  border: 1px solid #d1d5db;
  border-radius: 8px;
  padding: 1rem;
  background: #f9fafb;
}
.xcad-card h2 {
  margin: 0 0 0.5rem;
  font-size: 1.05rem;
}
.xcad-error {
  color: #b91c1c;
}
.xcad-actions {
  margin-top: 1.25rem;
}
button {
  padding: 0.5rem 1rem;
  border-radius: 6px;
  border: 1px solid #1f2937;
  background: #111827;
  color: #ffffff;
  cursor: pointer;
}
</style>
