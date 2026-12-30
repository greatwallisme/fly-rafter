// Fly Rafter PTC child runtime asset: the shared scoped-REPL evaluation
// loop for temporary and retained Node processes (dsh
// `ptc-runtime-node/src/process.ts` and `worker.ts` behavior).

{
  const nativeConsole = globalThis.console
  const STARTUP_ENVIRONMENT_NAMES = new Set(['PATH', 'PATHEXT', 'SYSTEMROOT', 'WINDIR', 'TEMP', 'TMP'])
  const RUNTIME_WARNINGS = new Set([
    'vm.USE_MAIN_CONTEXT_DEFAULT_LOADER is an experimental feature and might change at any time',
    'stripTypeScriptTypes is an experimental feature and might change at any time',
  ])

  function filterWarnings(state) {
    if (typeof state.emitWarning !== 'function') return
    const original = state.emitWarning
    state.emitWarning = function (warning, ...rest) {
      const message = typeof warning === 'string' ? warning : warning instanceof Error ? warning.message : undefined
      if (message !== undefined && RUNTIME_WARNINGS.has(message)) return
      Reflect.apply(original, this, [warning, ...rest])
    }
  }

  function clearEnv(state) {
    for (const key of Object.keys(state.env)) {
      if (!STARTUP_ENVIRONMENT_NAMES.has(key.toUpperCase())) Reflect.deleteProperty(state.env, key)
    }
    state.env = Object.create(null)
    const module = process.getBuiltinModule('node:module')
    if (typeof module?.syncBuiltinESMExports === 'function') module.syncBuiltinESMExports()
  }

  async function runScopedMain(stream, maxMessageBytes, processState, persistent) {
    if (!Number.isSafeInteger(maxMessageBytes) || maxMessageBytes <= 0 || maxMessageBytes > 0xffff_ffff) {
      throw new Error('invalid control message limit')
    }
    clearEnv(processState)
    filterWarnings(processState)
    const { AsyncLocalStorage } = process.getBuiltinModule('node:async_hooks')
    const context = new AsyncLocalStorage()
    const channelState = { terminalSent: false, closed: false }
    let closedResolve
    const closed = new Promise((resolve) => { closedResolve = resolve })
    const pending = new Map()
    const nextId = { value: 1 }
    const errors = new Map()
    const errorLookup = { get: (name) => errors.get(name)?.constructor }
    const images = new WeakMap()
    const inspections = new WeakMap()
    let evaluator
    let current
    const pendingAsyncErrors = []
    let pendingAsyncBytes = 0
    const maxPendingAsyncBytes = Math.min(maxMessageBytes, 4096)
    const idleErrorPrefix = '[background async error] '
    const recordIdleAsyncError = (error) => {
      const budget = maxPendingAsyncBytes - pendingAsyncBytes - 64
      if (budget <= 0) return
      const detail = Ptc.prepareException(error, budget).error?.message ?? 'background async error'
      const line = `${idleErrorPrefix}${detail}\n`
      pendingAsyncBytes += Buffer.byteLength(line, 'utf8')
      pendingAsyncErrors.push(line)
    }

    class Image {
      constructor() { throw new Error('Images are created by image-producing tools') }
      [Ptc.INSPECT_CUSTOM](_depth, options) {
        collectImage(this, options)
        return this
      }
    }

    const decodeImage = (wire) => {
      const image = Object.create(Image.prototype)
      for (const key of ['attachmentId', 'path', 'width', 'height']) {
        const descriptor = Object.create(null)
        descriptor.enumerable = true
        descriptor.value = wire[key]
        Object.defineProperty(image, key, descriptor)
      }
      Object.freeze(image)
      images.set(image, wire.id)
      return image
    }
    const isImage = (value) => images.has(value)

    const sendPayload = (payload) => {
      if (channelState.closed) return
      const evaluation = current
      if (persistent) {
        if (!evaluation) return
        void channel.send({ id: evaluation.id, payload }).catch(() => {
          channelState.closed = true
          channelState.terminalSent = true
          processState.exitCode = 1
          channel.close()
          closedResolve()
        })
      } else {
        if (payload.type === 'done') channelState.terminalSent = true
        void channel.send(payload).catch(() => {
          channelState.closed = true
          channelState.terminalSent = true
          processState.exitCode = 1
          channel.close()
          closedResolve()
        })
      }
    }

    const logSink = {
      get overflowed() { return context.getStore()?.logs.overflowed ?? true },
      push(text) {
        const evaluation = context.getStore()
        if (evaluation && evaluation.active && !evaluation.revoked) evaluation.logs.push(text)
      },
    }
    const imageSink = (id) => {
      const evaluation = context.getStore()
      if (evaluation && evaluation.active && !evaluation.revoked && !evaluation.logs.overflowed) {
        sendPayload({ type: 'image', id })
      }
    }
    const { inspect: programInspect, collectImage } = Ptc.makeInspect(logSink, images, imageSink, inspections)
    Ptc.captureStreamWrites(logSink, processState.stdout)
    Ptc.captureStreamWrites(logSink, processState.stderr)

    const port = {
      postMessage(payload) {
        const evaluation = context.getStore()
        if (!evaluation || !evaluation.active) throw new Error('PTC evaluation has ended')
        if (evaluation.revoked) throw new Error('PTC evaluation canceled')
        if (persistent) {
          void channel.send({ id: evaluation.id, payload }).catch(() => {
            channelState.closed = true
            channel.close()
            closedResolve()
          })
        } else {
          sendPayload(payload)
        }
      },
      on(_event, listener) { replyListeners.push(listener) },
    }
    const replyListeners = []
    Ptc.wireReplies(port, pending, decodeImage, inspections, isImage)

    const handleAsyncFailure = (error) => {
      const active = context.getStore()
      if (active?.active) {
        active.finish(Ptc.prepareException(error, active.maxOutputBytes - 2))
      } else if (active?.reusable) {
        recordIdleAsyncError(error)
      } else if (current?.active) {
        current.finish(Ptc.prepareException(error, current.maxOutputBytes - 2))
      } else {
        recordIdleAsyncError(error)
      }
    }
    processState.on?.('unhandledRejection', handleAsyncFailure)
    processState.on?.('uncaughtException', handleAsyncFailure)

    const finishEvaluation = (evaluation, result) => {
      if (!evaluation.active) return
      evaluation.active = false
      for (const call of pending.values()) call.reject(new Error('PTC evaluation ended before the binding completed'))
      pending.clear()
      const payload = { type: 'done', ...result }
      if (persistent) {
        void channel.send({ id: evaluation.id, payload }).catch(() => {
          channelState.closed = true
          channel.close()
          closedResolve()
        })
      } else {
        sendPayload(payload)
      }
    }

    const updateBindings = (data) => {
      for (const namespace of data.namespaces) {
        const descriptor = namespace.errorClass
        if (!descriptor) { errors.delete(namespace.global); continue }
        const previous = errors.get(namespace.global)
        if (previous?.name === descriptor.name && previous?.memberNameProperty === descriptor.memberNameProperty) continue
        const constructor = Ptc.makeBindingErrorClass(descriptor)
        errors.set(namespace.global, { name: descriptor.name, memberNameProperty: descriptor.memberNameProperty, constructor })
      }
      const namespaces = Ptc.makeNamespaces(data, port, pending, nextId, errorLookup, inspections, decodeImage, isImage)
      for (const [index, namespace] of data.namespaces.entries()) {
        Object.defineProperty(evaluator.globals, namespace.global, { configurable: true, enumerable: true, value: namespaces[index] })
        if (namespace.errorClass) {
          Object.defineProperty(evaluator.globals, namespace.errorClass.name, {
            configurable: true,
            enumerable: true,
            value: errorLookup.get(namespace.global),
          })
        }
      }
    }

    const evaluate = (evaluation, cwd, data) => {
      context.run(evaluation, async () => {
        try {
          processState.chdir(cwd)
          if (evaluator === undefined) {
            evaluator = Ptc.createScopedReplEvaluator({
              reportError: (error) => {
                const active = context.getStore()
                if (active?.active && error) active.finish(Ptc.prepareException(error, active.maxOutputBytes - 2))
              },
              disableNodeApi: data.disableNodeApi === true,
            })
            if (!data.disableNodeApi) {
              Object.defineProperty(evaluator.globals, 'process', { configurable: true, writable: true, value: processState })
            }
            Object.defineProperty(evaluator.globals, 'inspect', { configurable: true, enumerable: true, value: programInspect })
            Object.defineProperty(evaluator.globals, 'Image', { configurable: true, enumerable: true, value: Image })
            Object.defineProperty(evaluator.globals, 'console', { configurable: true, enumerable: true, writable: true, value: nativeConsole })
          }
          updateBindings(data)
          let code
          try {
            code = await Ptc.stripProgram(data.code)
          } catch (error) {
            evaluation.finish({ error: { kind: 'exception', message: error instanceof Error ? error.message : String(error) } })
            return
          }
          const format = data.programFormat ?? 'scoped-repl'
          if (format === 'function-body') {
            code = `await (async () => {\n${code}\n})()`
          } else if (format !== 'scoped-repl') {
            throw new Error(`ptc-runtime-node: unsupported program format ${JSON.stringify(format)}`)
          }
          if (!evaluation.active) return
          evaluator.evaluate(code, (result) => {
            if (!evaluation.active) return
            if (result.ok) {
              evaluation.finish(data.discardCompletion === true
                ? {}
                : Ptc.prepareCompletion(result.value, data.maxOutputBytes - 2, data.maxOutputBytes))
            } else {
              evaluation.finish(Ptc.prepareException(result.error, data.maxOutputBytes - 2))
            }
          })
        } catch (error) {
          if (evaluation.active) evaluation.finish(Ptc.prepareException(error, data.maxOutputBytes - 2))
        }
      })
    }

    const receive = (message) => {
      if (message === null || typeof message !== 'object') return
      if (message.type === 'reply') {
        for (const listener of replyListeners) listener(message)
        return
      }
      if (message.type === 'discard-output' || message.type === 'discardOutput') {
        current?.logs.discard()
        return
      }
      if (message.type === 'revoke') {
        const evaluation = current
        if (evaluation?.active) {
          evaluation.revoked = true
          for (const call of pending.values()) call.reject(new Error('PTC evaluation canceled'))
          pending.clear()
        }
        return
      }
      if (!persistent) {
        if (message.type !== 'boot' || current?.active) return
        const data = message.data
        const logs = new Ptc.LogBuffer(data.maxOutputBytes,
          (text) => sendPayload({ type: 'log', text }),
          () => sendPayload({ type: 'output-limit' }))
        const evaluation = {
          logs,
          maxOutputBytes: data.maxOutputBytes,
          active: true,
          reusable: false,
          finish(result) { finishEvaluation(evaluation, result) },
        }
        current = evaluation
        evaluate(evaluation, processState.cwd(), data)
        return
      }
      if (message.type !== 'run') return
      if (current?.active) {
        channel.close()
        closedResolve()
        return
      }
      const { id, data } = message
      const logs = new Ptc.LogBuffer(data.maxOutputBytes,
        (text) => sendPayload({ type: 'log', text }),
        () => sendPayload({ type: 'output-limit' }))
      const evaluation = {
        id,
        logs,
        maxOutputBytes: data.maxOutputBytes,
        active: true,
        reusable: data.retainsState === true,
        finish(result) { finishEvaluation(evaluation, result) },
      }
      for (const line of pendingAsyncErrors.splice(0)) logs.push(line)
      pendingAsyncBytes = 0
      current = evaluation
      evaluate(evaluation, message.cwd, data)
    }

    const channel = new Ptc.JsonChannel(stream, maxMessageBytes, receive, (error, kind) => {
      if (kind === 'protocol' || current?.active) processState.exitCode = 1
      if (current) current.active = false
      channelState.closed = true
      channelState.terminalSent = true
      closedResolve()
    })
    stream.once('close', () => closedResolve())

    try {
      await channel.send({ type: 'ready', version: 6 })
      await closed
    } finally {
      processState.off?.('unhandledRejection', handleAsyncFailure)
      processState.off?.('uncaughtException', handleAsyncFailure)
      evaluator?.close()
      channel.close()
      context.disable()
    }
  }

  Ptc.runScopedMain = runScopedMain
}
