import { defineConfig } from '@playwright/test'

// The browser e2e lane (appendix v3 §13 item 8): real `fr --profile web`
// hosts, real HTTP, real Chromium. One worker keeps the lane deterministic on
// a loaded machine (each host binds an OS-assigned port; parallel workers
// would still fight for CPU and inflate the turn budget). A failing case
// leaves a trace for the post-mortem.
export default defineConfig({
  testDir: './tests/e2e',
  // A booted host needs its whole turn budget; keep each case bounded and
  // independent (each case boots and stops its own host).
  timeout: 120_000,
  expect: { timeout: 15_000 },
  fullyParallel: false,
  workers: 1,
  retries: 0,
  reporter: [['list']],
  use: {
    // The host serves plain HTTP on loopback in every case except the TLS one,
    // which passes its own ignoreHTTPSErrors/browser context per case.
    trace: 'retain-on-failure',
    // Backstop for any case that forgets to close a context.
    actionTimeout: 15_000,
  },
})
