/**
 * A scripted Messages provider: the deepseek adapter's POST lands here and the
 * turn streams the scripted SSE. The auxiliary title request is answered with
 * a rejection (every session carries the title face), so the script is consumed
 * by the real turn only — the `fr/tests/headless_run.rs` `MockMessages`
 * discipline, ported to the browser lane.
 */

import { createServer, type Server, type ServerResponse } from 'node:http'
import type { AddressInfo } from 'node:net'

/** The scripted turn: a thinking block, then the answer text. */
export const TURN_SSE = [
  ': ping',
  '',
  'event: message_start',
  'data: {"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":1}}}',
  '',
  'event: content_block_start',
  'data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}',
  '',
  'event: content_block_delta',
  'data: {"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"pondering"}}',
  '',
  'event: content_block_stop',
  'data: {"type":"content_block_stop","index":0}',
  '',
  'event: content_block_start',
  'data: {"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}',
  '',
  'event: content_block_delta',
  'data: {"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"mocked answer"}}',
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

/** The title-rejection body: the title face errors, its record stays logged. */
export const TITLE_REJECTION = 'HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n'

/**
 * A one-text-block turn whose answer is `answer` (so a test can stream Markdown
 * and assert the rendered elements). The reasoning block is omitted so the
 * assertion targets the answer body alone.
 * @param answer - the answer text streamed as the sole text block.
 * @returns the SSE body the deepseek adapter replays.
 */
export function turnSseOf(answer: string): string {
  const escaped = JSON.stringify(answer)
  return [
    ': ping',
    '',
    'event: message_start',
    'data: {"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":1}}}',
    '',
    'event: content_block_start',
    'data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}',
    '',
    'event: content_block_delta',
    `data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":${escaped}}}`,
    '',
    'event: content_block_stop',
    'data: {"type":"content_block_stop","index":0}',
    '',
    'event: message_delta',
    'data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":9}}',
    '',
    'event: message_stop',
    'data: {"type":"message_stop"}',
    '',
    '',
  ].join('\n')
}

/** One running scripted provider. */
export interface MockProvider {
  /** The base URL the host's adapter must point at. */
  readonly baseUrl: string
  /** How many real turn requests the provider served. */
  turnCount(): number
  stop(): Promise<void>
}

/** Extra knobs for the scripted provider. */
export interface MockProviderOptions {
  /** The turn SSE body to serve; defaults to the built-in script. */
  readonly sse?: string
}

/** Whether one captured request head is the auxiliary title request. */
function isTitleRequest(head: string): boolean {
  return (
    head.includes('"purpose":"session-title"') ||
    head.includes('Create a concise title for an AI coding-assistant session')
  )
}

/**
 * Starts the provider.
 *
 * @returns the live provider handle.
 */
export function startMockProvider(options: MockProviderOptions = {}): Promise<MockProvider> {
  const sse = options.sse ?? TURN_SSE
  let turns = 0
  const server: Server = createServer((request, response: ServerResponse) => {
    let buffered = ''
    request.setEncoding('utf8')
    request.on('data', (chunk: string) => {
      buffered += chunk
    })
    request.on('end', () => {
      if (isTitleRequest(buffered)) {
        response.writeHead(400, { connection: 'close' })
        response.end()
        return
      }
      turns += 1
      response.writeHead(200, {
        'content-type': 'text/event-stream',
        connection: 'close',
      })
      response.end(sse)
    })
  })
  return new Promise((resolve, reject) => {
    server.once('error', reject)
    server.listen(0, '127.0.0.1', () => {
      const address = server.address() as AddressInfo
      resolve({
        baseUrl: `http://127.0.0.1:${address.port}`,
        turnCount: () => turns,
        stop: () =>
          new Promise<void>((done) => {
            server.close(() => {
              done()
            })
          }),
      })
    })
  })
}
