import type http from 'node:http';

export interface MockHostSandboxOptions {
  xcadOrigin?: string;
  xcadInternalOrigin?: string;
  webhookOrigin?: string;
  autoRenderLatest?: boolean;
}

export interface MockHostSandboxHandle {
  server: http.Server;
  start(port?: number, host?: string): Promise<{ port: number; origin: string }>;
  stop(): Promise<void>;
}

export function createMockHostSandbox(options?: MockHostSandboxOptions): MockHostSandboxHandle;
