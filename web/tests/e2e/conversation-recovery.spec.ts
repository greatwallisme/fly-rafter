import { expect, test } from './fixtures/shell'
import { bootTurnHost, sendPrompt } from './fixtures/turn'
import { turnSseOf } from './fixtures/provider'

// dsh chat-continuous-conversation / session-replay-reload: two distinct turns
// retain their identities and the durable transcript survives a real reload.
test('conversation: sequential turns stay separate and reload reconstructs their exact text', async ({ page }) => {
  const { host, provider } = await bootTurnHost({ turnSses: [turnSseOf('FIRSTANSWER'), turnSseOf('SECONDANSWER')] })
  try {
    await page.goto(host.authenticatedUrl)
    await page.locator('#brandNewSession').click()
    await sendPrompt(page, 'first prompt', 'FIRSTANSWER')
    await sendPrompt(page, 'second prompt', 'SECONDANSWER')
    const bodies = page.locator('#convScroll .assistantBody')
    await expect(bodies).toHaveCount(2)
    await expect(bodies.nth(0)).toHaveText('FIRSTANSWER')
    await expect(bodies.nth(1)).toHaveText('SECONDANSWER')
    await expect(page.locator('#convScroll')).toContainText('first prompt')
    await expect(page.locator('#convScroll')).toContainText('second prompt')

    await page.reload()
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await expect(page.locator('#convScroll .assistantBody')).toHaveCount(2, { timeout: 60_000 })
    await expect(page.locator('#convScroll .assistantBody').nth(0)).toHaveText('FIRSTANSWER')
    await expect(page.locator('#convScroll .assistantBody').nth(1)).toHaveText('SECONDANSWER')
    expect(provider.turnCount()).toBe(2)
  } finally {
    await host.stop()
    await provider.stop()
  }
})
