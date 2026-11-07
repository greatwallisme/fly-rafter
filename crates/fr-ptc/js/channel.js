// Fly Rafter PTC child runtime asset: length-prefixed JSON transport
// with bounded input and queued writes (dsh
// `@deepseek-ai/dsh-ptc-runtime-node/src/channel.ts` 1:1 hand port,
// frame validation, queued-byte accounting, and message texts
// verbatim).

{
  const intrinsicBufferFrom = Buffer.from
  const intrinsicBufferAlloc = Buffer.alloc
  const intrinsicBufferAllocUnsafe = Buffer.allocUnsafe
  const intrinsicTextDecoder = TextDecoder
  const intrinsicJsonStringify = JSON.stringify
  const intrinsicJsonParse = JSON.parse

  // One co-shipped process channel; the consumer owns frame validation
  // and terminal outcomes (dsh `JsonChannel`, channel.ts lines 15-140).
  class JsonChannel {
    constructor(stream, maxBytes, receive, failure) {
      this.stream = stream
      this.maxBytes = maxBytes
      this.receive = receive
      this.failure = failure
      this.header = intrinsicBufferAlloc(4)
      this.headerBytes = 0
      this.payload = undefined
      this.payloadBytes = 0
      this.queuedBytes = 0
      this.closed = false
      this.writes = new Set()

      this.onError = (error) => {
        this.finishWrites(error)
        if (!this.closed) this.failure(error, 'io')
      }
      this.onClose = () => { this.finishWrites(new Error('control channel closed during a write')) }
      this.onEnd = () => { if (!this.closed) this.failure(new Error('control channel ended before the program settled'), 'io') }
      this.onData = (chunk) => {
        if (this.closed) return
        try {
          let offset = 0
          // receive can synchronously close the channel while
          // dispatching a preceding frame.
          while (offset < chunk.length && !this.closed) {
            if (this.payload === undefined) {
              const bytes = Math.min(4 - this.headerBytes, chunk.length - offset)
              chunk.copy(this.header, this.headerBytes, offset, offset + bytes)
              this.headerBytes += bytes
              offset += bytes
              if (this.headerBytes !== 4) continue
              const length = this.header.readUInt32BE(0)
              if (length === 0 || length > this.maxBytes) throw new Error(`control frame exceeds ${this.maxBytes} bytes or is empty`)
              this.payload = intrinsicBufferAllocUnsafe(length)
              this.payloadBytes = 0
              this.headerBytes = 0
            }
            const bytes = Math.min(this.payload.length - this.payloadBytes, chunk.length - offset)
            chunk.copy(this.payload, this.payloadBytes, offset, offset + bytes)
            this.payloadBytes += bytes
            offset += bytes
            if (this.payloadBytes !== this.payload.length) continue
            const frame = this.payload
            this.payload = undefined
            this.payloadBytes = 0
            this.receive(
              intrinsicJsonParse(new intrinsicTextDecoder('utf-8', { fatal: true }).decode(frame)),
              frame.length,
            )
          }
        } catch (error) {
          this.failure(error instanceof Error ? error : new Error(String(error)), 'protocol')
        }
      }

      stream.on('data', this.onData)
      stream.on('error', this.onError)
      stream.on('end', this.onEnd)
      stream.on('close', this.onClose)
    }

    // Submit a bounded frame immediately and await the stream's write
    // receipt (dsh `send`, channel.ts lines 85-121).
    send(message) {
      if (this.closed) return Promise.reject(new Error('control channel is closed'))
      const size = Ptc.jsonValueBytesUpTo(message, this.maxBytes)
      if (size === undefined || this.queuedBytes + size > this.maxBytes) {
        return Promise.reject(new Error(`control output exceeds ${this.maxBytes} queued bytes`))
      }
      const body = intrinsicBufferFrom(intrinsicJsonStringify(message), 'utf8')
      const header = intrinsicBufferAlloc(4)
      header.writeUInt32BE(body.length)
      this.queuedBytes += body.length
      let completionResolve
      let completionReject
      const promise = new Promise((resolve, reject) => {
        completionResolve = resolve
        completionReject = reject
      })
      const write = {
        promise,
        finish: (error) => {
          if (!this.writes.delete(write)) return
          this.queuedBytes -= body.length
          if (error) completionReject(error)
          else completionResolve()
        },
      }
      this.writes.add(write)
      try {
        // Writable preserves frame order; a Promise queue would delay
        // logs behind a model hot loop.
        this.stream.cork()
        this.stream.write(header)
        this.stream.write(body, (error) => { write.finish(error ?? undefined) })
        this.stream.uncork()
      } catch (error) {
        write.finish(error instanceof Error ? error : new Error(String(error)))
      }
      return promise
    }

    finishWrites(error) {
      for (const write of this.writes) write.finish(error)
    }

    // Stop reads and close the owned endpoint; pending writes reject on
    // closure (dsh `close`, channel.ts lines 127-136).
    close() {
      if (this.closed) return
      this.closed = true
      this.payload = undefined
      this.finishWrites(new Error('control channel is closed'))
      this.stream.off('data', this.onData)
      this.stream.off('end', this.onEnd)
      this.stream.destroy()
    }

    // Wait for accepted writes to finish or fail (dsh `drain`,
    // channel.ts line 139).
    async drain() {
      await Promise.allSettled([...this.writes].map((write) => write.promise))
    }
  }

  Ptc.JsonChannel = JsonChannel
}
