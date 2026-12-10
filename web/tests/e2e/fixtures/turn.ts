/**
 * Start a real turn against the scripted provider through the visible UI.
 * Settles on the supplied response text, not merely the active conversation.
 */
import { expect, type Page } from '@playwright/test'
import { bootWebHost } from './host'
import { startMockProvider, type MockProviderOptions } from './provider'
import type { WebHost } from './host'

export interface TurnHost {
  readonly host: WebHost
  readonly provider: Awaited<ReturnType<typeof startMockProvider>>
}

export async function bootTurnHost(options: MockProviderOptions = {}): Promise<TurnHost> {
  const provider = await startMockProvider(options)
  const host = await bootWebHost({
    env: { DEEPSEEK_API_KEY: 'e2e-key', DEEPSEEK_BASE_URL: provider.baseUrl },
  })
  return { host, provider }
}

export async function sendPrompt(page: Page, text: string, answer: string): Promise<void> {
  await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true', { timeout: 30_000 })
  await page.locator('#composerInput').fill(text)
  await expect(page.locator('#sendBtn')).toBeEnabled({ timeout: 30_000 })
  await page.locator('#sendBtn').click()
  await expect(page.locator('#convScroll .assistantBody').last()).toContainText(answer, { timeout: 90_000 })
  await expect(page.locator('#convScroll .turnProcessControl').last()).toContainText('已完成', { timeout: 30_000 })
}
