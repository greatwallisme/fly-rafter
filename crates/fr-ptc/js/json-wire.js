// Fly Rafter PTC child runtime asset: lossless-JSON snapshots and the
// flat pre-order token transport (dsh
// `@deepseek-ai/dsh-ptc-runtime-node/src/json-wire.ts` 1:1 hand port,
// behavior and validation rules verbatim; the iterative traversals add
// no JavaScript call-stack depth, matching the dsh source-bootstrap
// contract).

{
  const intrinsicFunctionToString = Reflect.get(Function.prototype, 'toString')
  const intrinsicReflectApply = Reflect.get(Reflect, 'apply')
  const IntrinsicError = Error
  const IntrinsicSet = Set
  const intrinsicArrayIsArray = Array.isArray
  const intrinsicArrayPrototype = Array.prototype
  const intrinsicNumberIsFinite = Number.isFinite
  const intrinsicNumberIsSafeInteger = Number.isSafeInteger
  const intrinsicObjectCreate = Object.create
  const intrinsicObjectDefineProperty = Object.defineProperty
  const intrinsicObjectGetOwnPropertyDescriptor = Object.getOwnPropertyDescriptor
  const intrinsicObjectGetPrototypeOf = Object.getPrototypeOf
  const intrinsicObjectHasOwn = Object.hasOwn
  const intrinsicObjectIs = Object.is
  const intrinsicObjectKeys = Object.keys
  const intrinsicObjectPrototype = Object.prototype
  const intrinsicObjectPropertyIsEnumerable = Reflect.get(intrinsicObjectPrototype, 'propertyIsEnumerable')
  const intrinsicReflectOwnKeys = Reflect.ownKeys
  const intrinsicSetAdd = Reflect.get(Set.prototype, 'add')
  const intrinsicSetDelete = Reflect.get(Set.prototype, 'delete')
  const intrinsicSetHas = Reflect.get(Set.prototype, 'has')

  // Build a data descriptor that cannot inherit model-defined accessor
  // fields (dsh `dataDescriptor`, json-wire.ts lines 38-42).
  function dataDescriptor(value) {
    const descriptor = intrinsicObjectCreate(null)
    descriptor.value = value
    return descriptor
  }

  // Define an ordinary enumerable data slot without a prototype-bearing
  // descriptor (dsh `defineEnumerableDataProperty`, lines 44-51).
  function defineEnumerableDataProperty(target, key, value) {
    const descriptor = dataDescriptor(value)
    descriptor.enumerable = true
    descriptor.configurable = true
    descriptor.writable = true
    intrinsicObjectDefineProperty(target, key, descriptor)
  }

  // Append without consulting a model-mutated `Array.prototype` (dsh
  // `append`, lines 53-56).
  function append(target, value) {
    defineEnumerableDataProperty(target, target.length, value)
  }

  // Pop without consulting a model-mutated `Array.prototype` (dsh
  // `takeLast`, lines 58-65).
  function takeLast(target) {
    if (target.length === 0) return undefined
    const index = target.length - 1
    const value = target[index]
    intrinsicObjectDefineProperty(target, 'length', dataDescriptor(index))
    return value
  }

  // Whether one captured-intrinsic Set contains a value (dsh `setHas`,
  // lines 67-70).
  function setHas(target, value) {
    return intrinsicReflectApply(intrinsicSetHas, target, [value])
  }

  // Add to one captured-intrinsic Set (dsh `setAdd`, lines 72-75).
  function setAdd(target, value) {
    intrinsicReflectApply(intrinsicSetAdd, target, [value])
  }

  // Delete from one captured-intrinsic Set (dsh `setDelete`, lines
  // 77-80).
  function setDelete(target, value) {
    intrinsicReflectApply(intrinsicSetDelete, target, [value])
  }

  // Whether a realm-owned intrinsic prototype is backed by its native
  // constructor (dsh `hasIntrinsicConstructor`, lines 82-94).
  function hasIntrinsicConstructor(prototype, name) {
    const descriptor = intrinsicObjectGetOwnPropertyDescriptor(prototype, 'constructor')
    const constructor = descriptor?.value
    if (typeof constructor !== 'function') return false
    try {
      return constructor.name === name
        && constructor.prototype === prototype
        && intrinsicReflectApply(intrinsicFunctionToString, constructor, []) === `function ${name}() { [native code] }`
    } catch {
      return false
    }
  }

  // Whether a candidate is a foreign realm's intrinsic
  // `Object.prototype` (dsh `isForeignIntrinsicObjectPrototype`, lines
  // 96-99).
  function isForeignIntrinsicObjectPrototype(value) {
    return intrinsicObjectGetPrototypeOf(value) === null && hasIntrinsicConstructor(value, 'Object')
  }

  // Whether an array uses one realm's intrinsic `Array.prototype`, not
  // a subclass or forged prototype (dsh `hasPlainArrayPrototype`, lines
  // 101-110).
  function hasPlainArrayPrototype(value) {
    const prototype = intrinsicObjectGetPrototypeOf(value)
    if (prototype === intrinsicArrayPrototype) return true
    if (!intrinsicArrayIsArray(prototype) || !hasIntrinsicConstructor(prototype, 'Array')) return false
    const objectPrototype = intrinsicObjectGetPrototypeOf(prototype)
    return typeof objectPrototype === 'object'
      && objectPrototype !== null
      && isForeignIntrinsicObjectPrototype(objectPrototype)
  }

  // Whether an object is a plain or null-prototype record from any
  // JavaScript realm (dsh `hasPlainObjectPrototype`, lines 112-118).
  function hasPlainObjectPrototype(value) {
    const prototype = intrinsicObjectGetPrototypeOf(value)
    return prototype === null
      || prototype === intrinsicObjectPrototype
      || typeof prototype === 'object' && isForeignIntrinsicObjectPrototype(prototype)
  }

  // Return every JSON-visible object key, or reject own data JSON
  // would discard (dsh `enumerableStringKeys`, lines 120-128).
  function enumerableStringKeys(value) {
    const keys = intrinsicReflectOwnKeys(value)
    for (let index = 0; index < keys.length; index++) {
      const key = keys[index]
      if (typeof key !== 'string' || !intrinsicReflectApply(intrinsicObjectPropertyIsEnumerable, value, [key])) return undefined
    }
    return keys
  }

  // Validate and detach one process-boundary value (dsh
  // `snapshotPtcJsonValue`, lines 150-233): the iterative traversal
  // adds no JavaScript call-stack depth limit. Returns the detached
  // lossless-JSON snapshot, or `undefined` when invalid.
  function snapshotPtcJsonValue(value) {
    const active = new IntrinsicSet()
    let root
    const assign = (destination, item) => {
      if (destination.kind === 'root') {
        root = item
      } else if (destination.kind === 'array') {
        defineEnumerableDataProperty(destination.target, destination.index, item)
      } else {
        defineEnumerableDataProperty(destination.target, destination.key, item)
      }
    }

    const tasks = [{ kind: 'visit', value, destination: { kind: 'root' } }]
    for (let task = takeLast(tasks); task !== undefined; task = takeLast(tasks)) {
      if (task.kind === 'leave') {
        setDelete(active, task.source)
        continue
      }
      if (task.kind === 'array-item') {
        if (!intrinsicObjectHasOwn(task.source, task.index)) return undefined
        append(tasks, {
          kind: 'visit',
          value: task.source[task.index],
          destination: { kind: 'array', target: task.target, index: task.index },
        })
        continue
      }
      if (task.kind === 'object-property') {
        append(tasks, {
          kind: 'visit',
          value: task.source[task.key],
          destination: { kind: 'object', target: task.target, key: task.key },
        })
        continue
      }

      const candidate = task.value
      if (candidate === null) {
        assign(task.destination, null)
        continue
      }
      if (typeof candidate === 'boolean' || typeof candidate === 'string') {
        assign(task.destination, candidate)
        continue
      }
      if (typeof candidate === 'number') {
        if (!intrinsicNumberIsFinite(candidate) || intrinsicObjectIs(candidate, -0)) return undefined
        assign(task.destination, candidate)
        continue
      }
      if (typeof candidate !== 'object') return undefined
      if (setHas(active, candidate)) return undefined

      if (intrinsicArrayIsArray(candidate)) {
        if (!hasPlainArrayPrototype(candidate)) return undefined
        const length = candidate.length
        if (intrinsicReflectOwnKeys(candidate).length !== length + 1) return undefined
        const target = []
        assign(task.destination, target)
        setAdd(active, candidate)
        append(tasks, { kind: 'leave', source: candidate })
        for (let index = length - 1; index >= 0; index--) {
          append(tasks, { kind: 'array-item', source: candidate, index, target })
        }
        continue
      }

      if (!hasPlainObjectPrototype(candidate)) return undefined
      const keys = enumerableStringKeys(candidate)
      if (keys === undefined) return undefined
      const target = {}
      assign(task.destination, target)
      setAdd(active, candidate)
      append(tasks, { kind: 'leave', source: candidate })
      for (let index = keys.length - 1; index >= 0; index--) {
        const key = keys[index]
        if (key === undefined) return undefined
        append(tasks, { kind: 'object-property', source: candidate, key, target })
      }
    }
    return root
  }

  // Flatten one validated JSON value for the process control channel
  // (dsh `encodePtcJsonWire`, lines 259-288): a pre-order token stream
  // whose own nesting is bounded.
  function encodePtcJsonWire(value) {
    const wire = []
    const pending = [value]
    for (let current = takeLast(pending); current !== undefined; current = takeLast(pending)) {
      if (current === null || typeof current === 'boolean' || typeof current === 'number' || typeof current === 'string') {
        append(wire, current)
        continue
      }
      if (intrinsicArrayIsArray(current)) {
        append(wire, { kind: 'array', length: current.length })
        for (let index = current.length - 1; index >= 0; index--) {
          const item = current[index]
          if (item === undefined) throw new IntrinsicError('cannot encode a sparse JSON array')
          append(pending, item)
        }
        continue
      }
      const keys = intrinsicObjectKeys(current)
      append(wire, { kind: 'object', keys })
      for (let index = keys.length - 1; index >= 0; index--) {
        const key = keys[index]
        if (key === undefined) throw new IntrinsicError('cannot encode a missing JSON object key')
        const item = current[key]
        if (item === undefined) throw new IntrinsicError('cannot encode an undefined JSON object property')
        append(pending, item)
      }
    }
    return wire
  }

  // Whether an array contains exactly its dense indexed slots and
  // `length` (dsh `isDenseArray`, lines 294-301).
  function isDenseArray(value) {
    if (!hasPlainArrayPrototype(value) || intrinsicReflectOwnKeys(value).length !== value.length + 1) return false
    for (let index = 0; index < value.length; index++) {
      if (!intrinsicObjectHasOwn(value, index)) return false
    }
    return true
  }

  // Whether one exact string-key list contains a key, without
  // consulting its prototype (dsh `keysContain`, lines 303-309).
  function keysContain(keys, expected) {
    for (let index = 0; index < keys.length; index++) {
      if (keys[index] === expected) return true
    }
    return false
  }

  // Return one exact container marker, or reject any extra/missing
  // fields (dsh `containerToken`, lines 311-340).
  function containerToken(value) {
    if (intrinsicArrayIsArray(value) || !hasPlainObjectPrototype(value)) return undefined
    const keys = enumerableStringKeys(value)
    if (keys === undefined) return undefined
    const token = value
    if (token.kind === 'array') {
      if (keys.length !== 2 || !keysContain(keys, 'kind') || !keysContain(keys, 'length')) return undefined
      const length = token.length
      return typeof length === 'number' && intrinsicNumberIsSafeInteger(length) && length >= 0
        ? { kind: 'array', length }
        : undefined
    }
    if (token.kind === 'object') {
      if (keys.length !== 2 || !keysContain(keys, 'kind') || !keysContain(keys, 'keys')) return undefined
      const objectKeys = token.keys
      if (!intrinsicArrayIsArray(objectKeys) || !isDenseArray(objectKeys)) return undefined
      const unique = new IntrinsicSet()
      const normalizedKeys = []
      const objectKeyValues = objectKeys
      for (let index = 0; index < objectKeyValues.length; index++) {
        const key = objectKeyValues[index]
        if (typeof key !== 'string' || setHas(unique, key)) return undefined
        setAdd(unique, key)
        append(normalizedKeys, key)
      }
      return { kind: 'object', keys: normalizedKeys }
    }
    return undefined
  }

  // Rebuild one lossless JSON value from the flat process wire format
  // (dsh `decodePtcJsonWire`, lines 349-419): malformed or incomplete
  // traffic returns `undefined`; traversal is iterative and therefore
  // independent of the transported value's application depth.
  function decodePtcJsonWire(input) {
    try {
      if (!intrinsicArrayIsArray(input) || !isDenseArray(input) || input.length === 0) return undefined
      const wire = input
      const frames = []
      let root
      let rootAssigned = false

      const attach = (value) => {
        const parent = frames[frames.length - 1]
        if (!parent) {
          if (rootAssigned) return false
          root = value
          rootAssigned = true
          return true
        }
        if (parent.index >= (parent.kind === 'array' ? parent.length : parent.keys.length)) return false
        if (parent.kind === 'array') {
          append(parent.target, value)
        } else {
          const key = parent.keys[parent.index]
          if (key === undefined) return false
          defineEnumerableDataProperty(parent.target, key, value)
        }
        parent.index += 1
        return true
      }

      for (let tokenIndex = 0; tokenIndex < wire.length; tokenIndex++) {
        const token = wire[tokenIndex]
        let value
        let frame
        if (token === null || typeof token === 'boolean' || typeof token === 'string') {
          value = token
        } else if (typeof token === 'number') {
          if (!intrinsicNumberIsFinite(token) || intrinsicObjectIs(token, -0)) return undefined
          value = token
        } else {
          if (typeof token !== 'object') return undefined
          const marker = containerToken(token)
          if (!marker) return undefined
          const remainingTokens = wire.length - tokenIndex - 1
          if (marker.kind === 'array') {
            if (marker.length > remainingTokens) return undefined
            const target = []
            value = target
            if (marker.length > 0) frame = { kind: 'array', target, length: marker.length, index: 0 }
          } else {
            if (marker.keys.length > remainingTokens) return undefined
            const target = {}
            value = target
            if (marker.keys.length > 0) frame = { kind: 'object', target, keys: marker.keys, index: 0 }
          }
        }
        if (!attach(value)) return undefined
        if (frame) append(frames, frame)
        while (frames.length > 0) {
          const current = frames[frames.length - 1]
          if (current === undefined) break
          if (current.index < (current.kind === 'array' ? current.length : current.keys.length)) break
          takeLast(frames)
        }
      }
      return frames.length === 0 ? root : undefined
    } catch {
      return undefined
    }
  }

  Ptc.snapshotPtcJsonValue = snapshotPtcJsonValue
  Ptc.encodePtcJsonWire = encodePtcJsonWire
  Ptc.decodePtcJsonWire = decodePtcJsonWire
}
