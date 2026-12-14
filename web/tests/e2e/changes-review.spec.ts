import { expect, test } from './fixtures/shell'
import { bootWebHost } from './fixtures/host'
import { startMockProvider, TOOL_ANSWER_SSE } from './fixtures/provider'
import { execFileSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

function toolSse(name: string, input: Record<string, unknown>): string {
  const payload = (data: Record<string, unknown>): string => `data: ${JSON.stringify(data)}`
  return [
    payload({ type: 'message_start', message: { usage: { input_tokens: 5, output_tokens: 1 } } }), '',
    payload({ type: 'content_block_start', index: 0, content_block: { type: 'tool_use', id: 'write-change', name, input: {} } }), '',
    payload({ type: 'content_block_delta', index: 0, delta: { type: 'input_json_delta', partial_json: JSON.stringify(input) } }), '',
    payload({ type: 'content_block_stop', index: 0 }), '',
    payload({ type: 'message_delta', delta: { stop_reason: 'tool_use' }, usage: { output_tokens: 9 } }), '',
    payload({ type: 'message_stop' }), '', '',
  ].join('\n')
}

test('K7 changed-file cards open the real comparison, selector, tools and original file', async ({ page }) => {
  const cwd = mkdtempSync('/tmp/fr-changes-review-')
  execFileSync('git', ['init', '-q'], { cwd })
  execFileSync('git', ['config', 'user.email', 'e2e@example.invalid'], { cwd })
  execFileSync('git', ['config', 'user.name', 'E2E'], { cwd })
  writeFileSync(`${cwd}/alpha.txt`, 'old line\nsecond line\n')
  writeFileSync(`${cwd}/beta.txt`, 'old beta\nsecond beta\n')
  execFileSync('git', ['add', '.'], { cwd })
  execFileSync('git', ['commit', '-qm', 'initial fixture'], { cwd })
  const change = toolSse('bash', { description: 'Edit comparison fixtures', command: "printf 'first line\\nsecond line\\n' > alpha.txt; printf 'new beta\\nsecond beta\\n' > beta.txt" })
  const provider = await startMockProvider({ turnSses: [change, TOOL_ANSWER_SSE] })
  const host = await bootWebHost({ cwd, env: { DEEPSEEK_API_KEY: 'e2e-key', DEEPSEEK_BASE_URL: provider.baseUrl } })
  try {
    await page.setViewportSize({ width: 1500, height: 900 })
    await page.goto(host.authenticatedUrl)
    await page.locator('#brandNewSession').click()
    await expect(page.locator('button.add')).toBeVisible({ timeout: 30_000 })
    await page.locator('#composerInput').fill('Create alpha')
    await page.locator('#sendBtn').click()
    await expect(page.locator('#convScroll')).toContainText('tool round complete', { timeout: 30_000 })
    const card = page.locator('[data-changed-files]')
    await expect(card).toContainText('alpha.txt', { timeout: 30_000 })
    await expect(card).toContainText('beta.txt')
    await expect(page.locator('[data-changes-hover-preview]')).toHaveCount(0)
    const firstFile = card.getByRole('button', { name: '查看 alpha.txt 的改动' })
    await firstFile.hover()
    await expect(page.locator('[data-changes-hover-preview]')).toContainText('first line', { timeout: 30_000 })
    await card.getByRole('button').first().click()
    const review = page.locator('[data-changes-review]')
    await expect(review).toHaveAttribute('data-review-state', 'ready')
    await expect(review.locator('[data-review-view]')).toHaveAttribute('data-review-view', 'split')
    await expect(review.locator('[data-diff-note="metadata"]')).toHaveCount(0)
    await expect(review.locator('[data-diff-side="right"]').first()).toContainText('first line')
    await expect(review.locator('[data-diff-side="left"]').first()).toContainText('old line')
    await review.locator('[data-review-tool="wrap"]').click()
    await expect(review.locator('[data-review-view]')).toHaveAttribute('data-review-wrap', 'true')
    await review.locator('[data-review-tool="split"]').click()
    await expect(review.locator('[data-review-view]')).toHaveAttribute('data-review-view', 'unified')
    await review.getByRole('button', { name: '选择要查看的文件' }).click()
    await page.getByRole('menuitem', { name: /beta.txt/ }).click()
    await expect(review.locator('[data-review-file]')).toHaveAttribute('data-review-file', 'beta.txt')
    await expect(review.locator('[data-diff-line="del"]').first()).toContainText('old beta')
    await review.locator('[data-review-tool="open-file"]').click()
    await expect(page.locator('[data-right-dock-document]')).toBeVisible()
    await page.locator('[data-right-dock-document]').evaluate(node => { node.scrollTop = 0 })
    const shots = fileURLToPath(new URL('../../tmp/fr-shots', import.meta.url))
    mkdirSync(shots, { recursive: true })
    await page.getByRole('tab', { name: /第 1 轮改动/ }).click()
    await expect(review).toBeVisible()
    await expect(review.locator('[data-review-file]')).toHaveAttribute('data-review-file', 'beta.txt')
    await expect(review.locator('[data-diff-line="del"]').first()).toContainText('old beta')
    await expect(review.locator('[data-review-view]')).toHaveAttribute('data-review-view', 'unified')
    await expect(review.locator('[data-review-view]')).toHaveAttribute('data-review-wrap', 'true')
    await expect(review.locator('[data-diff-line="del"]').first()).toBeVisible()
    await review.evaluate(node => { node.scrollLeft = 0 })
    const openFileButton = review.locator('[data-review-tool="open-file"]')
    await expect(openFileButton).toBeInViewport()
    await openFileButton.click()
    await expect(page.locator('[data-right-dock-document]')).toBeVisible()
    await page.locator('[data-right-dock-document]').evaluate(node => { node.scrollTop = 0 })
    await page.getByRole('tab', { name: /第 1 轮改动/ }).click()
    await expect(review.locator('[data-review-file]')).toHaveAttribute('data-review-file', 'beta.txt')
    await expect(openFileButton).toBeInViewport()
    await card.getByRole('button', { name: '查看 alpha.txt 的改动' }).click()
    await expect(review.locator('[data-review-file]')).toHaveAttribute('data-review-file', 'alpha.txt')
    await expect(review.locator('[data-diff-line="del"]').first()).toContainText('old line')
    await expect(review.locator('[data-diff-line="add"]').first()).toContainText('first line')
    await review.screenshot({ path: `${shots}/changes-review.png` })
    await page.setViewportSize({ width: 390, height: 844 })
    await expect(page.locator('#rightDock')).toHaveCSS('position', 'fixed')
    await expect(page.locator('#rightDock')).toHaveCSS('width', '390px')
    await expect(review.getByRole('button', { name: '左右对比' })).toBeInViewport()
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(390)
  } finally {
    test.info().attach('host-stderr', { body: host.stderr() || '<empty>', contentType: 'text/plain' })
    await host.stop()
    rmSync(cwd, { recursive: true, force: true })
    await provider.stop()
  }
})
