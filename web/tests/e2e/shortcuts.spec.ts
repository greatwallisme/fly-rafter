/** C9: the real browser command registry, local preference store and dsh modal. */
import { expect, test } from './fixtures/shell'
import { bootWebHost } from './fixtures/host'

test('C9: Mod+/ opens a single reference with effective bindings; editing persists', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await expect(page.getByRole('dialog', { name: '快捷键' })).toHaveCount(0)
    await page.keyboard.press('Control+/')
    const dialog = page.getByRole('dialog', { name: '快捷键' })
    await expect(dialog).toBeVisible()
    expect(await page.getByRole('dialog', { name: '快捷键' }).count()).toBe(1)
    await expect(dialog.getByRole('listitem').filter({ hasText: '新会话' })).toBeVisible()
    await expect(dialog.getByRole('button', { name: '恢复全部默认' })).toBeDisabled()
    await expect(dialog.getByRole('searchbox', { name: '搜索快捷键' })).toBeFocused()

    await page.getByRole('button', { name: '修改新会话快捷键' }).click()
    await page.getByRole('button', { name: '按下快捷键' }).press('Control+Shift+.')
    await expect(dialog.getByRole('button', { name: '修改新会话快捷键' })).toBeVisible()
    await expect(dialog.getByRole('button', { name: '恢复全部默认' })).toBeEnabled()
    const document = await page.evaluate(() => JSON.parse(localStorage.getItem('dsh.keybindings.v1') ?? '{}'))
    expect(document['profiles']['web:linux']['session.new']).toEqual({ code: 'Period', modifiers: ['control', 'shift'] })
    await page.reload()
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.keyboard.press('Control+Shift+.')
    await expect(page.locator('#sessionList .sessionRow')).toHaveCount(1, { timeout: 30_000 })
    const previous = await page.locator('#sessionList .sessionRow').count()
    await page.keyboard.press('Control+/')
    await expect(dialog.getByRole('listitem').filter({ hasText: '新会话' })).toBeVisible()
    await page.getByRole('button', { name: '修改新会话快捷键' }).click()
    await page.getByRole('button', { name: '移除' }).click()
    await page.keyboard.press('Control+Shift+.')
    expect(await page.locator('#sessionList .sessionRow').count()).toBe(previous)
  } finally {
    await host.stop()
  }
})

test('C9: settings entry shares the dialog and Mod+/ works inside settings', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.getByRole('button', { name: '更多' }).click()
    await page.getByRole('menuitem', { name: '设置' }).click()
    await page.getByRole('tab', { name: '快捷键' }).click()
    await page.getByRole('button', { name: '编辑快捷键' }).click()
    const dialog = page.getByRole('dialog', { name: '快捷键' })
    await expect(dialog).toBeVisible()
    await expect(dialog.getByRole('button', { name: '修改新会话快捷键' })).toBeVisible()
    await page.getByRole('button', { name: '关闭快捷键' }).click()
    await expect(dialog).toHaveCount(0)
    await expect(page.getByTestId('settings-overlay')).toBeVisible()
    await page.keyboard.press('Control+/')
    await expect(dialog).toBeVisible()
    expect(await dialog.evaluate(element => {
      const rect = element.getBoundingClientRect()
      return document.elementFromPoint(rect.left + rect.width / 2, rect.top + 24)?.closest('[role="dialog"]') === element
    })).toBe(true)
    expect(await dialog.count()).toBe(1)
    await dialog.screenshot({ path: 'tmp/fr-shots/shortcuts-reference.png' })
  } finally {
    await host.stop()
  }
})
