import { expect, test } from './fixtures/shell'
import { bootTurnHost, sendPrompt } from './fixtures/turn'
import { turnSseOf } from './fixtures/provider'

// dsh markdown-cjk-strong / math-rendering / markdown-wide-table: structure
// and geometry stay correct at the boundaries, not just on trivial Markdown.
test('markdown boundaries: CJK emphasis, KaTeX, and a wide table retains an operable scrollport', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 720 })
  const answer = [
    '中文，**粗体中文**结尾。',
    '',
    'Display math:',
    '',
    '$$\\int_0^1 x^2\\,dx = \\frac{1}{3}$$',
    '',
    '| alpha | other | third | reason |',
    '| --- | --- | --- | --- |',
    '| alpha | beta | gamma | this-is-an-intentionally-long-unbroken-token-that-must-scroll-rather-than-crush-the-column |',
  ].join('\n')
  const { host, provider } = await bootTurnHost({ sse: turnSseOf(answer) })
  try {
    await page.goto(host.authenticatedUrl)
    await page.locator('#brandNewSession').click()
    await sendPrompt(page, 'render markdown boundaries', 'alpha',)
    const body = page.locator('#convScroll .assistantBody').last()
    await expect(body.locator('strong')).toHaveText('粗体中文')
    await expect(body.locator('.katex-display .katex')).toHaveCount(1)
    await expect(body.locator('.katex-error')).toHaveCount(0)
    const table = body.locator('table')
    await expect(table.locator('tbody td').first()).toHaveText('alpha')
    const wrapper = table.locator('..')
    const geometry = await wrapper.evaluate((element) => ({
      client: element.clientWidth,
      scroll: element.scrollWidth,
      overflow: getComputedStyle(element).overflowX,
    }))
    expect(geometry.scroll).toBeGreaterThan(geometry.client)
    expect(['auto', 'scroll', 'hidden']).toContain(geometry.overflow)
    await wrapper.hover()
    const interactable = await wrapper.evaluate(element => getComputedStyle(element).overflowX)
    expect(['auto', 'scroll']).toContain(interactable)
    const before = await wrapper.evaluate((element) => element.scrollLeft)
    await wrapper.evaluate((element) => { element.scrollLeft = element.scrollWidth })
    await expect.poll(() => wrapper.evaluate((element) => element.scrollLeft)).toBeGreaterThan(before)
    expect(provider.turnCount()).toBe(1)
  } finally {
    await host.stop()
    await provider.stop()
  }
})
