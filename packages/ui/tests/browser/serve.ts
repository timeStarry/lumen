import type { FullConfig } from '@playwright/test';
import { fileURLToPath } from 'node:url';
import { createServer } from 'vite';

/** Start and close only the server owned by this run. Shell process trees
 * can outlive Playwright's workers on Windows and hold the next run's port. */
export default async function serve(config: FullConfig) {
  const url = new URL(config.projects[0].use.baseURL!);
  const server = await createServer({
    root: fileURLToPath(new URL('../../', import.meta.url)),
    server: {
      host: url.hostname,
      port: Number(url.port),
      strictPort: true,
      // Compile common entry modules ahead of the first interaction. Browser
      // requests still follow the application's real dynamic import boundaries.
      warmup: {
        clientFiles: [
          './src/main.tsx',
          './src/ManagementApp.tsx',
          './src/Viewer.tsx',
          './src/edit/EditPanel.tsx',
          './src/edit/EditLeftRail.tsx',
          './src/edit/EditAccordion.tsx',
          './src/edit/EditPresenceAndGrading.tsx',
          './src/edit/EditEffectsAndCalibration.tsx',
          './src/edit/webgl-engine.ts',
          './src/ImportWorkspace.tsx',
          './src/StorageWorkspace.tsx',
          './src/SettingsWorkspace.tsx',
        ],
      },
      watch: null,
      hmr: false,
    },
    logLevel: 'error',
  });
  try {
    await server.listen();
  } catch (error) {
    await server.close();
    throw error;
  }
  return () => server.close();
}
