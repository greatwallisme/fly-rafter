// Fly Rafter PTC child runtime asset: program evaluation, output
// capture, and host binding proxies over the process channel (dsh
// `@deepseek-ai/dsh-ptc-runtime-node/src/bootstrap.ts` 1:1 hand port).
// `inspect` arrives from the bundle header import (node:util), the same
// binding the dsh module import provides.

{
  const CapturedError = Error
  const capturedObjectCreate = Object.create
  const capturedObjectDefineProperty = Object.defineProperty
  const capturedPromise = Promise
  const capturedReflectApply = Reflect.apply
  const capturedQueueMicrotask = queueMicrotask

  // Define one public binding-error field without consulting mutable
  // globals or descriptor prototypes (dsh `defineBindingErrorField`,
  // bootstrap.ts lines 15-21).
  function defineBindingErrorField(error, key, value) {
    const attributes = capturedObjectCreate(null)
    attributes.enumerable = true
    attributes.value = value
    capturedObjectDefineProperty(error, key, attributes)
  }

  // Ordered text capture under the shared outer JSON-byte budget,
  // delivered to a sink as each item lands (the real sink streams text
  // over the port eagerly, so captured output survives a mid-run
  // termination). It includes the log array syntax and string escaping
  // in its accounting; once exhausted it emits the fitting prefix and
  // reports the limit once, and the host turns that condition into an
  // explicit `output-limit` run failure (dsh `LogBuffer`, lines 47-96).
  // Explicit constructor assignment, not parameter properties: the
  // original loads under Node's native strip-only mode, which rejects
  // non-erasable syntax — the port keeps the erasable-only shape.
  class LogBuffer {
    constructor(maxBytes, sink, onLimit = () => {}) {
      this.bytes = 2 // JSON serialization of the empty logs array: []
      this.entries = 0
      this.truncated = false
      this.sink = sink
      this.onLimit = onLimit
      this.maxBytes = maxBytes
    }

    // Emit text to the sink, charging it against the budget (drops and
    // marks once exhausted) (dsh `push`, lines 64-90).
    push(text) {
      if (this.truncated) return
      const separatorBytes = this.entries > 0 ? 1 : 0
      const availableBytes = this.maxBytes - this.bytes - separatorBytes
      const stringBytes = Ptc.jsonStringBytesUpTo(text, availableBytes)
      if (stringBytes === undefined) {
        this.truncated = true
        const prefix = Ptc.truncateJsonStringBytes(text, availableBytes)
        if (prefix.length > 0) {
          const prefixBytes = Ptc.jsonStringBytesUpTo(prefix, availableBytes)
          // truncateJsonStringBytes guarantees the returned prefix fits.
          if (prefixBytes === undefined) throw new CapturedError('program output ledger produced an oversized log prefix')
          this.bytes += prefixBytes + separatorBytes
          this.entries += 1
          this.sink(prefix)
        }
        this.onLimit()
        return
      }
      this.bytes += stringBytes + separatorBytes
      this.entries += 1
      this.sink(text)
    }

    // Remaining exact JSON-byte budget for the completion value or
    // failure message (dsh `remainingOutputBytes`, lines 92-95).
    remainingOutputBytes() {
      return this.maxBytes - this.bytes
    }
  }

  // The five console methods the shim captures, in the seam's level
  // vocabulary (dsh `CONSOLE_LEVELS`, line 99).
  const CONSOLE_LEVELS = ['log', 'info', 'warn', 'error', 'debug']

  // Bounded inspect options: deep enough to be useful, bounded so a
  // pathological value cannot explode the rendering (dsh
  // `INSPECT_OPTIONS`, line 151).
  const INSPECT_OPTIONS = { depth: 4, maxArrayLength: 100, maxStringLength: 10_000 }

  // A `console` replacement whose five leveled methods render their
  // arguments `util.inspect`-style into the buffer (dsh
  // `makeConsoleShim`, lines 110-118).
  function makeConsoleShim(logs) {
    const render = (args) =>
      args.map((arg) => (typeof arg === 'string' ? arg : inspect(arg, INSPECT_OPTIONS))).join(' ')
    const shim = capturedObjectCreate(null)
    for (const level of CONSOLE_LEVELS) {
      shim[level] = (...args) => { logs.push(render(args)) }
    }
    return shim
  }

  // Redirect a stream's `write` into the log buffer so raw writes land
  // in emission order alongside console output instead of racing down a
  // pipe. It preserves Node's optional callback contract: the callback
  // runs asynchronously after admission, even when the log budget drops
  // the write (dsh `captureStreamWrites`, lines 132-148).
  function captureStreamWrites(logs, stream) {
    // The slot's VALUE is stored for restore and reassigned — never
    // invoked detached.
    const original = stream.write
    stream.write = (chunk, ...rest) => {
      logs.push(typeof chunk === 'string' ? chunk : String(chunk))
      // Node's optional-encoding shape: the callback is whichever of
      // the next two positions holds a function.
      const callback = [rest[0], rest[1]].find((arg) => typeof arg === 'function')
      if (callback) capturedQueueMicrotask(() => { callback(null) })
      return true
    }
    return () => { stream.write = original }
  }

  // Build the fixed overflow fragment without carrying rejected variable
  // bytes (dsh `outputLimit`, lines 190-193).
  function outputLimit(maxOutputBytes) {
    return { error: { kind: 'output-limit', message: `outer output exceeded ${maxOutputBytes} bytes` } }
  }

  // Admit one bounded failure message or replace it with the fixed
  // overflow diagnostic (dsh `prepareFailure`, lines 195-204).
  function prepareFailure(kind, message, remainingOutputBytes, maxOutputBytes) {
    if (Ptc.jsonStringBytesUpTo(message, remainingOutputBytes) === undefined) return outputLimit(maxOutputBytes)
    return { error: { kind, message } }
  }

  // Prepare the program's completion value for the done message: only
  // lossless JSON crosses, and a value that does not fit the remaining
  // combined outer budget reports `output-limit` (dsh
  // `prepareCompletion`, lines 164-188).
  function prepareCompletion(value, remainingOutputBytes, maxOutputBytes = remainingOutputBytes) {
    if (value === undefined) return {}
    let snapshot
    try {
      snapshot = Ptc.snapshotPtcJsonValue(value)
    } catch {
      snapshot = undefined
    }
    if (snapshot === undefined) {
      return prepareFailure(
        'invalid-output',
        'program completion must be lossless JSON',
        remainingOutputBytes,
        maxOutputBytes,
      )
    }
    if (Ptc.jsonValueBytesUpTo(snapshot, remainingOutputBytes) === undefined) {
      return outputLimit(maxOutputBytes)
    }
    return { value: Ptc.encodePtcJsonWire(snapshot) }
  }

  // Prepare a thrown program value without sending an unbounded stack
  // or string across the process channel (dsh `prepareException`, lines
  // 214-227).
  function prepareException(error, remainingOutputBytes, maxOutputBytes = remainingOutputBytes) {
    let message
    try {
      const detail = error instanceof CapturedError ? error.stack ?? error.message : error
      message = typeof detail === 'string' ? detail : String(detail)
    } catch {
      message = 'program threw an unrenderable value'
    }
    return prepareFailure('exception', message, remainingOutputBytes, maxOutputBytes)
  }

  // Materialize the real error constructor declared by one namespace
  // (dsh `makeBindingErrorClass`, lines 243-253).
  function makeBindingErrorClass(descriptor) {
    return class BindingCallError extends CapturedError {
      constructor(memberName, message) {
        super(message)
        defineBindingErrorField(this, 'name', descriptor.name)
        defineBindingErrorField(this, descriptor.memberNameProperty, memberName)
      }
    }
  }

  // Create the namespace-specific rejection for one failed binding
  // call (dsh `bindingFailure`, lines 255-258).
  function bindingFailure(errorClass, memberName, message) {
    return errorClass ? new errorClass(memberName, message) : new CapturedError(message)
  }

  // Build each declared error class once so calls and `instanceof`
  // share constructor identity (dsh `makeBindingErrorClasses`, lines
  // 265-273).
  function makeBindingErrorClasses(data) {
    const classes = new Map()
    for (const namespace of data.namespaces) {
      if (namespace.errorClass) classes.set(namespace.global, makeBindingErrorClass(namespace.errorClass))
    }
    return classes
  }

  // Route host replies into the pending-call map: each reply settles
  // its call at most once, and a reply for an unknown id (stray, or a
  // duplicate answer to an id already settled) is ignored (dsh
  // `wireReplies`, lines 284-297).
  function wireReplies(port, pending) {
    port.on('message', (message) => {
      const entry = pending.get(message.id)
      if (!entry) return
      pending.delete(message.id)
      if (message.ok) {
        const value = Ptc.decodePtcJsonWire(message.value)
        if (value === undefined) entry.reject(new CapturedError('binding resolution must be lossless JSON'))
        else entry.resolve(value)
      } else {
        entry.reject(new CapturedError(message.message))
      }
    })
  }

  // Build the binding namespace objects the program sees: one
  // null-prototype global per namespace, each declared name an own
  // enumerable async function that bridges over the port
  // (`__proto__`/`constructor`/`toString` are ordinary keys, never
  // prototype collisions). Lossy arguments reject before posting; clone
  // failures and host failure replies reject only the corresponding
  // call (dsh `makeNamespaces`, lines 313-358).
  function makeNamespaces(data, port, pending, nextId, errorClasses = makeBindingErrorClasses(data)) {
    return data.namespaces.map(({ global, names }) => {
      const namespace = capturedObjectCreate(null)
      for (const name of names) {
        capturedObjectDefineProperty(namespace, name, {
          enumerable: true,
          value: (args) => {
            const errorClass = errorClasses.get(global)
            let detached
            try {
              detached = Ptc.snapshotPtcJsonValue(args)
            } catch {
              detached = undefined
            }
            if (detached === undefined) {
              return capturedPromise.reject(bindingFailure(errorClass, name, 'binding arguments must be lossless JSON'))
            }
            return new capturedPromise((resolve, reject) => {
              const id = nextId.value
              pending.set(id, {
                resolve,
                reject: (error) => {
                  reject(bindingFailure(errorClass, name, error.message))
                },
              })
              try {
                port.postMessage({ type: 'call', id, global, name, args: Ptc.encodePtcJsonWire(detached) })
                nextId.value += 1
              } catch (error) {
                pending.delete(id)
                const message = `binding call could not be sent: ${error instanceof CapturedError ? error.message : String(error)}`
                reject(bindingFailure(errorClass, name, message))
              }
            })
          },
        })
      }
      return namespace
    })
  }

  // Run one strict async-function body, allowing top-level `await` and
  // `return`, and post exactly one terminal done message; a thrown
  // program error becomes its `error` field (dsh `runProgram`, lines
  // 368-423).
  async function runProgram(port, data, streams) {
    const logs = new LogBuffer(
      data.maxOutputBytes,
      (text) => { port.postMessage({ type: 'log', text }) },
      () => { port.postMessage({ type: 'output-limit' }) },
    )
    captureStreamWrites(logs, streams.stdout)
    captureStreamWrites(logs, streams.stderr)

    const pending = new Map()
    wireReplies(port, pending)

    const nextId = { value: 1 }
    const errorClasses = makeBindingErrorClasses(data)
    const namespaces = makeNamespaces(data, port, pending, nextId, errorClasses)
    const errorClassParameters = []
    const errorClassValues = []
    for (const namespace of data.namespaces) {
      if (!namespace.errorClass) continue
      errorClassParameters.push(namespace.errorClass.name)
      const errorClass = errorClasses.get(namespace.global)
      if (!errorClass) throw new CapturedError(`missing binding error class for ${namespace.global}`)
      errorClassValues.push(errorClass)
    }
    const consoleShim = makeConsoleShim(logs)

    let done
    try {
      // The async function constructor, reached through an instance
      // because `AsyncFunction` is not a global. The program body is
      // strict-mode.
      const AsyncFunction = (async () => {}).constructor
      const fn = new AsyncFunction(
        ...data.namespaces.map((namespace) => namespace.global),
        ...errorClassParameters,
        'console',
        `'use strict';\n${data.code}`,
      )
      const value = await fn(...namespaces, ...errorClassValues, consoleShim)
      done = {
        type: 'done',
        ...prepareCompletion(value, logs.remainingOutputBytes(), data.maxOutputBytes),
      }
    } catch (error) {
      done = {
        type: 'done',
        ...prepareException(error, logs.remainingOutputBytes(), data.maxOutputBytes),
      }
    }
    port.postMessage(done)
  }

  // The D1 child-side strip wrapper (the dsh host-side
  // `stripTypeScriptTypes(STRIP_PREFIX + program + STRIP_SUFFIX)`
  // slice relocated into the child): the default mode is the
  // erasable-syntax-only strip — annotations erased, non-erasable
  // syntax (enum, namespaces) throws — exactly the dsh contract.
  const STRIP_PREFIX = 'async function __dsh_program__() {\n'
  const STRIP_SUFFIX = '\n}'

  async function stripProgram(program) {
    const { stripTypeScriptTypes } = await import('node:module')
    const stripped = stripTypeScriptTypes(STRIP_PREFIX + program + STRIP_SUFFIX)
    return stripped.slice(STRIP_PREFIX.length, stripped.length - STRIP_SUFFIX.length)
  }

  Ptc.STRIP_PREFIX = STRIP_PREFIX
  Ptc.STRIP_SUFFIX = STRIP_SUFFIX
  Ptc.stripProgram = stripProgram
  Ptc.LogBuffer = LogBuffer
  Ptc.makeConsoleShim = makeConsoleShim
  Ptc.captureStreamWrites = captureStreamWrites
  Ptc.prepareCompletion = prepareCompletion
  Ptc.prepareException = prepareException
  Ptc.makeBindingErrorClass = makeBindingErrorClass
  Ptc.makeBindingErrorClasses = makeBindingErrorClasses
  Ptc.wireReplies = wireReplies
  Ptc.makeNamespaces = makeNamespaces
  Ptc.runProgram = runProgram
}
