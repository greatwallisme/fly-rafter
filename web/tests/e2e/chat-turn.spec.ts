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

import { expect, test } from './fixtures/shell'
import { bootWebHost } from './fixtures/host'
import { SKILL_USE_SSE, startMockProvider, TOOL_ANSWER_SSE, turnSseOf } from './fixtures/provider'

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
    await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')
    await page.locator('#composerInput').fill('hello browser')
    await page.locator('#sendBtn').click()

    // A sent prompt flips the conversation out of the hero phase (the stage
    // rule): the first `turn/start` / live assistant frame resolves the phase
    // to active and mounts the chat view. Without the live flip the empty hero
    // would swallow the streamed answer.
    await expect(page.locator('#convRoot')).toHaveAttribute('data-phase', 'active', { timeout: 60_000 })
    await expect(page.locator('#viewChat')).toBeVisible({ timeout: 60_000 })

    // The scripted provider's answer reaches the timeline (the streaming
    // surface's end state; per-frame assertions belong to the Rust mux
    // probes). The wait budget covers the session create + prompt + stream.
    await expect(page.locator('#convScroll')).toContainText('mocked answer', { timeout: 90_000 })
    // The scripted SSE carries a thinking block before the answer text. The
    // turn-process fold hides reasoning by default (item 3b opens it), so here
    // the turn renders a "Completed in" control and the answer body. Opening
    // the control reveals the reasoning disclosure (title `思考`, summary
    // `pondering`).
    await expect(page.locator('#convScroll .turnProcessControl')).toBeVisible({ timeout: 30_000 })
    await page.locator('#convScroll .turnProcessControl').click()
    await expect(page.locator('#convScroll .reasoningRoot')).toBeVisible({ timeout: 10_000 })
    await expect(page.locator('#convScroll .reasoningTitle')).toContainText('思考')
    await expect(page.locator('#convScroll .reasoningSummary')).toContainText('pondering')
    expect(provider.turnCount()).toBeGreaterThan(0)
  } finally {
    await host.stop()
    await provider.stop()
  }
})

test('item 3b: the turn-process fold shows Completed in and hides reasoning by default', async ({ page }) => {
  // A real turn with a reasoning block streams a settled assistant message and
  // a completed turn/end. The timeline must fold the reasoning into the
  // turn-process disclosure: a `Completed in Ns` control is present, the answer
  // text is visible, and the reasoning body is NOT (folded away until the reader
  // opens the control). This bites the "single bubble, no fold" defect class the
  // derivation unit tests only model in isolation.
  const provider = await startMockProvider() // built-in script: a thinking block + a text answer
  const host = await bootWebHost({
    env: { DEEPSEEK_API_KEY: 'e2e-key', DEEPSEEK_BASE_URL: provider.baseUrl },
  })
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.locator('#brandNewSession').click()
    await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')
    await page.locator('#composerInput').fill('do a folded turn')
    await page.locator('#sendBtn').click()

    const scroll = page.locator('#convScroll')
    // The settled answer is visible.
    await expect(scroll).toContainText('mocked answer', { timeout: 90_000 })
    // A real turn/end produced the turn-process control.
    const control = scroll.locator('.turnProcessControl')
    await expect(control).toBeVisible({ timeout: 30_000 })
    // The control's label names the work (worked/took), and the turn is
    // collapsed by default: the reasoning body is NOT rendered.
    await expect(control).toContainText('已完成')
    await expect(scroll.locator('.reasoningRoot')).toHaveCount(0)

    // Clicking the control reveals the folded reasoning (the real disclosure).
    await control.click()
    await expect(scroll.locator('.reasoningRoot')).toBeVisible({ timeout: 10_000 })
    await expect(scroll.locator('.reasoningTitle')).toContainText('思考')
    // D54: the revealed reasoning row carries the dsh data-preview marker and a
    // non-empty first-line summary beside the title (not a dangling "思考 ·").
    await expect(scroll.locator('.reasoningRoot')).toHaveAttribute('data-preview', '')
    await expect(scroll.locator('.reasoningSummary')).toContainText('pondering')
    // D25: the model-facing rows (injected context, the system prompt) never
    // paint as Chat rows — only the Trajectory ledger carries them.
    await expect(scroll.locator('.systemPromptRow')).toHaveCount(0)
    await expect(scroll.locator('.contextRow')).toHaveCount(0)
  } finally {
    await host.stop()
    await provider.stop()
  }
})

test('item 3a: the assistant answer renders as Markdown, not plain text', async ({ page }) => {
  const answer = [
    '# Rendered Heading',
    '',
    'This has **strong words** and a list:',
    '',
    '- first item',
    '- second item',
    '',
    '```rust',
    'fn main() { println!("hi"); }',
    '```',
  ].join('\n')
  const provider = await startMockProvider({ sse: turnSseOf(answer) })
  const host = await bootWebHost({
    env: { DEEPSEEK_API_KEY: 'e2e-key', DEEPSEEK_BASE_URL: provider.baseUrl },
  })
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.locator('#brandNewSession').click()
    await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')
    await page.locator('#composerInput').fill('render some markdown')
    await page.locator('#sendBtn').click()

    const scroll = page.locator('#convScroll')
    // A real heading element with the heading text, not a literal `# ...`. The
    // answer body is scoped to `.assistantBody` so the system-prompt disclosure
    // pre/heading rows never collide with the answer's own markdown.
    const answer = scroll.locator('.assistantBody')
    await expect(answer.locator('h1')).toHaveText('Rendered Heading', { timeout: 90_000 })
    // Bold became a <strong>, the list a <ul> with two items.
    await expect(answer.locator('strong')).toContainText('strong words')
    await expect(answer.locator('ul li')).toHaveCount(2)
    // The fenced block became a <pre>/<code> carrying the verbatim source,
    // and the fence markers never reach the text.
    await expect(answer.locator('pre')).toContainText('fn main()')
    await expect(scroll).not.toContainText('```rust')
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

test('item 5: the settings overlay reads the live describe namespaces', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    // Settings is a floating overlay (LEDGER C1) opened from `More → 设置`.
    await page.getByRole('button', { name: '更多' }).click()
    await page.getByRole('menuitem', { name: '设置' }).click()
    const view = page.getByTestId('settings-overlay')
    await expect(view).toBeVisible({ timeout: 30_000 })
    // Every composed configurable row renders a card; the web-entry card's
    // host/port fields are schema driven.
    await expect(view.locator('[role="tab"]').first()).toBeVisible({ timeout: 30_000 })
    await expect(view.locator('input').first()).toBeVisible({ timeout: 30_000 })
  } finally {
    await host.stop()
  }
})

test('item 6: the attachment handle appears when a session is selected', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    // Pre-state gate (the causal wait-target discipline): on the hero — no
    // session selected — the composer renders its input and placeholder, and
    // the attachment handle (`attachmentSeat`) is undefined, so the button is
    // not mounted.
    await expect(page.locator('#composerInput')).toBeVisible()
    await expect(page.locator('#composerPlaceholder')).toBeAttached()
    await expect(page.getByRole('button', { name: '添加文件或调用指令' })).toHaveCount(0)
    // Creating a session flips the handle on: the button mounts because the
    // composer now carries a real sessionId. The flip — handle absent, then
    // present after the action — is the behavioral claim.
    await page.locator('#brandNewSession').click()
    await expect(page.getByRole('button', { name: '添加文件或调用指令' })).toBeVisible({ timeout: 30_000 })
  } finally {
    await host.stop()
  }
})

test('item 3c: a real tool round renders the dispatched skill card', async ({ page }) => {
  // The scripted provider emits a `tool_use` block naming `skill` (a load that
  // needs no approval) on the first turn and the closing answer on the next.
  // The call settles for real and the browser renders the skill toolview: the
  // dedicated card (`data-tool="skill"`) with the localized title (加载技能) and
  // the skill name as the summary. This asserts the tool-card system — the wire
  // call → ToolCallBlock → keyed row → DOM path — not just that a node exists.
  const provider = await startMockProvider({ turnSses: [SKILL_USE_SSE, TOOL_ANSWER_SSE] })
  const host = await bootWebHost({
    env: { DEEPSEEK_API_KEY: 'e2e-key', DEEPSEEK_BASE_URL: provider.baseUrl },
  })
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.locator('#brandNewSession').click()
    await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')
    await page.locator('#composerInput').fill('load a skill')
    await page.locator('#sendBtn').click()

    const scroll = page.locator('#convScroll')
    // The tool row is process content of a foldable turn: once the turn settles
    // the timeline folds it behind the turn-process control, and the control is
    // only revealed by opening it. The round's own answer ("tool round
    // complete") is the stable first signal that both turns settled; open the
    // fold so the card is in view. Before this the card was asserted without
    // opening the fold, which raced the fold-on-turn-end and flaked (the
    // same shape this walkthrough batch hit in the full lane).
    await expect(scroll).toContainText('tool round complete', { timeout: 90_000 })
    const control = scroll.locator('.turnProcessControl')
    if (await control.count()) { await control.first().click() }

    // The skill card is the real dispatched row (`data-tool="skill"`) with its
    // localized title (加载技能). The web composition does not register the
    // `skill` tool, so the settled call is the error path: the card takes its
    // error tone (data-state="error") and shows the localized failure summary
    // plus the tool's own error detail — real result data, rendered through
    // the keyed row, not a fabricated card.
    const skillCard = scroll.locator('[data-tool="skill"]')
    await expect(skillCard).toBeVisible({ timeout: 30_000 })
    await expect(skillCard).toContainText('加载技能')
    await expect(skillCard).toHaveAttribute('data-state', 'error')
    await expect(skillCard).toContainText('skill 加载失败')
    // The load refusal is fr-skills' own text (skill_tools.rs): the named
    // skill is unknown — the generic tool-route "unknown tool" wording it
    // replaced is gone.
    await expect(skillCard).toContainText('skill "pdf-export" is unknown or no longer available')
  } finally {
    await host.stop()
    await provider.stop()
  }
})

test('item 3c: the reader away from the tail gets the back-to-bottom control (D42)', async ({ page }) => {
  // A turn long enough that the transcript overflows its scrollport, so the
  // reader can leave the tail.
  const answer = Array.from({ length: 120 }, (_, i) => `line ${String(i)} of the long answer body`).join('\n\n')
  const provider = await startMockProvider({ sse: turnSseOf(answer) })
  const host = await bootWebHost({
    env: { DEEPSEEK_API_KEY: 'e2e-key', DEEPSEEK_BASE_URL: provider.baseUrl },
  })
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.locator('#brandNewSession').click()
    await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')
    await page.locator('#composerInput').fill('a long answer please')
    await page.locator('#sendBtn').click()
    const scroll = page.locator('#convScroll')
    await expect(scroll.locator('.assistantBody')).toContainText('line 119', { timeout: 90_000 })
    // Pre-state gate for the scroll race: `line 119` lands while the turn is
    // still settling (the tail row/footer render lands after the last text
    // delta), and those late convScroll mutations re-run the tail pin — a
    // scrollTop write racing them reads the pinned position again and the
    // control never appears. The running control is the settle marker: it
    // unmounts exactly when the turn's last mutation has landed.
    await expect(page.getByRole('button', { name: '取消' })).toHaveCount(0, { timeout: 30_000 })

    // Following the tail (the just-arrived answer) draws no control.
    await expect(page.locator('#toBottomBtn')).toHaveCount(0)

    // Scroll away from the tail: the control appears (dsh
    // `!scroll.followingTail`). The transcript is taller than the viewport.
    await scroll.evaluate((node) => { node.scrollTop = 0 })
    await expect(page.locator('#toBottomBtn')).toBeVisible({ timeout: 10_000 })

    // Clicking it returns to the tail and the control disappears again.
    await page.locator('#toBottomBtn').click()
    await expect(page.locator('#toBottomBtn')).toHaveCount(0, { timeout: 10_000 })
  } finally {
    await host.stop()
    await provider.stop()
  }
})

test('item 3d: the composer toolbar carries no bare export chip (D43)', async ({ page }) => {
  // dsh has no composer-row export control: export is the `/export` slash
  // command (`label.export` = 下载日志). fr's invented bare "导出" chip rendered
  // only once a session was selected (the old `onExport` was passed only when
  // `selectedId` was set), so the claim must be asserted in the selected
  // session state — in the hero state the chip never rendered and the test
  // would pass vacuously.
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.locator('#brandNewSession').click()
    // Pre-state gate: wait on the causal "a session is now selected" marker
    // (the sidebar row flips to `.sessionRow.selected`). The old chip rendered
    // only in the selected state, so asserting in the hero state would pass
    // vacuously and never bite a regression.
    await expect(page.locator('.sessionRow.selected')).toHaveCount(1, { timeout: 30_000 })
    await expect(page.locator('#composerInput')).toBeVisible({ timeout: 30_000 })
    // The selected-session composer carries no export chip (and no bare
    // "导出" text): the surface is the `/export` command, reached by typing.
    await expect(page.getByRole('button', { name: '导出会话' })).toHaveCount(0)
    const composer = page.locator('.inputBarRoot')
    await expect(composer.getByText('导出', { exact: true })).toHaveCount(0)
  } finally {
    await host.stop()
  }
})
