/**
 * The center panels (Plugins / Automation) through a real browser (LEDGER
 * B2-B5). These are dsh's sibling first-level pages: each draws one centred
 * content column on the shared frame and a head row whose title is left and
 * whose creation control is right.
 *
 * The walkthrough's D37/D38/D39/D40 claims (a full-width plugins column, an
 * off-centre automation empty group, a split title/button) conflict with dsh's
 * own source (`PluginManagerPage.module.css .page`, `TaskManagerPage.module.css
 * .pageContent`/`.pageHeading`); this case measures the real geometry so the
 * claims are settled against the build, not the screenshot.
 */

import { expect, test } from './fixtures/shell'
import { bootWebHost } from './fixtures/host'

test('center pages: plugins and automation draw dsh\'s centred column and head row', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 })
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await expect(page.locator('#composerInput')).toBeVisible()

    // Plugins: a centred 960px column, not a full-width panel (D37).
    await page.getByRole('button', { name: '插件' }).first().click()
    const plugins = page.locator('[data-testid="plugins-page"]')
    await expect(plugins).toBeVisible({ timeout: 30_000 })
    // A centred column narrower than the centre region, exactly dsh's 960px cap.
    const centre = page.locator('.centerCol')
    const pageBox = (await plugins.boundingBox())!
    const centreBox = (await centre.boundingBox())!
    expect(pageBox.width).toBe(960)
    expect(pageBox.width).toBeLessThan(centreBox.width)
    // dsh `.cardIcon`: the built-in row's glyph is a 48px hairline box.
    const iconBox = (await plugins.locator('.pluginsGlyphBadge').first().boundingBox())!
    expect(Math.round(iconBox.width)).toBe(48)
    // Centred within the centre region, allowing the stable scrollbar gutter's
    // reservation (the column is `margin: 0 auto` inside a `scrollbar-gutter:
    // stable` scroller, dsh's own shape), which offsets it a few px.
    const leftGap = pageBox.x - centreBox.x
    const rightGap = centreBox.x + centreBox.width - (pageBox.x + pageBox.width)
    expect(Math.abs(leftGap - rightGap)).toBeLessThanOrEqual(16)

    // Automation: the same centred column, its title and New control on one
    // head row (title left, control right) rather than a split stack (D40).
    await page.getByRole('button', { name: '自动化任务' }).first().click()
    const automation = page.locator('[data-testid="automation-page"]')
    await expect(automation).toBeVisible({ timeout: 30_000 })
    const autoBox = (await automation.boundingBox())!
    expect(autoBox.width).toBe(960)
    const heading = page.locator('.automationHeading')
    const title = page.locator('.automationHeadingTitle')
    const newButton = page.locator('.automationNew')
    const headingBox = (await heading.boundingBox())!
    const titleBox = (await title.boundingBox())!
    const newBox = (await newButton.boundingBox())!
    // Same row (vertical centres within a few px) and the control right of the
    // title, near the heading's right edge.
    expect(Math.abs((titleBox.y + titleBox.height / 2) - (newBox.y + newBox.height / 2))).toBeLessThanOrEqual(8)
    expect(newBox.x).toBeGreaterThan(titleBox.x + titleBox.width)
    expect(Math.abs((newBox.x + newBox.width) - (headingBox.x + headingBox.width))).toBeLessThanOrEqual(4)
  } finally {
    await host.stop()
  }
})
