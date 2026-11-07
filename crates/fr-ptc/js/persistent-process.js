// Fly Rafter PTC child runtime asset: the in-memory Node REPL serving
// sequential evaluations until the owning host closes the control
// channel (dsh
// `@deepseek-ai/dsh-ptc-runtime-node/src/persistent-process.ts` 1:1
// hand port). `AsyncLocalStorage`, `start` (node:repl), and
// `PassThrough`/`Writable` (node:stream) arrive from the bundle header
// imports.
//
// Decision D1 (2026-11-07, user ruling 1A): the dsh host strips every
// evaluation before the run frame (persistent.ts line 342); this child
// strips each evaluation itself, immediately before the REPL
// `{`-prefix rule and `repl.eval`, so the wire `code` field carries raw
// TypeScript exactly like the per-call boot frame.

{
  // Serve sequential evaluations until the owning host closes the
  // control channel (dsh `runPersistentMain`,
  // persistent-process.ts lines 34-136).
  async function runPersistentMain(stream, maxMessageBytes, processState) {
    if (!Number.isSafeInteger(maxMessageBytes) || maxMessageBytes <= 0 || maxMessageBytes > 0xffff_ffff) {
      throw new Error('invalid control message limit')
    }
    Ptc.clearProgramEnvironment(processState)
    const context = new AsyncLocalStorage()
    let closedResolve
    const closed = new Promise((resolve) => { closedResolve = resolve })
    const pending = new Map()
    const nextId = { value: 1 }
    const errors = new Map()
    const errorLookup = { get: (name) => errors.get(name)?.constructor }
    const replies = []
    const input = new PassThrough()
    const output = new Writable({
      write(chunk, _encoding, callback) {
        const current = context.getStore()
        const message = chunk.toString().trim()
        if (current?.active && message) current.finish(Ptc.prepareException(message, current.logs.remainingOutputBytes(), current.maxOutputBytes))
        callback()
      },
    })
    const repl = start({ input, output, terminal: false, prompt: '', useGlobal: false, ignoreUndefined: true })
    // Interactive result setters print notices; program assignments
    // use ordinary retained globals.
    for (const name of ['_', '_error']) {
      Object.defineProperty(repl.context, name, { configurable: true, enumerable: true, writable: true, value: undefined })
    }
    let current
    const send = (id, payload) => {
      channel.send({ id, payload }).catch(() => { channel.close(); closedResolve() })
    }
    const port = {
      postMessage(payload) {
        const evaluation = context.getStore()
        if (!evaluation?.active) throw new Error('PTC evaluation has ended; call this function from a new run_code evaluation')
        send(evaluation.id, payload)
      },
      on(_event, listener) { replies.push(listener) },
    }
    Ptc.wireReplies(port, pending)
    const logSink = { push(text) { const evaluation = context.getStore(); if (evaluation?.active) evaluation.logs.push(text) } }
    repl.context.console = Ptc.makeConsoleShim(logSink)
    Object.defineProperty(repl.context, 'process', { configurable: true, enumerable: true, writable: true, value: processState })
    Ptc.captureStreamWrites(logSink, processState.stdout)
    Ptc.captureStreamWrites(logSink, processState.stderr)
    const channel = new Ptc.JsonChannel(stream, maxMessageBytes, (raw) => {
      // The host owns these frames. Model-written traffic is validated
      // on the host.
      const message = raw
      if (message.type === 'reply') {
        for (const listener of replies) listener(message)
        return
      }
      if (current?.active) { channel.close(); closedResolve(); return }
      const { id, data } = message
      const logs = new Ptc.LogBuffer(data.maxOutputBytes, (text) => { send(id, { type: 'log', text }) }, () => { send(id, { type: 'output-limit' }) })
      const evaluation = {
        id, logs, maxOutputBytes: data.maxOutputBytes, active: true,
        finish(result) {
          if (!evaluation.active) return
          evaluation.active = false
          for (const call of pending.values()) call.reject(new Error('PTC evaluation ended before the binding completed'))
          pending.clear()
          send(id, { type: 'done', ...result })
        },
      }
      current = evaluation
      context.run(evaluation, () => {
        try {
          processState.chdir(message.cwd)
          for (const namespace of data.namespaces) {
            const descriptor = namespace.errorClass
            if (!descriptor) { errors.delete(namespace.global); continue }
            const previous = errors.get(namespace.global)
            if (previous?.name === descriptor.name && previous?.memberNameProperty === descriptor.memberNameProperty) continue
            const constructor = Ptc.makeBindingErrorClass(descriptor)
            errors.set(namespace.global, { name: descriptor.name, memberNameProperty: descriptor.memberNameProperty, constructor })
          }
          const namespaces = Ptc.makeNamespaces(data, port, pending, nextId, errorLookup)
          for (const [index, namespace] of data.namespaces.entries()) {
            Object.defineProperty(repl.context, namespace.global, { configurable: true, value: namespaces[index] })
            if (namespace.errorClass) {
              Object.defineProperty(repl.context, namespace.errorClass.name, { configurable: true, value: errorLookup.get(namespace.global) })
            }
          }
          // D1 child-side strip, then the REPL's leading-brace rule on
          // the stripped source (the dsh host-side strip relocated
          // here): a strip failure settles the evaluation as its
          // `exception` done frame.
          Ptc.stripProgram(data.code).then((stripped) => {
            const program = stripped.trimStart().startsWith('{') ? `;${stripped}` : stripped
            repl.eval(`${program}\n`, repl.context, 'ptc-repl', (error, value) => {
              evaluation.finish(error
                ? Ptc.prepareException(error, logs.remainingOutputBytes(), data.maxOutputBytes)
                : Ptc.prepareCompletion(value, logs.remainingOutputBytes(), data.maxOutputBytes))
            })
          }, (error) => {
            evaluation.finish({ error: { kind: 'exception', message: error instanceof Error ? error.message : String(error) } })
          })
        } catch (error) {
          evaluation.finish(Ptc.prepareException(error, logs.remainingOutputBytes(), data.maxOutputBytes))
        }
      })
    }, () => { channel.close(); closedResolve() })
    stream.once('close', () => { closedResolve() })
    try {
      await channel.send({ type: 'ready' })
      await closed
    } finally {
      if (current) current.active = false
      repl.close()
      input.destroy()
      output.destroy()
      channel.close()
      context.disable()
    }
  }

  Ptc.runPersistentMain = runPersistentMain
}
