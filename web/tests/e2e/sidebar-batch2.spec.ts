/**
 * The batch-2 sidebar contract (LEDGER defects D64/D50/D18/D30): drive a real
 * host + Chromium and assert the sidebar/hero faces the walkthrough demanded.
 *
 * The reference is the real-machine dsh DOM (`doc/dsh-web-reference/dom/
 * 22-typed.body.html`, `10-workspace-chosen.html`) and the dsh preset-menu
 * goldens (`apps/web/tests/expected/agent-preset-selection/menu.expected.md`).
 * Each claim here is a user-visible behavior, not node existence:
 *
 * - D64: the agent presets are a hero-row seat (one button + menu), never a
 *   permanent sidebar list; the menu names every preset with its dsh sentence.
 * - D50: the sidebar panel rows sit at the compact dsh rhythm (~34px), not the
 *   ~40-48px the walkthrough flagged.
 * - D18: a runtime session renders inside the workspace tree as a `treeitem`
 *   titled by its durable title/cwd basename (never a bare `session-<uuid>`),
 *   with the project row carrying `aria-expanded` + folder + chevron.
 * - D30: the workspace search is a lens button that expands to an input with
 *   the placeholder, filters the tree, and reports the honest no-match line.
 *
 * The fresh home this case boots carries no workspace: this case therefore
 * also proves the flat-list fallback stays intact when the baseline accounts
 * no rows (the exact defect the roster lane caught mid-fix).
 */

import type { Page } from '@playwright/test'
import { expect, test } from './fixtures/shell'
import { bootWebHost } from './fixtures/host'
import { startMockProvider } from './fixtures/provider'
import { callApi } from './fixtures/api'

test('batch-2 sidebar: no preset rows, compact rhythm, workspace tree, search capsule', async ({ page }) => {
  const provider = await startMockProvider()
  const host = await bootWebHost({ env: { DEEPSEEK_API_KEY: 'e2e-key', DEEPSEEK_BASE_URL: provider.baseUrl } })
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })

    // D64: no permanent preset list in the sidebar.
    await expect(page.locator('#sidebarRoot [data-agent-preset]')).toHaveCount(0)

    // D50: the two global panel rows render at the compact dsh rhythm.
    const panelHeights = await page.locator('#sidebarRoot .panelRow').evaluateAll(
      (rows) => rows.map((row) => row.getBoundingClientRect().height),
    )
    expect(panelHeights.length).toBe(2)
    for (const height of panelHeights) {
      expect(height).toBeGreaterThanOrEqual(30)
      expect(height).toBeLessThanOrEqual(38)
    }

    // D30: the workspace search is a collapsed lens button first.
    const lens = page.locator('#sidebarRoot .searchButton')
    await expect(lens).toBeVisible()
    await expect(lens).toHaveAttribute('aria-expanded', 'false')
    await expect(page.locator('#sidebarRoot .searchInput')).toHaveCount(0)
    await lens.click()
    await expect(lens).toHaveAttribute('aria-expanded', 'true')
    const input = page.locator('#sidebarRoot .searchInput')
    await expect(input).toBeVisible()
    await expect(input).toHaveAttribute('placeholder', '搜索会话名称')

    // D64: the hero preset seat opens a menu that names every preset with its
    // dsh sentence and the parked row keeps the check.
    const seat = page.locator('.heroPresetSeat')
    await expect(seat).toBeVisible()
    await seat.click()
    const items = page.getByRole('menuitem')
    const names = await items.locator('.heroPresetItemName').allTextContents()
    // The row NAME is exact; the dsh sentence rides the description, so the
    // substring "Standard mode" also appears in PTC's description and must
    // not be matched as a row identity.
    expect(names).toEqual(expect.arrayContaining(['Standard mode', 'Chat mode', 'PTC mode', 'Minimal mode', 'Creator mode']))
    // The parked row keeps its check marker (the seat renders it for the
    // parked id inside the row's own head) and the row still carries its dsh
    // description sentence.
    await expect(page.locator('.heroPresetCheck')).toHaveCount(1)
    await expect(page.locator('.heroPresetItemDesc').first()).not.toBeEmpty()

    // The pick moves the seat's label (the staged composition is real).
    await page.getByRole('menuitem').filter({ hasText: 'PTC mode' }).click()
    await expect(seat).toContainText('PTC mode')
    // The shared Menu primitive closes on Escape (the roving-focus menu).
    await seat.click()
    await expect(page.getByRole('menu')).toBeVisible()
    await page.keyboard.press('Escape')
    await expect(page.getByRole('menu')).toHaveCount(0)

    // D18 (fallback arm): with no workspace baseline the fresh session still
    // gets a flat row — the tree face never suppresses an unaccounted row.
    await page.locator('#brandNewSession').click()
    const flatRow = page.locator('#sessionList .sessionRow').first()
    await expect(flatRow).toBeVisible({ timeout: 30_000 })
    const flatTitle = (await flatRow.locator('.rowTitle').textContent()) ?? ''
    expect(flatTitle).not.toMatch(/^session-[0-9a-f-]{30,}$/)

    // D18 (tree arm): seed a real workspace and a session attached to it
    // through the page's own /api, then reload so the tree face mounts and the
    // attested treeitem/folder/chevron/aria structure is driven for real.
    const seeded = await seedWorkspaceTree(page)
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    const group = page.locator('#sessionList .groupSection').first()
    await expect(group).toBeVisible({ timeout: 30_000 })
    const project = group.locator('.projectRow')
    await expect(project).toHaveAttribute('role', 'treeitem')
    await expect(project).toHaveAttribute('aria-expanded', 'true')
    await expect(project.locator('.slotFolder svg')).toBeAttached()
    await expect(project.locator('.slotChevron svg')).toBeAttached()
    const treeRow = group.locator(`.sessionRow[data-id="${seeded.sessionId}"]`)
    await expect(treeRow).toHaveAttribute('role', 'treeitem')
    // aria-selected is a real state fact: false until the row is selected.
    await expect(treeRow).toHaveAttribute('aria-selected', 'false')
    await treeRow.click()
    await expect(treeRow).toHaveAttribute('aria-selected', 'true')
    // The tree row is titled by the seeded durable title, never the bare id.
    await expect(treeRow.locator('.rowTitle')).toHaveText(seeded.title)
    await expect(treeRow.locator('.rowTitle')).not.toHaveText(seeded.sessionId)
    // The row action menu is reachable on the tree face (D18/P1): the strip
    // is a SIBLING of the row button inside `.sessionRowWrap` (invalid control
    // nesting otherwise), so the lookup goes through the wrap.
    await expect(
      group.locator(`.sessionRowWrap[data-id="${seeded.sessionId}"] .rowActions`),
    ).toHaveCount(1)
    // Collapsing the project row hides its children and flips aria-expanded.
    await project.locator('.projectRowMain').click()
    await expect(project).toHaveAttribute('aria-expanded', 'false')
    await expect(group.locator('.sessionRow')).toHaveCount(0)

    // D30 filter behavior (on the tree face): re-open the capsule (the reload
    // reset its open state) and prove the query filters the tree + reports the
    // honest no-match line, then clearing restores the rows.
    await page.locator('#sidebarRoot .searchButton').click()
    const treeInput = page.locator('#sidebarRoot .searchInput')
    await expect(treeInput).toBeVisible()
    await treeInput.fill('zzz-no-such-session')
    await expect(page.locator('#sessionList .searchStatus')).toContainText('无匹配会话')
    await treeInput.fill('Seeded')
    await expect(group.locator(`.sessionRow[data-id="${seeded.sessionId}"]`)).toBeVisible()
    await treeInput.fill('')
    await expect(group.locator(`.sessionRow[data-id="${seeded.sessionId}"]`)).toBeVisible()
  } finally {
    await provider.stop()
    await host.stop()
  }
})

/** Seeds a workspace (the profile's own cwd) and a session attached to it
 * through the page's authenticated `/api`, returning the session id/title. */
async function seedWorkspaceTree(page: Page): Promise<{ sessionId: string, title: string }> {
  const created = await callApi(page, 'workspace/create', { path: '/home/greatwallisme/project/fly-rafter' })
  if (!created.ok) throw new Error(`workspace/create failed: ${created.code} ${created.message}`)
  const workspaceId = (created.value as { workspace: { workspaceId: string } }).workspace.workspaceId
  const minted = await callApi(page, 'session/create', { workspaceId })
  if (!minted.ok) throw new Error(`session/create failed: ${minted.code} ${minted.message}`)
  const sessionId = (minted.value as { sessionId: string }).sessionId
  // A named workspace accounts the created session (the dsh attach arm the
  // backend runs inside session.create), so the tree groups it by id.
  // A durable title so the tree row proves the display-title chain (not id).
  const renamed = await callApi(page, 'session/rename', { sessionId, title: 'Seeded tree session' })
  if (!renamed.ok) throw new Error(`session/rename failed: ${renamed.code} ${renamed.message}`)
  return { sessionId, title: 'Seeded tree session' }
}