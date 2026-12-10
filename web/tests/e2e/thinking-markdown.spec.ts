/**
 * LEDGER thinking-markdown through a real browser: a reasoning block's text is
 * secondary Markdown — after the reader opens the turn-process fold, the
 * reasoning summary renders structure (emphasis, lists), not raw tokens.
 *
 * The scripted SSE streams a thinking block whose body is Markdown; the fold
 * must expose it through the same renderer family as answers. An
 * existence-only check on `.reasoningRoot` would pass even if the body were a
 * plain-text dump — here the claim is the rendered structure itself.
 */

import { expect, test } from './fixtures/shell'
import { bootTurnHost, sendPrompt } from './fixtures/turn'

const THINKING_BODY = [
  'first assess **the shape** of the request:',
  '',
  '- check the budget',
  '- check the deadline',
].join('\n')

test('thinking markdown: the reasoning fold renders secondary Markdown structure', async ({ page }) => {
  // A thinking block followed by the answer (the default script's shape, with
  // a richer reasoning body streamed inline).
  const answer = 'settled answer body'
  const sse = [
    ': ping',
    '',
    'event: message_start',
    'data: {"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":1}}}',
    '',
    'event: content_block_start',
    'data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}',
    '',
    `data: {"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":${JSON.stringify(THINKING_BODY)}}}`,
    '',
    'event: content_block_stop',
    'data: {"type":"content_block_stop","index":0}',
    '',
    'event: content_block_start',
    'data: {"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}',
    '',
    `data: {"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":${JSON.stringify(answer)}}}`,
    '',
    'event: content_block_stop',
    'data: {"type":"content_block_stop","index":1}',
    '',
    'event: message_delta',
    'data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":9}}',
    '',
    'event: message_stop',
    'data: {"type":"message_stop"}',
    '',
    '',
  ].join('\n')
  const { host, provider } = await bootTurnHost({ sse })
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.locator('#brandNewSession').click()
    await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')
    await sendPrompt(page, 'think then answer', answer)

    // The reasoning hides inside the fold until the reader opens it.
    const scroll = page.locator('#convScroll')
    const control = scroll.locator('.turnProcessControl').last()
    await expect(control).toContainText('已完成', { timeout: 30_000 })
    await expect(scroll.locator('.reasoningRoot')).toHaveCount(0)
    await control.click()

    const reasoning = scroll.locator('.reasoningRoot').last()
    await expect(reasoning).toBeVisible({ timeout: 15_000 })
    // The secondary Markdown rendered structure: bold text and a two-item list
    // inside the reasoning body (not literal `**` tokens).
    await expect(reasoning.locator('strong')).toContainText('the shape')
    await expect(reasoning.locator('ul li')).toHaveCount(2)
    await expect(reasoning).not.toContainText('**the shape**')
  } finally {
    await host.stop()
    await provider.stop()
  }
})