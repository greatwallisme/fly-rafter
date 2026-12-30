// Fly Rafter PTC child runtime asset: the scoped REPL evaluator
// (dsh `ptc-runtime-node/src/evaluator/scoped-repl.ts` and
// `scoped-repl-evaluator.ts` 1:1 hand port). Node embeds acorn for its
// own REPL; the child loads that bundled parser through
// `process.binding('natives')` so the bundle needs no external npm
// dependency and keeps dsh's exact declaration scanning.

{
  const RESERVED_PREFIX = '__$binding_'
  const BINDING_VALUES = `${RESERVED_PREFIX}vals`
  const BINDING_GETTERS = `${RESERVED_PREFIX}getters`

  let acornModule

  function loadAcorn() {
    if (acornModule !== undefined) return acornModule
    const natives = process.binding('natives')
    const source = natives['internal/deps/acorn/acorn/dist/acorn']
    if (typeof source !== 'string') {
      throw new Error('scoped REPL requires Node\'s bundled acorn parser')
    }
    const module = { exports: {} }
    const require = (id) => { throw new Error(`acorn requested unexpected module ${id}`) }
    // The bundled parser is self-contained; evaluating it in the main
    // realm keeps its parse calls outside the restricted program context.
    const factory = new Function('exports', 'module', 'require', source)
    factory(module.exports, module, require)
    acornModule = module.exports
    return acornModule
  }

  function programSyntaxError(code, filename, offset, message) {
    const acorn = loadAcorn()
    const { line, column } = acorn.getLineInfo(code, offset)
    const rest = code.slice(offset - column)
    const end = rest.search(/[\n\r\u2028\u2029]/)
    const error = new SyntaxError(message)
    error.stack = `${filename}:${line}\n${end < 0 ? rest : rest.slice(0, end)}\n${' '.repeat(column)}^\n\n${error.name}: ${message}`
    return error
  }

  function parseFailure(code, filename, error) {
    if (!(error instanceof SyntaxError) || !('pos' in error) || typeof error.pos !== 'number') return error
    const detail = error.message.replace(/ \(\d+:\d+\)$/, '')
    const message = detail === "'return' outside of function" ? 'Illegal return statement'
      : detail === 'Unexpected token' && error.pos >= code.length ? 'Unexpected end of input'
        : detail
    return programSyntaxError(code, filename, error.pos, message)
  }

  function bindingNames(pattern, visit) {
    if (pattern === null || pattern === undefined) return
    switch (pattern.type) {
      case 'Identifier': visit(pattern); break
      case 'ObjectPattern':
        for (const property of pattern.properties) bindingNames(property.type === 'RestElement' ? property.argument : property.value, visit)
        break
      case 'ArrayPattern':
        for (const element of pattern.elements) if (element !== null) bindingNames(element, visit)
        break
      case 'RestElement': bindingNames(pattern.argument, visit); break
      case 'AssignmentPattern': bindingNames(pattern.left, visit); break
      default: break
    }
  }

  function scanProgram(code, options) {
    if (code.startsWith('#!')) throw programSyntaxError(code, options.filename, 0, 'Hashbang lines are not supported')
    const reserved = code.indexOf(RESERVED_PREFIX)
    if (reserved >= 0) throw programSyntaxError(code, options.filename, reserved, `Names starting with '${RESERVED_PREFIX}' are reserved`)
    const acorn = loadAcorn()
    let program
    try {
      program = acorn.parse(code, { ecmaVersion: 'latest', sourceType: 'script', allowAwaitOutsideFunction: true })
    } catch (error) {
      throw parseFailure(code, options.filename, error)
    }
    const declarations = new Map()
    const declare = (identifier, kind) => {
      if (kind === 'var' && declarations.get(identifier.name) === 'function') return
      declarations.set(identifier.name, kind)
    }
    const collectVar = (statement) => {
      if (statement === null || statement === undefined) return
      switch (statement.type) {
        case 'VariableDeclaration':
          if (statement.kind === 'var') for (const declarator of statement.declarations) bindingNames(declarator.id, (identifier) => { declare(identifier, 'var') })
          break
        case 'BlockStatement': statement.body.forEach(collectVar); break
        case 'IfStatement':
          collectVar(statement.consequent)
          if (statement.alternate) collectVar(statement.alternate)
          break
        case 'ForStatement':
          if (statement.init?.type === 'VariableDeclaration') collectVar(statement.init)
          collectVar(statement.body)
          break
        case 'ForInStatement':
        case 'ForOfStatement':
          if (statement.left.type === 'VariableDeclaration') collectVar(statement.left)
          collectVar(statement.body)
          break
        case 'WhileStatement':
        case 'DoWhileStatement':
        case 'LabeledStatement':
        case 'WithStatement': collectVar(statement.body); break
        case 'TryStatement':
          collectVar(statement.block)
          if (statement.handler) collectVar(statement.handler.body)
          if (statement.finalizer) collectVar(statement.finalizer)
          break
        case 'SwitchStatement': for (const branch of statement.cases) branch.consequent.forEach(collectVar); break
        default: break
      }
    }
    for (const statement of program.body) {
      switch (statement.type) {
        case 'VariableDeclaration': {
          const kind = statement.kind === 'var' || statement.kind === 'let' ? statement.kind : 'const'
          for (const declarator of statement.declarations) bindingNames(declarator.id, (identifier) => { declare(identifier, kind) })
          break
        }
        case 'FunctionDeclaration': declare(statement.id, 'function'); break
        case 'ClassDeclaration': declare(statement.id, 'class'); break
        default: collectVar(statement)
      }
    }
    let useStrict = false
    for (const statement of program.body) {
      if (statement.type !== 'ExpressionStatement' || statement.directive === undefined) break
      if (statement.directive === 'use strict') useStrict = true
    }
    const last = program.body.findLast((statement) => statement.type !== 'EmptyStatement')
    if (last?.type !== 'ExpressionStatement') return { declarations, useStrict }
    return {
      declarations,
      useStrict,
      finalExpression: {
        statementStart: last.start,
        expressionStart: last.expression.start,
        expressionEnd: last.expression.end,
      },
    }
  }

  function buildProgramSource(code, scan, carried, options) {
    const copiedOnly = carried.filter(({ name }) => !scan.declarations.has(name))
    const bindings = [...copiedOnly, ...Array.from(scan.declarations, ([name, kind]) => ({ name, kind }))]
    const copies = carried.map(({ name, kind }, index) => {
      const keyword = kind === 'var' || scan.declarations.has(name) ? 'var' : 'let'
      return ` ${keyword} ${name} = ${BINDING_VALUES}[${index}];`
    }).join('')
    const getters = bindings.length === 0 ? '' : ` ${BINDING_GETTERS}.push(${bindings.map(({ name }) => `() => ${name}`).join(', ')});`
    const final = options.finalExpression ? scan.finalExpression : undefined
    const body = final === undefined ? code : `${code.slice(0, final.statementStart)}return ${code.slice(final.statementStart, final.expressionStart)}{ value: (${code.slice(final.expressionStart, final.expressionEnd)}) }${code.slice(final.expressionEnd)}`
    const directive = !options.strict && scan.useStrict ? '"use strict";' : ''
    const prefix = `${options.strict ? '"use strict";' : ''}(function (${BINDING_VALUES}, ${BINDING_GETTERS}) { return async function () {${directive}${copies}${getters}`
    return { source: `${prefix}\n${body}\n} })`, bindings }
  }

  function withoutCompilerFrames(error) {
    if (!(error instanceof SyntaxError)) return error
    const heading = `\n${error.name}: ${error.message}`
    if (typeof error.stack === 'string') {
      error.stack = `${String(error.stack).split(heading, 1).join('')}${heading}`
    }
    return error
  }

  class ScopedReplScopes {
    constructor(options) {
      this.options = options
      this.bindings = new Map()
      this.replaced = new Map()
      this.compiled = undefined
    }

    compile(code, options) {
      this.adoptCompiled()
      const strict = this.options.strict
      const scan = scanProgram(code, { filename: options.filename })
      const carried = []
      const values = []
      const replaced = new Map()
      const redeclarations = []
      for (const [name, binding] of this.bindings) {
        const current = this.currentValue(name, binding)
        if (current === undefined) continue
        const kind = scan.declarations.get(name)
        if (kind === undefined || kind === 'var') {
          carried.push({ name, kind: current.kind })
          values.push(current.value)
        }
        if (kind !== undefined) {
          replaced.set(name, current)
          redeclarations.push({ name, previous: current.kind, current: kind })
        }
      }
      const { source, bindings } = buildProgramSource(code, scan, carried, { strict, finalExpression: options.finalExpression })
      const vm = process.getBuiltinModule('node:vm')
      const scriptOptions = { filename: options.filename, lineOffset: -1 }
      if (options.importModuleDynamically !== undefined) scriptOptions.importModuleDynamically = options.importModuleDynamically
      let factory
      try {
        factory = new vm.Script(source, scriptOptions).runInContext(options.context)
      } catch (error) {
        throw withoutCompilerFrames(error)
      }
      if (redeclarations.length > 0) this.options.onRedeclaration?.(redeclarations)
      const getters = []
      const program = factory(values, getters)
      this.compiled = { bindings, getters, replaced }
      return program
    }

    adoptCompiled() {
      const program = this.compiled
      this.compiled = undefined
      if (program === undefined || program.getters.length < program.bindings.length) return
      const { getters } = program
      this.bindings = new Map(program.bindings.map(({ name, kind }, index) => [name, { kind, read: getters[index] }]))
      this.replaced = program.replaced
    }

    currentValue(name, binding) {
      try {
        return { kind: binding.kind, value: binding.read() }
      } catch (_error) {
        return this.replaced.get(name)
      }
    }
  }

  function describeThrown(error) {
    try {
      const util = process.getBuiltinModule('node:util')
      if (util.types.isNativeError(error)) {
        const stack = error.stack
        return typeof stack === 'string' ? stack : `${error.name}: ${error.message}`
      }
      if (typeof error === 'object' && error !== null && Reflect.get(error, 'domainThrown') === true) {
        Reflect.deleteProperty(error, 'domain')
        Reflect.deleteProperty(error, 'domainThrown')
      }
      return util.inspect(error)
    } catch (_failure) {
      return 'program threw an unrenderable value'
    }
  }

  function populateContextGlobals(target, realm, disableNodeApi) {
    if (disableNodeApi) {
      for (const key of ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval']) {
        const descriptor = Object.getOwnPropertyDescriptor(globalThis, key)
        if (descriptor !== undefined) Object.defineProperty(target, key, descriptor)
      }
      return
    }
    for (const key of Reflect.ownKeys(globalThis)) {
      if (key === 'global' || Object.hasOwn(realm, key)) continue
      const descriptor = Object.getOwnPropertyDescriptor(globalThis, key)
      if (descriptor !== undefined) Object.defineProperty(target, key, descriptor)
    }
    target.global = realm
  }

  function createScopedReplEvaluator(options) {
    const vm = process.getBuiltinModule('node:vm')
    const path = process.getBuiltinModule('node:path')
    const finalExpression = options.finalExpression ?? true
    const baseDirectory = process.cwd()
    const sandbox = Object.create(null)
    const context = vm.createContext(sandbox, options.codeGeneration === true ? {} : { codeGeneration: { strings: false, wasm: false } })
    const realm = new vm.Script('globalThis').runInContext(context)
    populateContextGlobals(sandbox, realm, options.disableNodeApi === true)
    const domainModule = process.getBuiltinModule('node:domain')
    const programDomain = domainModule.create()
    programDomain.on('error', (error) => {
      options.reportError(`Uncaught ${describeThrown(error)}`)
    })
    const scopes = new ScopedReplScopes({ strict: true, onRedeclaration: () => {} })
    let submissions = 0
    let closed = false
    return {
      globals: sandbox,
      evaluate(code, finish) {
        if (closed) throw new Error('PTC evaluator is closed')
        const filename = path.resolve(baseDirectory, `.ptc-repl-${++submissions}.js`)
        const importModuleDynamically = options.disableNodeApi === true
          ? (specifier) => Promise.reject(new Error(`Module loading (import) is disabled when disableNodeApi is enabled (${specifier}); use the supplied bindings instead.`))
          : vm.constants.USE_MAIN_CONTEXT_DEFAULT_LOADER
        let program
        try {
          program = scopes.compile(code, {
            filename,
            context,
            finalExpression,
            importModuleDynamically,
          })
        } catch (error) {
          finish({ ok: false, error })
          return
        }
        const start = Reflect.apply.bind(undefined, program, undefined, [])
        void programDomain.run(() => Promise.resolve().then(start)).then(
          (completion) => { finish({ ok: true, value: completion?.value }) },
          (error) => { finish({ ok: false, error }) },
        )
      },
      close() {
        closed = true
        programDomain.exit()
        programDomain.removeAllListeners?.()
      },
    }
  }

  Ptc.RESERVED_PREFIX = RESERVED_PREFIX
  Ptc.scanProgram = scanProgram
  Ptc.buildProgramSource = buildProgramSource
  Ptc.ScopedReplScopes = ScopedReplScopes
  Ptc.createScopedReplEvaluator = createScopedReplEvaluator
  Ptc.populateContextGlobals = populateContextGlobals
}
