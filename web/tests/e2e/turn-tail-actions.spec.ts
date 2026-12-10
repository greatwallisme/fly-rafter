/**
 * LEDGER turn-tail-actions through a real browser: the branch (fork) action
 * that sits after a completed turn's answer, and its usage pill.
 *
 * dsh (`TurnTailNodeView`) renders the branch action only on a completed turn
 * and disables it (`branchUnavailable`) when a LATER chat node exists — a
 * mid-history turn cannot be mistaken for the fork tail. This is a causal flip
 * the mock provider can drive for real: two sequential turns make the first
 * turn's tail disabled and the last turn's tail enabled. An existence-only
 * check ("a button is attached") would pass on whichever state a regression
 * left behind; the two-turn comparison is the behavioral claim.
 */

import { expect, test } from './fixtures/shell'
import { bootTurnHost, sendPrompt } from './fixtures/turn'
import { turnSseOf } from './fixtures/provider'

test('turn-tail actions: the branch action is enabled only on the last turn', async ({ page }) => {
  const { host, provider } = await bootTurnHost({ sse: turnSseOf('branch answer body') })
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.locator('#brandNewSession').click()
    await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')

    // Turn one, then turn two: two completed turns so the first tail has a
    // later chat node above the second's tail.
    await sendPrompt(page, 'first question', 'branch answer body')
    await sendPrompt(page, 'second question', 'branch answer body')

    const tails = page.locator('#convScroll .turnTail')
    await expect(tails).toHaveCount(2, { timeout: 30_000 })

    // Each completed turn's tail carries a branch control (the real action,
    // not a phantom chip): the localized branch label is present.
    const branchButtons = page.locator('#convScroll .turnTail button[aria-label="在新对话中分支"]')
    await expect(branchButtons).toHaveCount(2, { timeout: 30_000 })

    // The FIRST turn's branch is disabled (a later turn exists): the control
    // is marked unavailable and cannot fire. The tooltip carries the reason.
    const firstBranch = branchButtons.first()
    await expect(firstBranch).toBeDisabled()
    await expect(firstBranch).toHaveAttribute('data-unavailable', 'true')
    await expect(firstBranch).toHaveAttribute(
      'title',
      '仅可从已完成轮次的最后一条消息分支',
    )

    // The LAST turn's branch is enabled (it is the fork tail): the flip between
    // first (disabled) and last (enabled) is the behavioral claim — a regression
    // that disabled every tail, or enabled every tail, fails this comparison.
    const lastBranch = branchButtons.last()
    await expect(lastBranch).toBeEnabled()
    await expect(lastBranch).not.toHaveAttribute('data-unavailable', 'true')
    await expect(lastBranch).toHaveAttribute('title', '在新对话中分支')
  } finally {
    await host.stop()
    await provider.stop()
  }
})