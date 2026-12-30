// Fly Rafter PTC child runtime asset: output capture, explicit
// inspection, result encoding, and host binding proxies (dsh
// `ptc-runtime-node/src/bootstrap.ts` 1:1 hand port).

{
  const CapturedError = Error
  const util = process.getBuiltinModule('node:util')
  const isNativeError = util.types.isNativeError
  const { isProxy } = util.types
  const {
    create: capturedObjectCreate,
    defineProperty: capturedObjectDefineProperty,
    getOwnPropertyDescriptor: capturedObjectGetOwnPropertyDescriptor,
    getPrototypeOf: capturedObjectGetPrototypeOf,
    is: capturedObjectIs,
  } = Object
  const capturedOwnKeys = Reflect.ownKeys

  function matchesInspection(value, snapshot, images) {
    const pending = [[value, snapshot]]
    let size = 1
    while (size > 0) {
      const pair = pending[--size]
      const current = pair[0]
      const original = pair[1]
      if (capturedObjectIs(current, original)) continue
      if (current === null || typeof current !== 'object' || original === null || typeof original !== 'object'
        || isProxy(current) || images.get(original) !== undefined
        || capturedObjectGetPrototypeOf(current) !== capturedObjectGetPrototypeOf(original)) return false
      const keys = capturedOwnKeys(current)
      if (keys.length !== capturedOwnKeys(original).length) return false
      for (let index = 0; index < keys.length; index++) {
        const key = keys[index]
        const actual = capturedObjectGetOwnPropertyDescriptor(current, key)
        const expected = capturedObjectGetOwnPropertyDescriptor(original, key)
        if (!expected || !actual || !('value' in actual) || actual.enumerable !== expected.enumerable) return false
        const slot = capturedObjectCreate(null)
        slot.value = [actual.value, expected.value]
        slot.configurable = true
        capturedObjectDefineProperty(pending, size++, slot)
      }
    }
    return true
  }

  function defineBindingErrorField(error, key, value) {
    const attributes = capturedObjectCreate(null)
    attributes.enumerable = true
    attributes.value = value
    capturedObjectDefineProperty(error, key, attributes)
  }

  class LogBuffer {
    constructor(maxBytes, sink, onLimit = () => {}) {
      this.bytes = 2
      this.entries = 0
      this.truncated = false
      this.sink = sink
      this.onLimit = onLimit
      this.maxBytes = maxBytes
    }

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

    discard() { this.truncated = true }
    get overflowed() { return this.truncated }
  }

  function makeInspect(logs, images, emitImage, inspections) {
    const collectors = new Map()
    const programInspect = (...args) => {
      const pending = []
      const flush = () => {
        if (pending.length === 0) return
        logs.push(pending.join(' ') + '\n')
        pending.length = 0
      }
      for (const arg of args) {
        if (logs.overflowed) break
        const inspection = arg !== null && typeof arg === 'object' ? inspections?.get(arg) : undefined
        if (inspection !== undefined && matchesInspection(arg, inspection.snapshot, images)) {
          flush()
          if (inspection.text.length > 0) logs.push(inspection.text.endsWith('\n') ? inspection.text : inspection.text + '\n')
          continue
        }
        const directImage = arg !== null && typeof arg === 'object' ? images.get(arg) : undefined
        if (directImage !== undefined) {
          flush()
          emitImage(directImage)
          continue
        }
        const nested = []
        const collector = Symbol()
        const options = {
          depth: null,
          maxArrayLength: null,
          maxStringLength: null,
          ptcImageCollector: collector,
        }
        collectors.set(collector, nested)
        try {
          pending.push(typeof arg === 'string' ? arg : inspect(arg, options))
        } catch (error) {
          flush()
          throw error
        } finally {
          collectors.delete(collector)
        }
        if (nested.length === 0) continue
        flush()
        for (const id of nested) emitImage(id)
      }
      flush()
      if (args.length === 0) logs.push('\n')
    }
    return {
      inspect: programInspect,
      collectImage(image, options) {
        const id = images.get(image)
        if (id !== undefined && options.ptcImageCollector !== undefined) collectors.get(options.ptcImageCollector)?.push(id)
      },
    }
  }

  function captureStreamWrites(logs, stream) {
    const original = stream.write
    stream.write = (chunk, ...rest) => {
      logs.push(typeof chunk === 'string' ? chunk : String(chunk))
      const callback = [rest[0], rest[1]].find((arg) => typeof arg === 'function')
      if (callback) queueMicrotask(() => { callback(null) })
      return true
    }
    return () => { stream.write = original }
  }

  function prepareCompletion(value, availableBytes, maxOutputBytes = availableBytes) {
    if (value === undefined) return {}
    let snapshot
    try {
      snapshot = Ptc.snapshotPtcJsonValue(value)
    } catch {
      snapshot = undefined
    }
    if (snapshot === undefined) {
      return { error: { kind: 'invalid-output', message: 'program completion must be lossless JSON' } }
    }
    if (Ptc.jsonValueBytesUpTo(snapshot, availableBytes) === undefined) {
      return { error: { kind: 'output-limit', message: `completion value exceeded ${maxOutputBytes} bytes` } }
    }
    return { value: Ptc.encodePtcJsonWire(snapshot) }
  }

  function prepareException(error, availableBytes) {
    let message
    try {
      const detail = isNativeError(error) ? error.stack ?? error.message : error
      message = typeof detail === 'string' ? detail : String(detail)
    } catch {
      message = 'program threw an unrenderable value'
    }
    const retained = Ptc.truncateJsonStringBytes(message, availableBytes)
    return {
      error: { kind: 'exception', message: retained },
      ...retained !== message ? { outputTruncated: true } : {},
    }
  }

  function makeBindingErrorClass(descriptor) {
    return class BindingCallError extends CapturedError {
      constructor(memberName, message) {
        super(message)
        defineBindingErrorField(this, 'name', descriptor.name)
        defineBindingErrorField(this, descriptor.memberNameProperty, memberName)
      }
    }
  }

  function bindingFailure(errorClass, memberName, message) {
    return errorClass ? new errorClass(memberName, message) : new CapturedError(message)
  }

  function makeBindingErrorClasses(data) {
    const classes = new Map()
    for (const namespace of data.namespaces) {
      if (namespace.errorClass) classes.set(namespace.global, makeBindingErrorClass(namespace.errorClass))
    }
    return classes
  }

  function wireReplies(port, pending, decodeImage, inspections, isImage) {
    port.on('message', (message) => {
      const entry = pending.get(message.id)
      if (!entry) return
      pending.delete(message.id)
      if (message.ok) {
        const value = Ptc.decodePtcJsonWire(message.value, decodeImage)
        if (value === undefined) {
          entry.reject(new CapturedError('binding resolution must be lossless JSON'))
          return
        }
        if (message.inspection !== undefined) {
          if (value === null || typeof value !== 'object') {
            entry.reject(new CapturedError('binding inspection requires an object or array'))
            return
          }
          const snapshot = Ptc.snapshotPtcJsonValue(value, isImage)
          if (snapshot === undefined) {
            entry.reject(new CapturedError('binding inspection requires lossless JSON data'))
            return
          }
          inspections.set(value, { snapshot, text: message.inspection })
        }
        entry.resolve(value)
      } else {
        entry.reject(new CapturedError(message.message))
      }
    })
  }

  function makeNamespaces(data, port, pending, nextId, errorLookup, inspections, decodeImage, isImage) {
    return data.namespaces.map(({ global, names }) => {
      const namespace = capturedObjectCreate(null)
      for (const name of names) {
        capturedObjectDefineProperty(namespace, name, {
          enumerable: true,
          value: (args) => {
            const errorClass = errorLookup.get(global)
            let detached
            try {
              detached = Ptc.snapshotPtcJsonValue(args)
            } catch {
              detached = undefined
            }
            if (detached === undefined) {
              return Promise.reject(bindingFailure(errorClass, name, 'binding arguments must be lossless JSON'))
            }
            return new Promise((resolve, reject) => {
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
  Ptc.captureStreamWrites = captureStreamWrites
  Ptc.makeInspect = makeInspect
  Ptc.prepareCompletion = prepareCompletion
  Ptc.prepareException = prepareException
  Ptc.makeBindingErrorClass = makeBindingErrorClass
  Ptc.makeBindingErrorClasses = makeBindingErrorClasses
  Ptc.wireReplies = wireReplies
  Ptc.makeNamespaces = makeNamespaces
  Ptc.INSPECT_CUSTOM = Symbol.for('nodejs.util.inspect.custom')
}
