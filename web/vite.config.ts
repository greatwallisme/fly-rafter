import { fileURLToPath, URL } from 'node:url'
import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'

// Relative asset URLs: fr-web's static face serves dist/ verbatim under any
// mount point, and the served index resolves identically from the site root
// (dsh apps/web base './' judgement, appendix v3 §10).
export default defineConfig({
  base: './',
  plugins: [react()],
  build: {
    // The worker-free client targets es2022 like dsh apps/web.
    target: 'es2022',
    sourcemap: true,
  },
  resolve: {
    // One React instance per page: bare specifiers resolve from the importer's
    // directory, and a diverging range would split hook/element identity.
    dedupe: ['react', 'react-dom'],
  },
  server: {
    // Dev proxy so `npm run dev` talks to a local `fr --profile web` host:
    // /api and /connect ride the Host; WS upgrades pass through.
    proxy: {
      '/api': { target: 'http://127.0.0.1:3080', ws: true },
      '/connect': { target: 'http://127.0.0.1:3080' },
    },
  },
})

export const __viteConfigSelfCheck = typeof fileURLToPath === 'function'
