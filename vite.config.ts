import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import path from 'path';
import type {AddressInfo} from 'node:net';
import {defineConfig, type Plugin} from 'vite';

function safeApiProxyGuard(): Plugin {
  return {
    name: 'engram-safe-api-proxy-guard',
    configureServer(server) {
      server.middlewares.use('/api', (req, res, next) => {
        const backendUrl = process.env.ENGRAM_BACKEND_URL;
        const addr = server.httpServer?.address() as AddressInfo | null;
        if (!backendUrl && addr && addr.port === 3000) {
          res.statusCode = 503;
          res.setHeader('Content-Type', 'application/json; charset=utf-8');
          res.end(JSON.stringify({error: 'Backend server unavailable on port 3000; using embedded browser graph engine.'}));
          return;
        }
        next();
      });
    },
  };
}

export default defineConfig(() => {
  const proxyTarget = process.env.ENGRAM_BACKEND_URL || 'http://localhost:3000';
  return {
    plugins: [react(), tailwindcss(), safeApiProxyGuard()],
    resolve: {
      alias: {
        '@': path.resolve(import.meta.dirname, '.'),
      },
    },
    server: {
      // HMR is disabled in AI Studio via DISABLE_HMR env var.
      // Do not modify—file watching is disabled to prevent flickering during agent edits.
      hmr: process.env.DISABLE_HMR !== 'true',
      // Disable file watching when DISABLE_HMR is true to save CPU during agent edits.
      watch: process.env.DISABLE_HMR === 'true' ? null : {},
      // Proxies /api to Rust server when Vite is on another port (e.g. 5173) or ENGRAM_BACKEND_URL is set.
      proxy: {
        '/api': proxyTarget,
      },
    },
  };
});
