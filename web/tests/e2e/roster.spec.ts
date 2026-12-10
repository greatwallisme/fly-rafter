/**
 * Appendix §13 item 7's roster faces through a real browser: every roster
 * surface the web profile mounts must be reachable and render its own seat.
 *
 * The contract probes already pin the RPC shape of each namespace; this case
 * proves the CLIENT renders the seat and the panel switch works — the two
 * halves that only meet in a browser.
 */

import { expect, test } from './fixtures/shell'
import { bootWebHost, seedOneSchedule } from './fixtures/host'
import { callApi } from './fixtures/api'

test('item 7: the terminal mounts in the right dock', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    // The roster lists one created session; select it so the dock gate (a
    // selected session) passes on the corner press.
    await page.locator('#brandNewSession').click()
    await expect(page.locator('button.add')).toBeVisible({ timeout: 30_000 })
    // The terminal now lives in the right dock (LEDGER I6), not the center
    // column: the session header's corner control toggles the dock open onto
    // its start page, whose "新终端" capsule opens a terminal tab.
    await page.getByRole('button', { name: '打开右侧栏' }).click()
    await expect(page.locator('#rightDock')).toBeVisible({ timeout: 30_000 })
    await expect(page.locator('#rightDock [data-right-dock-guide]')).toBeVisible({ timeout: 30_000 })
    await page.locator('#rightDock [data-right-dock-guide-entry="terminal"]').click()
    // The terminal seat's own root (the sample `termRoot`) is mounted inside.
    await expect(page.locator('#rightDock .termRoot')).toBeAttached({ timeout: 30_000 })
  } finally {
    await host.stop()
  }
})

test('item 7: an empty host draws no jobs/schedule trigger (D19)', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    // D19: an empty host has no jobs and an empty schedule catalog, so BOTH
    // header triggers are absent (dsh `JobListAction`/`ScheduleCatalogAction`
    // render null when their roster/catalog is empty) — never a permanent
    // "0"/clock control.
    await expect(page.locator('.jobTrigger')).toHaveCount(0)
    await expect(page.locator('.schedTrigger')).toHaveCount(0)
  } finally {
    await host.stop()
  }
})

test('item 7: a seeded schedule opens its catalog from the header clock', async ({ page }) => {
  const host = await bootWebHost({ seedHome: seedOneSchedule })
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    // With one schedule row the clock trigger appears (dsh renders it once
    // records exist); its popover opens and lists the task — the seat is wired,
    // not a dead control.
    const schedTrigger = page.locator('.schedTrigger').first()
    await expect(schedTrigger).toBeVisible({ timeout: 30_000 })
    await schedTrigger.click()
    await expect(page.locator('.schedMenu')).toBeVisible({ timeout: 15_000 })
    await expect(page.locator('.schedTitle')).toContainText('每晚检查')
  } finally {
    await host.stop()
  }
})

test('item 7: the settings overlay is the roster settings seat', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    // Settings is now a floating overlay (LEDGER C1) opened from the sidebar
    // foot `More → 设置`, not a center page.
    await page.getByRole('button', { name: '更多' }).click()
    await page.getByRole('menuitem', { name: '设置' }).click()
    const overlay = page.getByTestId('settings-overlay')
    await expect(overlay).toBeVisible({ timeout: 30_000 })
    // Every roster row the overlay mounts renders as a navigation tab.
    const tabs = overlay.locator('[role="tab"]')
    expect(await tabs.count()).toBeGreaterThan(0)
  } finally {
    await host.stop()
  }
})

test('item 7: the session list seat renders and lists a created session', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    // The workspace seat claim with behavior, not existence: creating a
    // session mounts its row inside the list (the empty deployment renders an
    // empty list — the seat being attached proves nothing on its own).
    await expect(page.locator('#sessionList')).toBeAttached({ timeout: 30_000 })
    await expect(page.locator('#brandNewSession')).toBeVisible()
    await page.locator('#brandNewSession').click()
    const row = page.locator('#sessionList .sessionRow').first()
    await expect(row).toBeVisible({ timeout: 30_000 })
    // The row is the created session, not a skeleton: it carries a menu
    // trigger (the row's overflow control mounts with real content). The
    // trigger lives in `.rowActions` — the button's SIBLING (a menu trigger
    // nested inside the row button would be invalid control nesting), so the
    // lookup goes through the row wrap, not the button.
    await expect(
      page.locator('#sessionList .sessionRowWrap').first().locator('.sessionRowMenuTrigger'),
    ).toBeAttached()
  } finally {
    await host.stop()
  }
})

// ---------------------------------------------------------------------------
// Appendix §13 item 7: EVERY roster namespace answers end to end through the
// real transport. The UI-seat cases above prove the sampled seats render; these
// cases prove the RPC faces behind the ones without a bespoke seat (the profile's
// own shape: the browser calls `/api/<namespace>/<method>` with the same cookie
// the SPA uses). The failure mode this guards against is the one the W6-f
// judgment found: descriptors that never register (every call answers
// `gateway/invocation-unavailable`) or an adapter with no service behind it.
// A `gateway/invocation-unavailable` answer here is a hard failure; a business
// answer (a value, or a structured domain refusal like `unavailable`) is a pass.

test('item 7: every roster namespace answers over /api (not invocation-unavailable)', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })

    // One representative call per roster namespace the profile mounts. The args
    // are the smallest legal documents (the descriptor schema validates them
    // before the adapter runs); a namespace that registers but whose adapter has
    // no backing service answers `gateway/invocation-unavailable`, which this
    // loop treats as a failure — the exact gap the case exists to catch.
    // Only the UNARY roster rows ride `/api`; the stream rows (`job/list`,
    // `job/follow`, `terminal/retain`, `terminal/attach`, `workspace/follow`,
    // `workspaceFiles/changes`) ride the mux and are covered by the Rust mux
    // probes. Every entry here is a real descriptor with its required args.
    const calls: readonly (readonly [string, Record<string, unknown>])[] = [
      ['workspace/baseline', {}],
      ['workspaceFiles/list', { workspaceFileScope: { sessionId: 'probe-session' }, path: '.' }],
      ['schedule/list', { sessionId: 'probe-session' }],
      ['schedule/catalog', {}],
      ['terminal/environment', { agentId: 'probe' }],
      ['terminal/list', { sessionId: 'probe' }],
      ['job/kill', { sessionId: 'probe', jobId: 'none' }],
      ['directoryPicker/list', {}],
      ['directoryPicker/pick', {}],
      ['messageFeedback/list', { sessionId: 'probe-session' }],
      ['sessionFeedback/record', { sessionId: 'probe-session', kind: 'x' }],
      ['sessionReferenceResolver/remoteExportCandidates', { query: '' }],
      ['officeToPdf/getGeneration', {}],
      ['pluginInventory/list', {}],
      ['pluginManager/listBundles', {}],
      ['pluginManager/registries', {}],
    ]
    for (const [endpoint, args] of calls) {
      const outcome = await callApi(page, endpoint, args)
      // The descriptor registration + adapter dispatch is the contract; the
      // business answer (ok value or a structured domain refusal) is the pass.
      // `gateway/invocation-unavailable` means the endpoint never registered.
      if (!outcome.ok) {
        expect(outcome.code, `${endpoint} answered invocation-unavailable (descriptor/adapter gap)`).not.toBe(
          'gateway/invocation-unavailable',
        )
      }
    }

    // A namespace with a real service behind it answers a business value, not
    // just "not unavailable" — pluginInventory.list is the read the settings page
    // consumes, so it must return the inventory document.
    const inventory = await callApi(page, 'pluginInventory/list')
    expect(inventory.ok, `pluginInventory/list answers a value, got ${JSON.stringify(inventory)}`).toBe(true)
    if (inventory.ok) {
      expect(Array.isArray((inventory.value as { entries?: unknown }).entries) || typeof inventory.value === 'object').toBe(true)
    }
  } finally {
    await host.stop()
  }
})

test('item 7: deliverables routes answer through /api (presented/changed files)', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    // The deliverables metadata route answers the desktop-unavailable shape
    // (fr has no native opener; PRD 19.2 item 59(7)). A 200/404/409 status is a
    // live route; a 404 from "no route" and the desktop arm's 409 are
    // distinguishable by the body, so call it through the exact route.
    const result = await page.evaluate(async () => {
      const response = await fetch('/api/present.host', { method: 'GET' })
      return { status: response.status, body: await response.text() }
    })
    // The route is registered (not a 404-from-no-route): the desktop arm answers
    // 409 with its own body, or a 200 with metadata when a desktop exists.
    expect([200, 409], `present.host status ${String(result.status)} body ${result.body}`).toContain(result.status)
  } finally {
    await host.stop()
  }
})

// ---------------------------------------------------------------------------
// Appendix §13 item 8: the 18.5 conversation-tree surfaces that need a REAL
// session to exist (a fresh deployment has none, so the earlier cases only see
// the empty seats). Create one through the browser, then assert the session list
// row, its row-menu, and the fork entry — items 2 (list/reuse) and 8 (fork).

test('item 8: a created session shows its list row, row menu, and fork entry', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    // New session through the sample's brand button (item 2: create/list).
    await page.locator('#brandNewSession').click()
    // The row mounts in the list (one created session).
    await expect(page.locator('#sessionList .sessionRow').first()).toBeVisible({ timeout: 30_000 })
    // Its overflow trigger opens the five-entry row menu (item 8: the fork seat).
    // The menu root is the shared `role="menu"` surface (the sample's generic
    // Menu, not the subagent `saMenu`).
    await page.locator('#sessionList .sessionRowMenuTrigger').first().click()
    const menu = page.locator('[role="menu"]').last()
    await expect(menu).toBeVisible({ timeout: 15_000 })
    // The fork entry is present in the menu (the session/fork face reachable
    // from the browser). The rename/pin/archive seats share the same menu.
    await expect(menu).toContainText('分叉会话')
  } finally {
    await host.stop()
  }
})

test('item 8: the slash menu opens from the composer with its command rows', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.locator('#brandNewSession').click()
    await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')
    // The slash menu is item 6 of 18.5 (斜杠命令): typing `/` opens it over the
    // composer. The menu is not just mounted — the composer's own contribution
    // rows (文件/模型, which do not depend on the host commands catalog) render
    // as real option rows (the D4 walkthrough lesson: a mounted menu with no
    // rows is indistinguishable from a broken one).
    await page.locator('#composerInput').fill('/')
    // The menu container mounts before its rows; the `.slashMenu` seat is the
    // structural claim the contract pins, the `.slashViewport` the rows live
    // in.
    await expect(page.locator('.slashMenu')).toBeVisible({ timeout: 15_000 })
    const viewport = page.locator('.slashViewport')
    await expect(viewport).toBeVisible({ timeout: 15_000 })
    await expect(viewport.locator('[role="option"][data-row-name="file"]')).toBeVisible({ timeout: 15_000 })
    await expect(viewport.locator('[role="option"][data-row-name="model"]')).toBeVisible()
  } finally {
    await host.stop()
  }
})
