/**
 * The models provider card's compact shape (LEDGER D22/D31/D32/D33/D34): the
 * credential row must read as one compact line — a small secondary label with
 * a placeholder inside the input, a 32–34px input that fills the card, and a
 * single right-aligned primary/secondary action row. The tags share one
 * capsule geometry.
 *
 * Each assertion names the user-visible fact it fails on; none is an
 * element-existence check.
 */

import { expect, test } from './fixtures/shell'
import { bootWebHost } from './fixtures/host'

/** Open Settings → 模型 and return the overlay locator. */
async function openModels(page: import('@playwright/test').Page) {
  await page.getByRole('button', { name: '更多' }).click()
  await page.getByRole('menuitem', { name: '设置' }).click()
  const overlay = page.getByTestId('settings-overlay')
  await expect(overlay).toBeVisible({ timeout: 30_000 })
  await overlay.getByRole('tab', { name: '模型' }).click()
  await expect(overlay.locator('.settingsProviderCard')).toBeVisible({ timeout: 30_000 })
  return overlay
}

test('the models provider card reads as one compact credential row', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    const overlay = await openModels(page)

    // D31: the label names the field quietly; the env reference moved into the
    // input hint and help copy instead of riding the visible title.
    const label = overlay.locator('.settingsKeyLabel')
    await expect(label).toHaveText('API 密钥')
    const labelStyle = await label.evaluate((el) => {
      const style = getComputedStyle(el)
      return { fontSize: style.fontSize, fontWeight: style.fontWeight }
    })
    expect(labelStyle.fontSize).toBe('12px')
    expect(Number(labelStyle.fontWeight)).toBeLessThanOrEqual(500)

    // D22/D32: one compact input whose empty state states the env fallback —
    // not a 40px+ empty white bar.
    const input = overlay.locator('.settingsKeyInput input')
    await expect(input).toHaveAttribute('placeholder', /留空使用环境认证/)
    const inputBox = await input.boundingBox()
    const cardBox = await overlay.locator('.settingsProviderCard').first().boundingBox()
    expect(inputBox).not.toBeNull()
    expect(cardBox).not.toBeNull()
    expect(inputBox!.height).toBeGreaterThanOrEqual(30)
    expect(inputBox!.height).toBeLessThanOrEqual(36)
    // The input spans the card's content box (the card's own padding is 12px
    // a side), so the row fills the panel instead of shrinking to an inset bar.
    expect(inputBox!.width).toBeGreaterThanOrEqual(cardBox!.width - 26)

    // D33: the action row is one right-aligned line, 8px apart, with the
    // primary commit at the right edge.
    const save = overlay.getByRole('button', { name: '保存凭据' })
    const discover = overlay.getByRole('button', { name: '发现模型' })
    const remove = overlay.getByRole('button', { name: '移除凭据' })
    const [saveBox, discoverBox, removeBox] = await Promise.all([
      save.boundingBox(), discover.boundingBox(), remove.boundingBox(),
    ])
    expect(saveBox).not.toBeNull()
    expect(discoverBox).not.toBeNull()
    expect(removeBox).not.toBeNull()
    // One row: every button shares the baseline.
    expect(Math.abs(saveBox!.y - discoverBox!.y)).toBeLessThanOrEqual(1)
    expect(Math.abs(saveBox!.y - removeBox!.y)).toBeLessThanOrEqual(1)
    // 8px rhythm, primary rightmost.
    expect(saveBox!.x - (discoverBox!.x + discoverBox!.width)).toBeGreaterThanOrEqual(6)
    expect(saveBox!.x - (discoverBox!.x + discoverBox!.width)).toBeLessThanOrEqual(10)
    expect(saveBox!.x).toBeGreaterThan(removeBox!.x)

    // D34: the two state tags are one capsule system (same geometry), only
    // their palette differs.
    const activeTag = overlay.locator('.settingsProviderHead .settingsTag')
    const quietTag = overlay.locator('.settingsProviderCard .settingsTagQuiet')
    await expect(activeTag).toHaveText('已启用')
    await expect(quietTag).toHaveText(/已配置|未配置/)
    const [activeGeom, quietGeom] = await Promise.all([
      activeTag.evaluate((el) => {
        const style = getComputedStyle(el)
        return { height: (el as HTMLElement).getBoundingClientRect().height, radius: style.borderRadius, fontSize: style.fontSize }
      }),
      quietTag.evaluate((el) => {
        const style = getComputedStyle(el)
        return { height: (el as HTMLElement).getBoundingClientRect().height, radius: style.borderRadius, fontSize: style.fontSize }
      }),
    ])
    expect(Math.abs(activeGeom.height - quietGeom.height)).toBeLessThanOrEqual(1)
    expect(activeGeom.radius).toBe(quietGeom.radius)
    expect(activeGeom.fontSize).toBe(quietGeom.fontSize)
  } finally {
    await host.stop()
  }
})