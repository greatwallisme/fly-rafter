import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'

// Vendor packages split into their own chunk (the dsh apps/web strategy): the
// markdown parse pipeline, the math renderer, and the syntax highlighter are
// large, independently cacheable, and not touched by app code changes. Keeping
// them out of `index` is what holds every emitted chunk under the default
// warning threshold without raising it.
const VENDOR_PACKAGES: ReadonlySet<string> = new Set([
  // syntax highlight (@shikijs/langs is handled separately below — lazy
  // grammars must each keep their own on-demand chunk)
  'shiki',
  // markdown parse pipeline (micromark/mdast; the incremental React renderer
  // over it is fr component code)
  'mdast-util-from-markdown',
  'mdast-util-gfm',
  'mdast-util-math',
  'micromark-core-commonmark',
  'micromark-extension-gfm',
  'micromark-extension-math',
  'micromark-factory-space',
  'micromark-util-character',
  'micromark-util-classify-character',
  'micromark-util-sanitize-uri',
  'micromark-util-symbol',
  'micromark-util-types',
])

// Boot grammars statically imported by the copied highlight.ts
// (`@shikijs/langs/typescript` etc.): part of the initial load, so they belong
// in the vendor chunk; the lazy grammars stay unassigned so each keeps its own
// on-demand chunk.
const BOOT_GRAMMAR_FILES: readonly string[] = [
  'dist/typescript.mjs',
  'dist/shellscript.mjs',
  'dist/json.mjs',
]

// npm package name of a resolved module id: the segment after the last
// `node_modules/` (pnpm nests the real package under an inner node_modules).
function npmPackageOf(id: string): string | undefined {
  const parts = id.split('/node_modules/')
  if (parts.length === 1) return undefined
  const last = parts[parts.length - 1]
  const [first, second] = last.split('/')
  if (first === undefined || first.startsWith('.')) return undefined
  if (first.startsWith('@')) return second === undefined ? undefined : `${first}/${second}`
  return first
}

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
    rollupOptions: {
      output: {
        chunkFileNames(chunk): string {
          // Grammar chunks are recognized by their member modules, not the
          // facade (shared embedded-grammar chunks have no facade). `index`
          // and `vendor` are excluded by name — vendor legitimately carries
          // the three boot grammars.
          if (chunk.name === 'index' || chunk.name === 'vendor') return 'assets/[name]-[hash].js'
          const isLangChunk = chunk.moduleIds.some((id) => id.includes('/node_modules/@shikijs/langs/'))
          return isLangChunk ? 'assets/langs/[name]-[hash].js' : 'assets/[name]-[hash].js'
        },
        manualChunks(id: string): string | undefined {
          const pkg = npmPackageOf(id)
          if (pkg === undefined) return undefined
          if (pkg === '@shikijs/langs') {
            return BOOT_GRAMMAR_FILES.some((file) => id.endsWith(`/${file}`)) ? 'vendor' : undefined
          }
          // katex is large enough to warrant its own chunk (it renders TeX for
          // both fences and inline math); keeping it out of `vendor` holds both
          // chunks under the default size advisory without raising the limit.
          if (pkg === 'katex') return 'katex'
          return VENDOR_PACKAGES.has(pkg) ? 'vendor' : undefined
        },
      },
    },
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
