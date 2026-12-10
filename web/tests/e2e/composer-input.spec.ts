import { expect, test } from './fixtures/shell'
import { bootWebHost } from './fixtures/host'
import { bootTurnHost } from './fixtures/turn'
import { turnSseOf } from './fixtures/provider'

// dsh composer-placeholder / composer-shortcuts: each key changes or preserves
// real editor state, with zero provider calls emitted accidentally.
test('composer input: whitespace gates sending and application Enter chords preserve the draft', async ({ page }) => {
  const { host, provider } = await bootTurnHost({ sse: turnSseOf('MOCK_SUBMITTED') })
  try {
    await page.goto(host.authenticatedUrl)
    await page.locator('#brandNewSession').click()
    const input = page.getByRole('textbox', { name: '消息输入' })
    const send = page.getByRole('button', { name: '发送消息' })
    await expect(input).toHaveAttribute('contenteditable', 'true')
    await expect(page.locator('#composerPlaceholder')).toBeVisible()
    await expect(send).toBeDisabled()

    await input.fill('   ')
    await expect(page.locator('#composerPlaceholder')).toBeHidden()
    await expect(send).toBeDisabled()
    await input.press('Enter')
    await expect.poll(() => input.evaluate((element) => element.textContent)).toBe('   ')
    await input.fill('')
    await expect(page.locator('#composerPlaceholder')).toBeVisible()

    await input.fill('draft body')
    for (const chord of ['Alt+Enter', 'Meta+Alt+Enter', 'Control+Alt+Enter', 'Control+Meta+Enter', 'Meta+Shift+Enter', 'Control+Shift+Enter']) {
      await input.press(chord)
      await expect.poll(() => input.evaluate((element) => element.textContent)).toBe('draft body')
    }
    await input.press('Shift+Enter')
    await input.type('second line')
    await expect.poll(() => input.evaluate(element => (element as HTMLElement).innerText)).toBe('draft body\nsecond line')
    await expect(send).toBeEnabled()

    await input.press('ControlOrMeta+KeyA')
    await input.press('Backspace')
    await input.type('IME draft')

    await input.evaluate((element) => {
      element.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }))
    })
    await input.press('Enter')
    await expect(input).toHaveText('IME draft')
    await input.evaluate((element) => {
      element.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true }))
    })
    await input.evaluate(element => {
      const before = new InputEvent('beforeinput', { inputType: 'insertCompositionText', data: null, bubbles: true, cancelable: true })
      element.dispatchEvent(before)
    })
    await expect(input).not.toHaveAttribute('data-composer-composing', '')
    await input.evaluate(() => new Promise<void>(resolve => { queueMicrotask(resolve) }))
    await input.press('Enter')
    await expect(input).toHaveText('')
    await expect(page.locator('#convScroll .assistantBody')).toContainText('MOCK_SUBMITTED')
    expect(provider.turnCount()).toBe(1)
  } finally {
    await host.stop()
    await provider.stop()
  }
})

test('composer input: fourteen-line drafts use one scrollport and reveal the typed caret', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await page.locator('#brandNewSession').click()
    const input = page.getByRole('textbox', { name: '消息输入' })
    const draft = Array.from({ length: 20 }, (_, index) => `draft line ${index + 1}`).join('\n')
    await expect(input).toHaveAttribute('contenteditable', 'true')
    await input.fill(draft)
    await expect(input).toHaveText(draft)
    const scroll = page.locator('[data-input-scroll]')
    expect(await scroll.evaluate(element => element.scrollHeight > element.clientHeight)).toBe(true)
    expect(Math.round(await scroll.evaluate(element => element.clientHeight / 24))).toBe(14)
    expect(await input.evaluate(element => element.scrollHeight - element.clientHeight)).toBe(0)
    await scroll.evaluate(element => { element.scrollTop = 0 })
    await input.press('ControlOrMeta+End')
    await page.keyboard.type(' typed-at-end')
    await expect.poll(() => scroll.evaluate(element => element.scrollTop)).toBeGreaterThan(0)
    await expect(input).toContainText('typed-at-end')
  } finally {
    await host.stop()
  }
})

test('sidebar: rail search expands the column and focuses its filter; global new-session shortcut creates a session', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.locator('#sidebarToggle').click()
    await expect(page.locator('#sidebarRoot')).toHaveClass(/collapsed/)
    await expect(page.getByRole('button', { name: '搜索会话' })).toBeVisible()
    await page.getByRole('button', { name: '搜索会话' }).click()
    await expect(page.locator('#sidebarRoot')).not.toHaveClass(/collapsed/)
    const input = page.locator('.searchInput')
    await expect(input).toBeVisible()
    await expect(input).toBeFocused()

    const before = await page.locator('.sessionRow').count()
    await page.locator('#newSessionBtn').click()
    await expect(page.locator('.sessionRow')).toHaveCount(1, { timeout: 30_000 })
    await expect(page.locator('#convRoot')).toHaveAttribute('data-phase', 'hero')
    await expect(page.getByRole('button', { name: '视图选项' })).toBeVisible()
    await expect(page.getByRole('button', { name: '视图选项' })).toBeEnabled()
    await page.getByRole('button', { name: '视图选项' }).click()
    await page.keyboard.press('Escape')
    await page.keyboard.press('Meta+n')
    await expect(page.locator('.sessionRow')).toHaveCount(before + 1, { timeout: 30_000 })
    await expect(page.locator('#convRoot')).toHaveAttribute('data-phase', 'hero')
  } finally {
    await host.stop()
  }
})
