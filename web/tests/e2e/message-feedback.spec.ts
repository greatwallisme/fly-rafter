/**
 * LEDGER message-feedback through a real browser: the per-assistant-message
 * rating controls (the dsh `ui-message-feedback` thumbs up/down) and the
 * reason dialog they open.
 *
 * The controls are a real write path: a click opens the category dialog, the
 * submit fires the live `messageFeedback` RPC against the host's feedback
 * store, and the control flips to its recorded state (`aria-pressed` /
 * `data-active`). This asserts the round trip — dialog → submit → active —
 * against the real backend namespace, not merely that the icon exists.
 */

import { expect, test } from './fixtures/shell'
import { bootTurnHost, sendPrompt } from './fixtures/turn'
import { turnSseOf } from './fixtures/provider'

test('message feedback: thumbs-up opens the dialog, submits, and the control records the rating', async ({ page }) => {
  const { host, provider } = await bootTurnHost({ sse: turnSseOf('a rateable answer body') })
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.locator('#brandNewSession').click()
    await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')
    await sendPrompt(page, 'rate this answer', 'a rateable answer body')

    // The closing answer carries the feedback controls (thumbs up/down). The
    // up control starts unrecorded (aria-pressed=false, no data-active).
    const up = page.locator('#convScroll .flowItemResponse .fbAction[aria-label="好的回答"]').last()
    await expect(up).toBeVisible({ timeout: 15_000 })
    await expect(up).toHaveAttribute('aria-pressed', 'false')
    await expect(up).not.toHaveAttribute('data-active', 'true')

    // Clicking an unrecorded rating opens the reason dialog (the feedback must
    // carry a category), not a silent write.
    await up.click()
    const dialog = page.getByRole('dialog', { name: '提交反馈' })
    await expect(dialog).toBeVisible({ timeout: 15_000 })

    // Pick a category and submit: the live RPC records the rating.
    await dialog.getByRole('button', { name: '任务结果' }).click()
    await expect(dialog.getByRole('button', { name: '任务结果' })).toHaveAttribute('aria-pressed', 'true')
    await dialog.getByRole('button', { name: '提交反馈' }).click()

    // The dialog closes on success and the up control flips to recorded
    // (aria-pressed=true, data-active=true) — the behavioral claim that the
    // write landed, not just that a dialog opened.
    await expect(dialog).toBeHidden({ timeout: 15_000 })
    await expect(page.locator('#convScroll .flowItemResponse .fbAction[aria-label="取消标记"]').last())
      .toHaveAttribute('aria-pressed', 'true', { timeout: 15_000 })

    // Retract: clicking an already-recorded rating removes it in place — the
    // recorded control is now labelled 取消标记 and a click retracts it (no
    // dialog reopens) back to an unrecorded 好的回答 (aria-pressed=false).
    await page.locator('#convScroll .flowItemResponse .fbAction[aria-label="取消标记"]').last().click()
    await expect(page.getByRole('dialog', { name: '提交反馈' })).toHaveCount(0)
    await expect(page.locator('#convScroll .flowItemResponse .fbAction[aria-label="好的回答"]').last())
      .toHaveAttribute('aria-pressed', 'false', { timeout: 15_000 })
    await expect(page.locator('#convScroll .flowItemResponse .fbAction[aria-label="好的回答"]').last())
      .not.toHaveAttribute('data-active', 'true')

    // Changing the judgment: after retract the down control is still unrecorded,
    // so clicking it opens the dialog for a fresh category (a recorded one would
    // retract instead). Submitting flips the down control recorded and leaves the
    // up control unrecorded — the two ratings are mutually exclusive.
    const down = page.locator('#convScroll .flowItemResponse .fbAction[aria-label="有问题的回答"]').last()
    await down.click()
    const downDialog = page.getByRole('dialog', { name: '提交反馈' })
    await expect(downDialog).toBeVisible({ timeout: 15_000 })
    await downDialog.getByRole('button', { name: '任务结果' }).click()
    await downDialog.getByRole('button', { name: '提交反馈' }).click()
    await expect(downDialog).toBeHidden({ timeout: 15_000 })
    await expect(page.locator('#convScroll .flowItemResponse .fbAction[aria-label="取消标记"]').last())
      .toHaveAttribute('aria-pressed', 'true', { timeout: 15_000 })
    await expect(page.locator('#convScroll .flowItemResponse .fbAction[aria-label="好的回答"]').last())
      .toHaveAttribute('aria-pressed', 'false')
  } finally {
    await host.stop()
    await provider.stop()
  }
})