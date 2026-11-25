import { defineConfig } from 'vitest/config'

// The transport tests import the shared fact anchors from `web/test-fixtures/`
// by relative path; no additional aliasing is needed. The resolve block keeps
// the devDependency surface untouched (vitest reads this config through the
// same vite pipeline, so base/plugins stay production-owned).
export default defineConfig({
  test: {
    include: ['tests/**/*.test.ts'],
  },
})
