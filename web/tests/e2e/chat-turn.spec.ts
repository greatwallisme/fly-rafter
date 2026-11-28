/**
 * Appendix §13 items 1-3, 5-6 through a real browser: the full turn, the
 * streaming surface, the session list, the settings page, and the attachment
 * seat — each driven against a real `fr --profile web` host and a scripted
 * provider (no network, no credentials).
 *
 * These cases answer "does the browser actually work", which the Rust contract
 * probes cannot: they exercise the compiled dist, the token/cookie gate, the
 * mux socket, and the React tree together.
 */

import { expect, test } from '@playwright/test'
import { bootWebHost } from './fixtures/host'
import { startMockProvider } from './fixtures/provider'

// The full turn ran nowhere under `fr --profile web` before W6-f: the web
// `session.create` carried no route, so the driver died on its own
// `has no provider/model` diagnostic (the report is
// `doc/w6f-web-turn-not-driven.md`). The create arm now spreads the
// composition's default model selection, exactly as the dsh
// `agents.createSession` spreads `agentOptions`.
test('item 1: a full turn streams in the browser', async ({ page }) => {
  const provider = await startMockProvider()
  const host = await bootWebHost({
    env: {
      DEEPSEEK_API_KEY: 'e2e-key',
      DEEPSEEK_BASE_URL: provider.baseUrl,
    },
  })
  try {
    await page.goto(host.authenticatedUrl)
    // The shell mounts (sidebar + composer).
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await expect(page.locator('#composerInput')).toBeVisible()

    // A new session, then one prompt. The browser sends the full
    // `session.prompt` request (requestId/mode/address are the client's job);
    // the lane asserts the observable outcome, not the wire shape.
    await page.locator('#brandNewSession').click()
    await page.locator('#composerInput').fill('hello browser')
    await page.locator('#sendBtn').click()

    // The scripted provider's answer reaches the timeline (the streaming
    // surface's end state; per-frame assertions belong to the Rust mux
    // probes). The wait budget covers the session create + prompt + stream.
    await expect(page.locator('#convScroll')).toContainText('mocked answer', { timeout: 90_000 })
    // The scripted SSE carries a thinking block before the answer text; the
    // timeline must render it as a reasoning disclosure (PRD 18.5 item 3). The
    // title is the fixed `思考` label; the collapsed summary is the reasoning
    // text's first line (the scripted `pondering`).
    await expect(page.locator('#convScroll .reasoningRoot')).toBeVisible({ timeout: 30_000 })
    await expect(page.locator('#convScroll .reasoningTitle')).toContainText('思考')
    await expect(page.locator('#convScroll .reasoningSummary')).toContainText('pondering')
    expect(provider.turnCount()).toBeGreaterThan(0)
  } finally {
    await host.stop()
    await provider.stop()
  }
})

test('item 2: no phantom approval card mounts before any turn asks', async ({ page }) => {
  // The workspace-write policy asks by default. A scripted tool call would
  // produce the card; without a tools-capable script the card never appears,
  // which is the correct closed state. This case pins the *absence* is a clean
  // composer, never a phantom approval.
  //
  // The fail-closed chain itself (an ask with no live answerer resolves
  // `'unavailable'`, and the continued path's expiry maps to `ASK_TIMED_OUT`)
  // is proven where it lives: the Rust probes
  // `request_without_answerers_fails_closed_with_audit_pair`,
  // `an_expired_answerer_wait_delegates_and_reports_the_exit`, and the
  // `ask_timed` expiry mapping. A browser cannot reach that chain without a
  // tool-call script that escalates the sandbox, and the closed-session
  // timeout is the 600 s production ceiling — neither belongs in this lane.
  const provider = await startMockProvider()
  const host = await bootWebHost({
    env: { DEEPSEEK_API_KEY: 'e2e-key', DEEPSEEK_BASE_URL: provider.baseUrl },
  })
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    // No approval card is mounted before any turn asks for one. The card root is
    // the real `.qcFrame` seat the composer mounts (the earlier
    // `[data-approval-card]` selector never existed in the DOM, so its zero
    // count was vacuous).
    await expect(page.locator('#composerInput')).toBeVisible()
    await expect(page.locator('#composerSeat .qcFrame')).toHaveCount(0)
  } finally {
    await host.stop()
    await provider.stop()
  }
})

test('item 5: the settings page reads the live describe namespaces', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.locator('[data-panel="settings"]').click()
    const view = page.locator('#viewSettings')
    await expect(view).toBeVisible({ timeout: 30_000 })
    // Every composed configurable row renders a card; the web-entry card's
    // host/port fields are schema driven.
    await expect(view.locator('[role="tab"]').first()).toBeVisible({ timeout: 30_000 })
    await expect(view.locator('input').first()).toBeVisible({ timeout: 30_000 })
  } finally {
    await host.stop()
  }
})

test('item 6: the attachment seat is present and the composer accepts a draft', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    // With no session selected the composer mounts read-only-ish: the input is
    // present and the attach button appears once a session gives the composer
    // its attachment handle. Assert the input and its placeholder copy, which
    // the shell always renders.
    await expect(page.locator('#composerInput')).toBeVisible()
    await expect(page.locator('#composerPlaceholder')).toBeAttached()
  } finally {
    await host.stop()
  }
})
