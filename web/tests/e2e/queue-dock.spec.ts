/** H5 QueueDock through a genuinely held model turn: durable rows, collapse,
 * multiline edit, remove, and FIFO Steer. No provider ever answers a turn. */

import { expect, test } from './fixtures/shell'
import { bootWebHost } from './fixtures/host'
import { startMockProvider } from './fixtures/provider'


test('queue dock edits, removes, and steers persistent next-turn messages', async ({ page }) => {
  const provider = await startMockProvider({ holdRequests: true })
  const host = await bootWebHost({
    env: { DEEPSEEK_API_KEY: 'e2e-key', DEEPSEEK_BASE_URL: provider.baseUrl },
  })
  try {
    await page.goto(host.authenticatedUrl)
    await page.locator('#brandNewSession').click()
    await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')
    const prompt = async (text: string): Promise<void> => {
      await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')
      await page.locator('#composerInput').fill(text)
      await expect(page.locator('#sendBtn')).toBeEnabled({ timeout: 30_000 })
      await page.locator('#sendBtn').click()
    }
    await prompt('hold the model')
    await expect.poll(() => provider.heldTurnCount(), { timeout: 30_000 }).toBe(1)
    await prompt('first queued line\nsecond line')
    const dock = page.locator('[data-queue-dock]')
    await expect(dock).toContainText('first queued line second line', { timeout: 30_000 })
    const edit = dock.getByRole('button', { name: '编辑排队消息' })
    await edit.click()
    const input = dock.getByRole('textbox', { name: '编辑排队消息' })
    await expect(input).toHaveValue('first queued line\nsecond line')
    await input.fill('edited queued message')
    await dock.getByRole('button', { name: '保存排队消息' }).click()
    await expect(dock).toContainText('edited queued message', { timeout: 30_000 })
    await expect(dock.getByRole('textbox')).toHaveCount(0)
    await dock.getByRole('button', { name: '删除排队消息' }).click()
    await expect(dock).toHaveCount(0, { timeout: 30_000 })

    await prompt('queued A')
    await expect(dock).toContainText('queued A', { timeout: 30_000 })
    // Flush the synchronous send's asynchronous admission before queuing B.
    await page.locator('#composerInput').focus()
    await prompt('queued B')
    const header = dock.getByRole('button', { name: '2 条排队消息' })
    await expect(header).toHaveAttribute('aria-expanded', 'false', { timeout: 30_000 })
    await expect(dock.locator('li')).toHaveCount(0)
    await header.click()
    await expect(dock.locator('li')).toHaveCount(2)
    await expect(dock.locator('li').nth(0)).toContainText('queued A')
    await expect(dock.locator('li').nth(1)).toContainText('queued B')

    // Steer removes both durable next-turn occurrences in order. Held model
    // turns admit the steering for their next step but never produce answers.
    await page.locator('#composerInput').focus()
    await page.keyboard.press('Control+Enter')
    await expect(dock).toHaveCount(0, { timeout: 30_000 })
    await expect.poll(() => provider.heldTurnCount(), { timeout: 30_000 }).toBe(1)
    await expect(page.locator('#convScroll')).not.toContainText('queued B followed')
  } finally {
    test.info().attach('host-stderr', { body: host.stderr() || '<empty>', contentType: 'text/plain' })
    await host.stop()
    await provider.stop()
  }
})

test('queue shows pre-admission feedback and restores a rejected message', async ({ page }) => {
  const provider = await startMockProvider({ holdRequests: true })
  const host = await bootWebHost({ env: { DEEPSEEK_API_KEY: 'e2e-key', DEEPSEEK_BASE_URL: provider.baseUrl } })
  try {
    await page.goto(host.authenticatedUrl)
    await page.locator('#brandNewSession').click()
    await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')
    await page.locator('#composerInput').fill('start the held turn')
    await page.locator('#sendBtn').click()
    await expect.poll(() => provider.heldTurnCount(), { timeout: 30_000 }).toBe(1)
    let release = (): void => {}
    await page.route('**/api/session/prompt*', async (route) => {
      await new Promise<void>((resolve) => {
        release = () => { resolve() }
      })
      await route.continue()
    })
    await page.locator('#composerInput').fill('pending queued text')
    await page.locator('#sendBtn').click()
    await expect(page.locator('[data-submission-echo]')).toContainText('pending queued text', { timeout: 30_000 })
    await expect(page.locator('[data-submission-echo]').getByRole('status')).toHaveText('发送中…', { timeout: 30_000 })
    release()
    await expect(page.locator('[data-queue-dock]')).toContainText('pending queued text', { timeout: 30_000 })
    await page.unrouteAll()

    await page.route('**/api/session/prompt*', (route) => {
      const request = route.request().postDataJSON() as { rpcId: string }
      return route.fulfill({
        status: 200,
        contentType: 'application/json',
        body: JSON.stringify({ type: 'server-response', rpcId: request.rpcId,
          result: { ok: false, error: { code: 'gateway/bad-request', message: 'intentional refusal', details: {} } } }),
      })
    })
    await page.locator('#composerInput').fill('rejected text')
    await page.locator('#sendBtn').click()
    await expect(page.locator('#composerInput')).toHaveText('rejected text', { timeout: 30_000 })
    await expect(page.locator('.searchStatus')).toContainText('gateway/bad-request')
    await page.unrouteAll()
  } finally {
    await host.stop()
    await provider.stop()
  }
})
