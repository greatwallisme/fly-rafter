/**
 * LEDGER message-actions (copy) through a real browser: the per-message copy
 * affordance dsh wires on every user and assistant row (the `MessageIconActions`
 * copy). A green test must prove the click writes the row's real text to the
 * clipboard, not merely that a button exists — so this case grants the clipboard
 * permissions, clicks, and reads the clipboard back.
 *
 * Pre-fix the copy button never rendered at all: the `messageActions` seat
 * carried the feedback controls but no `onCopy`, so `IconActions` short-circuited
 * to `null`. This case fails on that regression (no button) and on a button that
 * writes the wrong text.
 */

import { expect, test } from './fixtures/shell'
import { bootTurnHost, sendPrompt } from './fixtures/turn'
import { turnSseOf } from './fixtures/provider'

test('message actions: the copy button writes the row text to the clipboard', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write'])
  const prompt = 'copy this prompt body'
  const answer = 'copy this answer body'
  const { host, provider } = await bootTurnHost({ sse: turnSseOf(answer) })
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.locator('#brandNewSession').click()
    await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')
    await sendPrompt(page, prompt, answer)

    // The user bubble's copy control (the dsh user-row MessageIconActions). It
    // renders because the action seat is now wired; clicking writes the prompt.
    const userBubble = page.locator('#convScroll .flowUserRow').first()
    const userCopy = userBubble.getByRole('button', { name: '复制' })
    await expect(userCopy).toBeVisible({ timeout: 15_000 })
    await userCopy.click()
    await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe(prompt)

    // The assistant row also carries copy (the dsh assistant chrome): only the
    // closing answer step renders the action row (mid-turn process rows fold).
    // The click writes the answer body.
    const assistantCopy = page.locator('#convScroll .flowItemResponse .iconActions button[aria-label="复制"]').last()
    await expect(assistantCopy).toBeVisible({ timeout: 15_000 })
    await assistantCopy.click()
    await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toContain(answer)
  } finally {
    await host.stop()
    await provider.stop()
  }
})