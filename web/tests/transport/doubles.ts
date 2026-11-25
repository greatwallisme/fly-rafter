/** Fake fetch/fake WebSocket doubles shared by the transport behavior tests. */

/** Recording WebSocket double: a scripted event pump with a send log. */
export class FakeWebSocket {
  static instances: FakeWebSocket[] = []
  readonly url: string
  readyState = 0 // CONNECTING
  sent: string[] = []
  closed: { code?: number, reason?: string } | null = null
  private readonly listeners = new Map<string, Array<(event: unknown) => void>>()

  constructor(url: string) {
    this.url = url
    FakeWebSocket.instances.push(this)
  }

  static reset(): void {
    FakeWebSocket.instances = []
  }

  /** The latest instance (each test opens one client). */
  static get current(): FakeWebSocket {
    const last = FakeWebSocket.instances.at(-1)
    if (last === undefined) throw new Error('no fake WebSocket opened')
    return last
  }

  send(data: string): void {
    if (this.readyState !== 1) throw new Error('fake WebSocket is not open')
    this.sent.push(data)
  }

  close(code?: number, reason?: string): void {
    if (this.readyState >= 2) return
    this.readyState = 3
    this.closed = { code, reason }
    this.emit('close', {})
  }

  addEventListener(event: string, listener: (event: unknown) => void): void {
    const list = this.listeners.get(event)
    if (list === undefined) this.listeners.set(event, [listener])
    else list.push(listener)
  }

  removeEventListener(event: string, listener: (event: unknown) => void): void {
    const list = this.listeners.get(event)
    if (list === undefined) return
    const index = list.indexOf(listener)
    if (index >= 0) list.splice(index, 1)
  }

  /** Test pump: transition to open and deliver the open event. */
  serverOpen(): void {
    this.readyState = 1
    this.emit('open', {})
  }

  /** Test pump: deliver one text message. */
  serverMessage(data: unknown): void {
    this.emit('message', { data })
  }

  /** Test pump: deliver an error event. */
  serverError(): void {
    this.emit('error', {})
  }

  private emit(event: string, payload: unknown): void {
    for (const listener of [...(this.listeners.get(event) ?? [])]) listener(payload)
  }
}

/** Recorded unary call: the envelope the transport posted. */
export interface RecordedCall {
  readonly route: string
  readonly init: RequestInit
}

/** Build a fetch double: records every call, answers from the scripted queue. */
export function fakeFetch(script: Array<(call: RecordedCall) => Response | Promise<Response>>) {
  const calls: RecordedCall[] = []
  let index = 0
  const impl = async (input: string | URL, init: RequestInit): Promise<Response> => {
    const call = { route: String(input), init }
    calls.push(call)
    const step = script.at(index)
    index += 1
    if (step === undefined) throw new Error(`fake fetch ran out of scripted responses (call ${String(calls.length)}: ${call.route})`)
    return await step(call)
  }
  return { impl, calls }
}

export function jsonResponse(body: unknown, status = 200, contentType = 'application/json'): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    headers: new Map([['content-type', contentType]]),
    json: async () => body,
  } as unknown as Response
}

export function multipartResponse(metadata: unknown, parts: Record<string, Blob>): Response {
  const formData = new FormData()
  formData.append('metadata', JSON.stringify(metadata))
  for (const [name, blob] of Object.entries(parts)) formData.append(name, blob)
  return {
    ok: true,
    status: 200,
    headers: new Map([['content-type', 'multipart/form-data']]),
    formData: async () => formData,
  } as unknown as Response
}

/** Install the doubles on globalThis; returns the restore function. */
export function installDoubles(fetchImpl: (input: string | URL, init: RequestInit) => Promise<Response>): () => void {
  const savedFetch = globalThis.fetch
  const savedWebSocket = globalThis.WebSocket
  FakeWebSocket.instances = []
  globalThis.fetch = fetchImpl as typeof globalThis.fetch
  globalThis.WebSocket = FakeWebSocket as unknown as typeof WebSocket
  return () => {
    globalThis.fetch = savedFetch
    globalThis.WebSocket = savedWebSocket
    FakeWebSocket.instances = []
  }
}

/** Flush pending microtasks/timers until the predicate holds or the budget runs out. */
export function until(predicate: () => boolean, budgetMs = 2000, label = 'predicate'): Promise<void> {
  const deadline = Date.now() + budgetMs
  return new Promise((resolve, reject) => {
    const poll = (): void => {
      if (predicate()) {
        resolve()
        return
      }
      if (Date.now() > deadline) {
        reject(new Error(`until: budget of ${String(budgetMs)}ms exhausted for ${label}`))
        return
      }
      setTimeout(poll, 5)
    }
    poll()
  })
}

/** Advance time by awaiting one macrotask turn (fake timers do the stepping). */
export async function tick(times = 1): Promise<void> {
  for (let i = 0; i < times; i += 1) await new Promise(resolve => setTimeout(resolve, 0))
}
