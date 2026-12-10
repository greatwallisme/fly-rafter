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
 * The first turn of a tool round: one `tool_use` block naming `bash` with a
 * description the Tool card renders as its summary, and stop_reason `tool_use`.
 */
export const TOOL_USE_SSE = [
  ': ping',
  '',
  'event: message_start',
  'data: {"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":1}}}',
  '',
  'event: content_block_start',
  'data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_e2e_bash","name":"bash","input":{}}}',
  '',
  'event: content_block_delta',
  'data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\\"command\\":\\"echo E2E_TOOL_CARD\\",\\"description\\":\\"Render the bash tool card\\"}"}}',
  '',
  'event: content_block_stop',
  'data: {"type":"content_block_stop","index":0}',
  '',
  'event: message_delta',
  'data: {"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":9}}',
  '',
  'event: message_stop',
  'data: {"type":"message_stop"}',
  '',
  '',
].join('\n')

/** The answer turn that closes a tool round (served after the tool result). */
export const TOOL_ANSWER_SSE = [
  ': ping',
  '',
  'event: message_start',
  'data: {"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":1}}}',
  '',
  'event: content_block_start',
  'data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}',
  '',
  'event: content_block_delta',
  'data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"tool round complete"}}',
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

/**
 * The first turn of a skill round: one `tool_use` naming `skill` with its name
 * argument. A skill load needs no approval (it reads skill files), so the call
 * executes and settles under the web default preset, exercising the real
 * dispatch → keyed-row → rendered-card path end to end.
 */
export const SKILL_USE_SSE = [
  ': ping',
  '',
  'event: message_start',
  'data: {"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":1}}}',
  '',
  'event: content_block_start',
  'data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_e2e_skill","name":"skill","input":{}}}',
  '',
  'event: content_block_delta',
  'data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\\"name\\":\\"pdf-export\\"}"}}',
  '',
  'event: content_block_stop',
  'data: {"type":"content_block_stop","index":0}',
  '',
  'event: message_delta',
  'data: {"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":9}}',
  '',
  'event: message_stop',
  'data: {"type":"message_stop"}',
  '',
  '',
].join('\n')

/**
 * The first turn of a read round: one `tool_use` naming `read` with the repo
 * README as `file_path` (the host's cwd is the repo root, so a relative path
 * resolves). A read is a non-escalating fs tool: it executes and settles
 * without approval under the web default preset, exercising the real dispatch
 * → persisted `meta` → structured read card → `ReadBlock` path.
 */
export const READ_USE_SSE = [
  ': ping',
  '',
  'event: message_start',
  'data: {"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":1}}}',
  '',
  'event: content_block_start',
  'data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_e2e_read","name":"read","input":{}}}',
  '',
  'event: content_block_delta',
  'data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\\"file_path\\":\\"README.md\\"}"}}',
  '',
  'event: content_block_stop',
  'data: {"type":"content_block_stop","index":0}',
  '',
  'event: message_delta',
  'data: {"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":9}}',
  '',
  'event: message_stop',
  'data: {"type":"message_stop"}',
  '',
  '',
].join('\n')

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
  /** How many conversation-turn requests this provider is currently holding
   * open (the `holdRequests` arm). The title request never counts. */
  heldTurnCount(): number
  stop(): Promise<void>
}

/** Extra knobs for the scripted provider. */
export interface MockProviderOptions {
  /** The turn SSE body to serve; defaults to the built-in script. */
  readonly sse?: string
  /**
   * A per-turn SSE sequence: request N serves `turnSses[N]` (the last entry
   * repeats). Overrides `sse`. Used to script a tool round — a first turn that
   * emits a `tool_use` block, then a turn that answers the tool result.
   */
  readonly turnSses?: readonly string[]
  /**
   * Hold every turn request open until the client aborts (the
   * interrupted-turn script: the turn is live and cancellable, and it never
   * settles on its own). The `sse`/`turnSses` bodies are ignored while held;
   * the provider counts the held turn like any other.
   */
  readonly holdRequests?: boolean
  /**
   * Fail every conversation-turn request with this HTTP status (the
   * error-arm script: the adapter surfaces the provider failure and the turn
   * ends `error`). The title request keeps its own rejection.
   */
  readonly failTurnStatus?: number
}

/**
 * Whether one captured request body is the auxiliary title request.
 *
 * The discriminator is the title request's SYSTEM prompt line, never the body
 * bytes as a whole: the conversation turn's own system prompt is the identity
 * line only and never names the title task, while a title request (whose input
 * embeds a full conversation transcript under its user text) always carries
 * that line. A substring test over the whole body (e.g. `session-title`)
 * misclassifies the conversation turn whenever any user text mentions the
 * title face — which silently turned a cancelled live turn into an HTTP 400
 * and recorded the durable `turn/end` as `error` instead of `aborted`.
 */
function isTitleRequest(body: string): boolean {
  return body.includes('Create a concise title for an AI coding-assistant session')
}

/**
 * Starts the provider.
 *
 * @returns the live provider handle.
 */
export function startMockProvider(options: MockProviderOptions = {}): Promise<MockProvider> {
  const sse = options.sse ?? TURN_SSE
  const turnSses = options.turnSses
  const holdRequests = options.holdRequests === true
  const failTurnStatus = options.failTurnStatus
  let turns = 0
  let heldTurns = 0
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
      if (holdRequests) {
        // The interrupted-turn arm: never settle. The client's own cancel
        // aborts the upstream call, which closes this socket for us.
        turns += 1
        heldTurns += 1
        response.writeHead(200, {
          'content-type': 'text/event-stream',
          connection: 'close',
        })
        response.on('close', () => { heldTurns -= 1 })
        return
      }
      if (failTurnStatus !== undefined) {
        // The error arm: a provider failure the adapter must classify and
        // surface; a JSON error body names the detail.
        turns += 1
        response.writeHead(failTurnStatus, {
          'content-type': 'application/json',
          connection: 'close',
        })
        response.end(JSON.stringify({
          type: 'error', error: { type: 'invalid_request_error', message: 'provider exploded' },
        }))
        return
      }
      // The sequence index reads the CURRENT count (0-based) and increments
      // after: request N must serve `turnSses[N]`, or a two-turn script
      // (tool_use first, answer second) plays out of order.
      const body = turnSses === undefined
        ? sse
        : turnSses[Math.min(turns, turnSses.length - 1)] ?? sse
      turns += 1
      response.writeHead(200, {
        'content-type': 'text/event-stream',
        connection: 'close',
      })
      response.end(body)
    })
  })
  return new Promise((resolve, reject) => {
    server.once('error', reject)
    server.listen(0, '127.0.0.1', () => {
      const address = server.address() as AddressInfo
      resolve({
        baseUrl: `http://127.0.0.1:${address.port}`,
        turnCount: () => turns,
        heldTurnCount: () => heldTurns,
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
