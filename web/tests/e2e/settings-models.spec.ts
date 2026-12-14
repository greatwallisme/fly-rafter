/** C4: real settings/credentials/provider wiring, driven through the dsh
 * editor. Every assertion describes an outcome the user can observe or a
 * persisted document a subsequent host can consume. */
import { createServer } from 'node:http'
import { once } from 'node:events'
import { expect, test } from './fixtures/shell'
import { bootWebHost } from './fixtures/host'
import { rmSync } from 'node:fs'

async function fillCustomProvider(overlay: import('@playwright/test').Locator, id: string, name: string, url: string, protocol?: string) {
  await overlay.getByRole('button', { name: '添加模型提供商' }).click()
  await overlay.getByLabel('Provider ID').fill(id)
  await overlay.getByLabel('显示名称').fill(name)
  await overlay.getByLabel('API 地址').fill(url)
  if (protocol !== undefined) await overlay.getByLabel('API 协议').selectOption(protocol)
  await overlay.getByLabel('API 密钥').fill('sk-c4-real-secret')
}

async function openModels(page: import('@playwright/test').Page) {
  await page.getByRole('button', { name: '更多' }).click()
  await page.getByRole('menuitem', { name: '设置' }).click()
  const overlay = page.getByTestId('settings-overlay')
  await overlay.getByRole('tab', { name: '模型' }).click()
  await expect(overlay.getByRole('button', { name: '编辑 DeepSeek (deepseek-official)' })).toBeVisible({ timeout: 30_000 })
  return overlay
}

test('creates, edits and removes a custom provider with a real credential', async ({ page }) => {
  const host = await bootWebHost({ retainHome: true })
  const home = host.home
  try {
    await page.goto(host.authenticatedUrl)
    const overlay = await openModels(page)
    await overlay.getByRole('button', { name: '添加模型提供商' }).click()
    await overlay.getByLabel('Provider ID').fill('acme-gateway')
    await overlay.getByLabel('显示名称').fill('Acme Gateway')
    await overlay.getByLabel('API 地址').fill('http://127.0.0.1:4319/v1')
    await overlay.getByLabel('API 密钥').fill('sk-c4-real-secret')
    await overlay.getByRole('button', { name: '添加模型', exact: true }).click()
    await overlay.getByLabel('模型 ID').fill('acme-large')
    await Promise.all([
      page.waitForResponse(response => response.url().endsWith('/api/llm/listProviders') && response.status() === 200),
      overlay.getByRole('button', { name: '创建提供商' }).click(),
    ])
    await host.stop()
    const restarted = await bootWebHost({ retainHome: true, home })
    try {
      await page.goto(restarted.authenticatedUrl)
      const overlay = await openModels(page)
    await overlay.getByRole('button', { name: '编辑 Acme Gateway (acme-gateway)' }).click()
    await overlay.getByText('自定义设置', { exact: true }).click()
    await expect(overlay.getByLabel('模型 ID')).toHaveValue('acme-large')
    await overlay.getByLabel('模型 ID').fill('acme-xl')
    await overlay.getByRole('button', { name: '保存', exact: true }).click()
    await expect(overlay.getByRole('status').filter({ hasText: '已保存 Acme Gateway' })).toBeVisible()
    await expect(overlay.getByRole('button', { name: '编辑 Acme Gateway (acme-gateway)' })).toBeVisible()
    await overlay.getByRole('button', { name: '删除 Acme Gateway (acme-gateway)' }).click()
    const confirmation = page.getByRole('dialog', { name: '删除 Acme Gateway (acme-gateway)？' })
    await confirmation.getByRole('button', { name: '删除 Acme Gateway (acme-gateway)', exact: true }).click()
    await expect(overlay.getByRole('button', { name: '编辑 Acme Gateway (acme-gateway)' })).toBeHidden()
    expect(restarted.stderr()).not.toContain('unknown fr-llm-openai method')
    expect(restarted.stderr()).not.toContain('undeclared_dependency')
    await page.screenshot({ path: 'tmp/fr-shots/c4-provider.png' })
    } finally {
      await restarted.stop()
    }
  } finally {
    await host.stop()
    if (home !== undefined) rmSync(home, { recursive: true, force: true })
  }
})

test('creates an Anthropic provider from the endpoint listing and survives restart', async ({ page }) => {
  let seenKey = ''
  const server = createServer((request, response) => {
    seenKey = String(request.headers['x-api-key'] ?? '')
    response.writeHead(200, { 'content-type': 'application/json' })
    response.end(JSON.stringify({ data: [{ id: 'claude-c4', display_name: 'Claude C4', context_length: 200000, max_output_tokens: 8192 }] }))
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  const address = server.address()
  if (address === null || typeof address === 'string') throw new Error('server address')
  const host = await bootWebHost({ retainHome: true })
  const home = host.home
  try {
    await page.goto(host.authenticatedUrl)
    const overlay = await openModels(page)
    await fillCustomProvider(overlay, 'claude-c4-gateway', 'Claude C4 Gateway', `http://127.0.0.1:${address.port}/v1`, 'anthropic-messages')
    await overlay.getByRole('button', { name: '获取可用模型' }).click()
    const picker = page.getByRole('dialog', { name: '选择要添加的模型' })
    await expect(picker.getByText('claude-c4', { exact: true })).toBeVisible()
    await expect(picker.getByRole('checkbox')).toBeChecked()
    expect(seenKey).toBe('sk-c4-real-secret')
    await picker.getByRole('button', { name: '添加所选' }).click()
    await expect(overlay.getByLabel('模型 ID')).toHaveValue('claude-c4')
    await Promise.all([
      page.waitForResponse(response => response.url().endsWith('/api/llm/listProviders') && response.status() === 200),
      overlay.getByRole('button', { name: '创建提供商' }).click(),
    ])
    await host.stop()
    const restarted = await bootWebHost({ retainHome: true, home })
    try {
      await page.goto(restarted.authenticatedUrl)
      const next = await openModels(page)
      await next.getByRole('button', { name: '编辑 Claude C4 Gateway (claude-c4-gateway)' }).click()
      await next.getByText('自定义设置', { exact: true }).click()
      await expect(next.getByLabel('模型 ID')).toHaveValue('claude-c4')
    } finally {
      await restarted.stop()
    }
  } finally {
    await host.stop()
    server.close()
    if (home !== undefined) rmSync(home, { recursive: true, force: true })
  }
})

test('a credential failure retries only the credential after the profile committed', async ({ page }) => {
  const host = await bootWebHost()
  try {
    let credentialCalls = 0
    let mutateCalls = 0
    page.on('request', request => {
      if (request.url().endsWith('/api/settings/mutate')) mutateCalls += 1
    })
    await page.route('**/api/credentials/set', async route => {
      credentialCalls += 1
      if (credentialCalls > 1) {
        await route.continue()
        return
      }
      const body = route.request().postDataJSON() as { rpcId: string }
      await route.fulfill({
        status: 200,
        contentType: 'application/json',
        body: JSON.stringify({ type: 'server-response', rpcId: body.rpcId, result: { ok: false, error: { code: 'credentials/rejected', message: 'credential rejected', details: {} } } }),
      })
    })
    await page.goto(host.authenticatedUrl)
    const overlay = await openModels(page)
    await fillCustomProvider(overlay, 'retry-gateway', 'Retry Gateway', 'http://127.0.0.1:4319/v1')
    await overlay.getByRole('button', { name: '添加模型', exact: true }).click()
    await overlay.getByLabel('模型 ID').fill('retry-model')
    await overlay.getByRole('button', { name: '创建提供商' }).click()
    await expect(overlay.getByText('credential rejected', { exact: true })).toBeVisible()
    expect(mutateCalls).toBe(1)
    await Promise.all([
      page.waitForResponse(response => response.url().endsWith('/api/llm/listProviders') && response.status() === 200),
      overlay.getByRole('button', { name: '创建提供商' }).click(),
    ])
    expect(credentialCalls).toBe(2)
    expect(mutateCalls).toBe(1)
  } finally {
    await host.stop()
  }
})
