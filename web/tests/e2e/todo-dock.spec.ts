import { expect, test } from './fixtures/shell'
import { bootWebHost } from './fixtures/host'
import { startMockProvider, TOOL_ANSWER_SSE } from './fixtures/provider'
import { callApi } from './fixtures/api'
import { stat } from 'node:fs/promises'
import { mkdtempSync, mkdirSync, rmSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

function todoSse(id: string, todos: readonly { content: string, status: string }[]): string {
  const payload = (data: Record<string, unknown>): string => `data: ${JSON.stringify({ type: data.type, ...data })}`
  return [
    ': ping', '',
    'event: message_start',
    payload({ type: 'message_start', message: { usage: { input_tokens: 5, output_tokens: 1 } } }), '',
    'event: content_block_start',
    payload({ type: 'content_block_start', index: 0,
      content_block: { type: 'tool_use', id, name: 'todo_write', input: {} } }), '',
    'event: content_block_delta',
    payload({ type: 'content_block_delta', index: 0,
      delta: { type: 'input_json_delta', partial_json: JSON.stringify({ todos }) } }), '',
    'event: content_block_stop',
    payload({ type: 'content_block_stop', index: 0 }), '',
    'event: message_delta',
    payload({ type: 'message_delta', delta: { stop_reason: 'tool_use' }, usage: { output_tokens: 9 } }), '',
    'event: message_stop',
    payload({ type: 'message_stop' }), '', '',
  ].join('\n')
}

async function readLogs(directory: string): Promise<unknown[]> {
  const fs = await import('node:fs/promises')
  const files = await fs.readdir(directory)
  const sessions = await fs.readdir(`${directory}/${files[0]}`)
  const bytes = await fs.readFile(`${directory}/${files[0]}/${sessions[0]}/session.v4.jsonl.zstd`)
  const { zstdDecompressSync } = process.getBuiltinModule('node:zlib')
  const text = zstdDecompressSync(bytes).toString('utf8')
  return text.split('\n').filter(line => line.includes('"type"')).flatMap(line => (JSON.parse(line) as { type?: unknown }).type === 'session' ? [] : [JSON.parse(line) as unknown])
}

test('todo dock follows real writes and tool cards compare their predecessor', async ({ page }) => {
  const provider = await startMockProvider({
    turnSses: [
      todoSse('todo-initial', [{ content: 'Inspect the reference', status: 'in_progress' }, { content: 'Build the panel', status: 'pending' }]),
      TOOL_ANSWER_SSE,
      todoSse('todo-updated', [{ content: 'Inspect the reference', status: 'completed' }, { content: 'Build the panel', status: 'in_progress' }]),
      TOOL_ANSWER_SSE,
    ],
  })
  const log = mkdtempSync('/tmp/todo-dock-')
  const host = await bootWebHost({
    env: { DEEPSEEK_API_KEY: 'e2e-key', DEEPSEEK_BASE_URL: provider.baseUrl, FR_SESSIONS_ROOT: log },
  })
  try {
    await page.goto(host.authenticatedUrl)
    await page.locator('#brandNewSession').click()
    await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')
    const send = async (text: string): Promise<void> => {
      await page.locator('#composerInput').fill(text)
      await page.locator('#sendBtn').click()
      await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true', { timeout: 30_000 })
    }
    await send('Make the first plan')
    await expect(page.locator('#convScroll')).toContainText('tool round complete', { timeout: 30_000 })
    const projectionList = await callApi(page, 'session/list', {})
    const id = projectionList.ok ? (projectionList.value as { items: { sessionId: string }[] }).items[0]?.sessionId : undefined
    await test.info().attach('session-list', { body: JSON.stringify(projectionList), contentType: 'application/json' })
    const projections = await callApi(page, 'session/projections', { sessionId: id })
    await test.info().attach('session-projections', { body: JSON.stringify(projections), contentType: 'application/json' })
    expect(projections).toMatchObject({ ok: true, value: { values: { todos: [
      { content: 'Inspect the reference', status: 'in_progress' },
      { content: 'Build the panel', status: 'pending' },
    ] } } })
    const dock = page.getByTestId('todo-panel')
    await expect(dock).toHaveAttribute('aria-label', '任务', { timeout: 60_000 })
    await expect(dock).toContainText('1 进行中')
    await expect(dock.locator('button')).toHaveAttribute('aria-expanded', 'false')
    await dock.locator('button').click()
    await expect(dock.getByRole('listitem')).toHaveCount(2)
    const firstProcess = page.getByRole('button', { name: /^已完成/, exact: false }).last()
    await expect(firstProcess).toHaveAttribute('aria-expanded', 'false')
    await firstProcess.click()
    const card = page.locator('.flowItem.toolRoot').last()
    await expect(card).toContainText('更新任务清单', { timeout: 30_000 })
    await card.getByRole('button').first().click()
    await expect(card).toContainText('首次记录')

    await send('Update the first plan')
    await expect(page.locator('#convScroll')).toContainText('tool round complete', { timeout: 30_000 })
    await expect.poll(async () => callApi(page, 'session/projections', { sessionId: id }), { timeout: 30_000 }).toMatchObject({
      ok: true, value: { values: { todos: [
        { content: 'Inspect the reference', status: 'completed' },
        { content: 'Build the panel', status: 'in_progress' },
      ] } },
    })
    const secondProcess = page.getByRole('button', { name: /^已完成/, exact: false }).last()
    await expect(secondProcess).toHaveAttribute('aria-expanded', 'false')
    await secondProcess.click()
    await expect(secondProcess).toHaveAttribute('aria-expanded', 'true')
    const secondCard = page.locator('.flowItem.toolRoot').last()
    await expect(secondCard).toContainText('更新任务清单', { timeout: 60_000 })
    await expect(dock).toContainText('1 已完成', { timeout: 30_000 })
    await expect(dock.getByRole('listitem').nth(0)).toHaveAttribute('data-status', 'completed')
    await expect(secondCard).toContainText('更新 2')
    await secondCard.getByRole('button').first().click()
    await expect(secondCard).toContainText('与上次清单相比')
    await expect(secondCard).toContainText('Inspect the reference')
    await expect(secondCard).toContainText('进行中 → 已完成')
    await expect(secondCard.getByRole('button', { name: '查看', exact: true })).toBeVisible()
    const toolA11y = await secondCard.ariaSnapshot()
    const shots = fileURLToPath(new URL('../../tmp/fr-shots', import.meta.url))
    mkdirSync(shots, { recursive: true })
    await page.screenshot({ path: `${shots}/todo-dock.png`, fullPage: true })
    await page.setViewportSize({ width: 390, height: 844 })
    await expect.poll(() => page.evaluate(() => document.documentElement.clientWidth)).toBe(390)
    await page.screenshot({ path: `${shots}/todo-dock-mobile.png`, fullPage: true })
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(390)
    await expect(page.locator('.centerCol')).toHaveJSProperty('clientWidth', 334)
    expect(await page.locator('.centerCol').evaluate(node => node.getBoundingClientRect().width)).toBeGreaterThan(320)
    await expect(page.locator('.userBubble').last()).toBeInViewport()

    // Read through the page's own RPC and archive this replace-pass evidence.
    const list = await callApi(page, 'session/list', {})
    expect(list.ok, JSON.stringify(list)).toBe(true)
    expect(provider.turnCount()).toBe(4)
    expect(await stat(log)).toBeTruthy()
    await test.info().attach('tool-card-a11y', { body: toolA11y, contentType: 'text/yaml' })
    const a11y = await dock.ariaSnapshot()
    await test.info().attach('a11y', { body: JSON.stringify(a11y), contentType: 'application/json' })
  } finally {
    test.info().attach('host-stderr', { body: host.stderr() || '<empty>', contentType: 'text/plain' })
    await host.stop()
    try {
      const events = await readLogs(log)
      expect(events.map(value => (value as { type: string }).type)).toEqual(expect.arrayContaining(['todo/write', 'tool/call', 'tool/result']))
      await test.info().attach('todo-evidence', { body: JSON.stringify(events, null, 2), contentType: 'application/json' })
    } finally {
      rmSync(log, { recursive: true, force: true })
      await provider.stop()
    }
  }
})
