import type http from 'node:http';

export interface MockHostSandboxOptions {
  xcadOrigin?: string;
}

export interface MockHostSandboxHandle {
  server: http.Server;
  start(port?: number, host?: string): Promise<{ port: number; origin: string }>;
  stop(): Promise<void>;
}

export function createMockHostSandbox(options?: MockHostSandboxOptions): MockHostSandboxHandle;
