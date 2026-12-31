/** The W6-d settings-page contract (the vitest half of REQ-FR-WEB-W6D).
 *
 * Pins the four behavior cores the Rust probe cannot reach: the describe
 * mirror's single-read + rerun + fold semantics, the config form's revision
 * fence and conflict recovery, the staged form model's "only save writes" and
 * "override is user-layer presence" invariants, the JSON-Schema field
 * traversal, the provider-directory join, and the browser-local appearance
 * preference.
 */

import { describe, expect, it } from 'vitest'
import { renderToStaticMarkup } from 'react-dom/server'
import { createElement } from 'react'
import { SettingsDescribeMirror } from '../../src/state/settings-mirror.ts'
import { ConfigFormController } from '../../src/state/config-form.ts'
import {
  SettingsFormModel,
  settingsJsonField,
  settingsNumberField,
  settingsTextField,
} from '../../src/components/settings/form-model.ts'
import { SchemaSection, schemaFieldSpecs } from '../../src/components/settings/SchemaSection.tsx'
import { SettingsForm } from '../../src/components/settings/SettingsForm.tsx'
import { SettingsSecretField } from '../../src/components/settings/fields.tsx'
import {
  declaredFieldsOf,
  fieldNodeOf,
  getPath,
  protocolChoices,
} from '../../src/components/settings/schema-form.ts'
import {
  apiKeyRefOf,
  deriveKeyRef,
  joinProviderDirectory,
} from '../../src/components/settings/sections/ModelsSection.tsx'
import {
  compositionDisplayRows,
  presetDisplay,
} from '../../src/components/settings/sections/AgentPresetSection.tsx'
import { selectSettingsSection } from '../../src/components/settings/SettingsRoot.tsx'
import {
  applyAppearance,
  readAppearance,
  resolvesDark,
  writeAppearance,
  type AppearanceDom,
  type AppearanceStorage,
} from '../../src/components/theme.ts'
import type { SettingsDescribeValue, SettingsNamespaceView, SettingsPathOp } from '../../src/api/settings.ts'

/** A synchronous describe queue the mirror reads from. */
function describeQueue(views: (SettingsDescribeValue | Error)[]): () => Promise<SettingsDescribeValue> {
  let index = 0
  return async () => {
    const next = views[Math.min(index, views.length - 1)]
    index += 1
    if (next instanceof Error) throw next
    return next as SettingsDescribeValue
  }
}

function view(ns: string, value: unknown, revision = 0): SettingsNamespaceView {
  return {
    ns,
    autoGenerate: true,
    schema: null,
    value,
    base: null,
    user: null,
    applies: 'live',
    secrets: [],
    revision,
  }
}

function modelNamespace(ns: string, value: unknown, revision = 0): SettingsDescribeValue {
  return { writable: true, hasDocument: true, namespaces: [view(ns, value, revision)] }
}

describe('describe mirror', () => {
  it('covers a load arriving before the read goes out with that same read', async () => {
    let reads = 0
    const mirror = new SettingsDescribeMirror(async () => {
      reads += 1
      return modelNamespace('web-entry', { port: 1 })
    })
    // Both calls land before `run()` starts, so the single read covers them.
    await Promise.all([mirror.load(), mirror.load()])
    expect(reads).toBe(1)
    expect(mirror.getSnapshot().status).toBe('ready')
  })

  it('reruns exactly once for an invalidation arriving mid-read', async () => {
    let reads = 0
    let release: (() => void) | undefined
    const mirror = new SettingsDescribeMirror(async () => {
      reads += 1
      if (reads === 1) await new Promise<void>((resolve) => { release = resolve })
      return modelNamespace('web-entry', { port: reads })
    })
    const inFlight = mirror.load()
    // Let the first read start, then invalidate twice while it is in flight.
    await Promise.resolve()
    await Promise.resolve()
    void mirror.load()
    void mirror.load()
    release?.()
    await inFlight
    expect(reads).toBe(2)
    expect(mirror.getSnapshot().view?.namespaces[0]?.value).toEqual({ port: 2 })
  })

  it('folds a write answer into the held view', async () => {
    const mirror = new SettingsDescribeMirror(describeQueue([
      { writable: true, hasDocument: true, namespaces: [view('a', { x: 1 }), view('b', { y: 2 })] },
    ]))
    await mirror.ensure()
    mirror.acceptView(view('a', { x: 3 }, 1))
    const rows = mirror.getSnapshot().view?.namespaces ?? []
    expect(rows).toHaveLength(2)
    expect(rows[0]?.revision).toBe(1)
    expect(rows[1]?.value).toEqual({ y: 2 })
  })

  it('does not publish a partial document when no view is held yet', () => {
    const mirror = new SettingsDescribeMirror(describeQueue([modelNamespace('a', {})]))
    mirror.acceptView(view('a', { x: 1 }, 4))
    expect(mirror.getSnapshot().view).toBeUndefined()
  })

  it('keeps the held view when a refresh fails', async () => {
    const mirror = new SettingsDescribeMirror(describeQueue([
      modelNamespace('a', { x: 1 }),
      new Error('boom'),
    ]))
    await mirror.ensure()
    await mirror.load()
    const snapshot = mirror.getSnapshot()
    expect(snapshot.status).toBe('ready')
    expect(snapshot.view?.namespaces).toHaveLength(1)
    expect(snapshot.error).toBe('boom')
  })
})

describe('settings navigation', () => {
  it('jumps the plugins entry to the plugins panel and stays in the overlay otherwise', () => {
    const calls: string[] = []
    selectSettingsSection('plugins', (id) => { calls.push(`select:${id}`) }, () => { calls.push('close') }, () => { calls.push('openPlugins') })
    expect(calls).toEqual(['close', 'openPlugins'])
    calls.length = 0
    selectSettingsSection('models', (id) => { calls.push(`select:${id}`) }, () => { calls.push('close') }, () => { calls.push('openPlugins') })
    expect(calls).toEqual(['select:models'])
  })
})

describe('config form', () => {
  function harness(answers: (SettingsNamespaceView | Error)[], startRevision: number) {
    const mirror = new SettingsDescribeMirror(describeQueue([modelNamespace('a', { x: 1 }, startRevision)]))
    const writes: { ops: readonly SettingsPathOp[], revision: number | undefined }[] = []
    const controller = new ConfigFormController('a', mirror, async (_ns, ops, revision) => {
      writes.push({ ops, revision })
      const next = answers.shift()
      if (next instanceof Error) throw next
      if (next === undefined) throw new Error('unscripted write')
      return next
    })
    return { mirror, controller, writes }
  }

  it('reports an array section as unavailable', async () => {
    const mirror = new SettingsDescribeMirror(describeQueue([modelNamespace('a', [1, 2, 3])]))
    const controller = new ConfigFormController('a', mirror, async () => view('a', {}))
    await mirror.ensure()
    expect(controller.getSnapshot().status).toBe('unavailable')
  })

  it('treats a served null section as an empty editable object', async () => {
    const mirror = new SettingsDescribeMirror(describeQueue([{
      writable: true,
      hasDocument: true,
      namespaces: [{ ...view('a', null), schema: { type: 'object', properties: {} } }],
    }]))
    const controller = new ConfigFormController('a', mirror, async () => view('a', {}))
    await mirror.ensure()
    expect(controller.getSnapshot().status).toBe('ready')
    expect(controller.getSnapshot().value).toEqual({})
  })

  it('localizes shipped presets and deduplicates composition rows', () => {
    expect(presetDisplay({ id: 'standard', name: 'Standard mode', description: 'English' }).name).toBe('标准模式')
    expect(presetDisplay({ id: 'chat', name: 'Chat mode', description: 'English' }).name).toBe('聊天模式')
    expect(presetDisplay({ id: 'custom', name: 'My preset', description: 'Mine' })).toEqual({ name: 'My preset', description: 'Mine' })
    const rows = compositionDisplayRows([
      { entryId: null, moduleName: 'fr-shell', enabled: true },
      { entryId: null, moduleName: 'fr-shell', enabled: false },
      { entryId: null, moduleName: 'fr-time-context', enabled: true },
    ])
    expect(rows).toEqual([
      { name: 'Shell', enabled: true },
      { name: '时间上下文', enabled: true },
    ])
  })

  it('fences a successor write with the superseded write revision', async () => {
    const { mirror, controller, writes } = harness([
      view('a', { x: 2 }, 5),
      view('a', { x: 3 }, 6),
    ], 4)
    await mirror.ensure()
    const first = controller.set('x', 2)
    const second = controller.set('x', 3)
    await Promise.all([first, second])
    expect(writes).toHaveLength(2)
    expect(writes[0]?.revision).toBe(4)
    // The first write is superseded by the second, so the successor fences on
    // the revision the first already answered with.
    expect(writes[1]?.revision).toBe(5)
  })

  it('recovers with a mirror read when a write conflicts', async () => {
    const { mirror, controller } = harness([new Error('settings/conflict: moved')], 1)
    await mirror.ensure()
    let reads = 0
    mirror.subscribe(() => {})
    const originalLoad = mirror.load.bind(mirror)
    mirror.load = () => {
      reads += 1
      return originalLoad()
    }
    const landed = await controller.set('x', 9)
    expect(landed).toBe(false)
    expect(reads).toBe(1)
  })
})

describe('staged settings form', () => {
  function formWith(value: Record<string, unknown>, base: Record<string, unknown>, user: Record<string, unknown> | null) {
    const mirror = new SettingsDescribeMirror(describeQueue([
      {
        writable: true,
        hasDocument: true,
        namespaces: [{ ...view('a', value), base, user: user ?? null }],
      },
    ]))
    const ops: { ops: readonly SettingsPathOp[], revision: number | undefined }[] = []
    const controller = new ConfigFormController('a', mirror, async (_ns, sent, revision) => {
      ops.push({ ops: sent, revision })
      return view('a', value, 1)
    })
    const model = new SettingsFormModel(controller, [settingsNumberField('n'), settingsTextField('t')])
    return { mirror, controller, model, ops }
  }

  it('marks a field overridden by user-layer presence, not value equality', async () => {
    const { mirror, model } = formWith({ n: 10 }, { n: 10 }, { n: 10 })
    await mirror.ensure()
    expect(model.field('n').overridden).toBe(true)
    expect(model.field('n').text).toBe('10')
  })

  it('plans no write for a draft equal to the shown value', async () => {
    const { mirror, model, ops } = formWith({ n: 10 }, { n: 10 }, null)
    await mirror.ensure()
    model.edit('n', '10')
    await model.save()
    expect(ops).toHaveLength(0)
    expect(model.shell().dirty).toBe(false)
  })

  it('clears an overridden field but not a field with no user layer', async () => {
    const { mirror, model, ops } = formWith({ n: 10, t: 'x' }, { n: 8, t: 'x' }, { n: 10 })
    await mirror.ensure()
    model.resetField('n')
    model.resetField('t')
    await model.save()
    const sent = ops.flatMap(entry => entry.ops)
    expect(sent).toEqual([{ op: 'unset', path: ['n'] }])
  })

  it('blocks the save on an invalid draft', async () => {
    const { mirror, model, ops } = formWith({ n: 10 }, { n: 10 }, null)
    await mirror.ensure()
    model.edit('n', 'abc')
    expect(model.shell().invalid).toBe(true)
    await model.save()
    expect(ops).toHaveLength(0)
  })

  it('treats a null user layer as "no overrides" instead of crashing', async () => {
    // The host answers `user: null` whenever no user layer exists — the common
    // fresh-install shape — so reading a field must not probe a null container.
    const { mirror, model } = formWith({ n: 10 }, { n: 10 }, null)
    await mirror.ensure()
    const state = model.field('n')
    expect(state.text).toBe('10')
    expect(state.overridden).toBe(false)
  })

  it('stages the composition base value on reset', async () => {
    const { mirror, model, ops } = formWith({ t: 'user' }, { t: 'base' }, { t: 'user' })
    await mirror.ensure()
    model.resetField('t')
    expect(model.field('t').text).toBe('base')
    await model.save()
    expect(ops.flatMap(entry => entry.ops)).toEqual([{ op: 'unset', path: ['t'] }])
  })
})

describe('JSON schema field tree', () => {
  const schema = {
    type: 'object',
    properties: {
      port: {
        anyOf: [
          { type: ['integer', 'null'], minimum: 0, maximum: 65535, description: 'Listen port' },
          { $ref: '#/$defs/loaderExpression' },
        ],
      },
      compression: {
        anyOf: [
          { type: ['string', 'null'], enum: ['none', 'gzip'], default: 'none' },
          { $ref: '#/$defs/loaderExpression' },
        ],
      },
    },
  }

  it('lists declared fields and resolves an integer node', () => {
    expect(declaredFieldsOf(schema)).toEqual(['port', 'compression'])
    const port = fieldNodeOf(schema, 'port')
    expect(port?.type).toBe('integer')
    expect(port?.minimum).toBe(0)
    expect(port?.maximum).toBe(65535)
  })

  it('exposes an enum as choices and never the loader expression', () => {
    const compression = fieldNodeOf(schema, 'compression')
    expect(compression?.choices).toEqual(['none', 'gzip'])
  })

  it('returns null for an undeclared field', () => {
    expect(fieldNodeOf(schema, 'nope')).toBeNull()
  })

  it('reads a nested protocol enum through the providers dict', () => {
    const withProviders = {
      type: 'object',
      properties: {
        providers: {
          type: 'object',
          additionalProperties: {
            type: 'object',
            properties: { api: { enum: ['openai-completions', 'openai-responses'] } },
          },
        },
      },
    }
    expect(protocolChoices(withProviders)).toEqual(['openai-completions', 'openai-responses'])
  })

  it('walks a string-key path', () => {
    expect(getPath({ a: { b: [10, 20] } }, ['a', 'b', '1'])).toBe(20)
  })
})

describe('provider directory', () => {
  it('joins declared providers with live routes without duplicating a row', () => {
    const rows = joinProviderDirectory(
      [{ id: 'deepseek-official', name: 'DeepSeek' }],
      [{
        provider: 'deepseek-official',
        displayName: 'DeepSeek',
        settingsNs: 'llm-primary',
        settingsPath: [],
      }],
    )
    expect(rows).toHaveLength(1)
    expect(rows[0]?.active).toBe(true)
    expect(rows[0]?.settingsNs).toBe('llm-primary')
  })

  it('appends a route-only provider with no settings address', () => {
    const rows = joinProviderDirectory(
      [{ id: 'openai', name: 'OpenAI' }],
      [],
    )
    expect(rows).toHaveLength(1)
    expect(rows[0]?.settingsNs).toBe('')
  })

  it('derives the credential reference when the profile names none', () => {
    expect(deriveKeyRef('minimax-cn')).toBe('MINIMAX_CN_API_KEY')
    const entry = { provider: 'openai', displayName: 'OpenAI', settingsNs: 'llm-openai', settingsPath: [], active: true }
    expect(apiKeyRefOf(entry, {})).toBe('OPENAI_API_KEY')
    expect(apiKeyRefOf(entry, { 'api-key-env': 'MY_KEY' })).toBe('MY_KEY')
  })
})

describe('appearance preference', () => {
  function storage(seed: Record<string, string> = {}): AppearanceStorage & { rows: Map<string, string> } {
    const rows = new Map(Object.entries(seed))
    return {
      rows,
      getItem: key => rows.get(key) ?? null,
      setItem: (key, value) => {
        rows.set(key, value)
      },
    }
  }

  function dom(): AppearanceDom & { dark: boolean | undefined, variables: Map<string, string | null> } {
    const variables = new Map<string, string | null>()
    return {
      variables,
      dark: undefined,
      setDark(active) {
        this.dark = active
      },
      setVariable(name, value) {
        variables.set(name, value)
      },
    }
  }

  it('defaults to system and never writes settings', () => {
    const store = storage()
    const state = readAppearance(store)
    expect(state.preference).toBe('system')
    expect(store.rows.has('fr-theme-preference')).toBe(false)
  })

  it('persists a preference and applies dark to the document', () => {
    const store = storage()
    const next = writeAppearance({ preference: 'dark' }, store)
    expect(store.rows.get('fr-theme-preference')).toBe('dark')
    const target = dom()
    applyAppearance(next, target, () => false)
    expect(target.dark).toBe(true)
  })

  it('resolves system against the media query', () => {
    expect(resolvesDark('system', true)).toBe(true)
    expect(resolvesDark('system', false)).toBe(false)
    expect(resolvesDark('light', true)).toBe(false)
  })

  it('clamps a font size into its role bounds', () => {
    const store = storage({ 'fr-font-size-text': '999' })
    const state = readAppearance(store)
    expect(state.fontSizes.text).toBe(22)
  })
})

describe('settings sections render', () => {
  const webSchema = {
    type: 'object',
    properties: {
      port: { anyOf: [{ type: ['integer', 'null'], minimum: 0, maximum: 65535 }, { $ref: '#/$defs/loaderExpression' }] },
      compression: { anyOf: [{ type: ['string', 'null'], enum: ['none', 'gzip'] }, { $ref: '#/$defs/loaderExpression' }] },
    },
  }

  it('renders the declared fields, marks only the user-layer override, and cubes an enum', async () => {
    const mirror = new SettingsDescribeMirror(describeQueue([
      {
        writable: true,
        hasDocument: true,
        namespaces: [{
          ns: 'web-entry',
          autoGenerate: true,
          schema: webSchema,
          value: { port: 3080, compression: 'gzip' },
          base: { port: 3080, compression: 'none' },
          user: { compression: 'gzip' },
          applies: 'live',
          secrets: [],
          revision: 2,
        }],
      },
    ]))
    await mirror.ensure()
    const controller = new ConfigFormController('web-entry', mirror, async () => view('web-entry', {}))
    const specs = schemaFieldSpecs(webSchema)
    const model = new SettingsFormModel(controller, specs)
    const markup = renderToStaticMarkup(createElement(SchemaSection, {
      title: 'Web 服务',
      description: '装配行 web-entry',
      schema: webSchema,
      model,
      state: {
        available: true,
        writable: true,
        dirty: false,
        invalid: false,
        saving: false,
        failed: false,
        saved: false,
        fields: new Map(specs.map(spec => [spec.field, model.field(spec.field)])),
      },
    }))
    expect(markup).toContain('port')
    expect(markup).toContain('compression')
    // Only the field the user layer carries shows the override badge.
    expect(markup.match(/已覆盖/g)?.length ?? 0).toBe(1)
    // The enum is rendered as choice cubes, and no loader expression leaks in.
    expect(markup).toContain('settingsCubes')
    expect(markup).toContain('gzip')
    expect(markup).not.toContain('loaderExpression')
  })

  it('renders the unavailable line instead of controls when the section is absent', () => {
    const markup = renderToStaticMarkup(createElement(SettingsForm, {
      state: { available: false, writable: false, dirty: false, invalid: false, saving: false, failed: false, saved: false },
      onSave: () => {},
      onDiscard: () => {},
      children: null,
    }))
    expect(markup).toContain('role="status"')
    expect(markup).not.toContain('settingsSave')
  })

  it('states the restart-to-apply fact after a landed save', () => {
    const markup = renderToStaticMarkup(createElement(SettingsForm, {
      state: { available: true, writable: true, dirty: false, invalid: false, saving: false, failed: false, saved: true },
      onSave: () => {},
      onDiscard: () => {},
      children: null,
    }))
    expect(markup).toContain('已保存，重启后生效')
  })
})

describe('credential field (D22/D31/D32)', () => {
  it('names the field itself and carries the env reference in the placeholder', () => {
    const markup = renderToStaticMarkup(createElement(SettingsSecretField, {
      id: 'key-test',
      label: 'API 密钥',
      text: '',
      placeholder: '留空使用环境认证（DEEPSEEK_OFFICIAL_API_KEY）',
      configured: false,
      savedCredential: false,
      stateLabel: '未配置',
      hint: '凭据只写不回显；留空保存即保持现状',
      disabled: false,
      onEdit: () => {},
    }))
    // The title is the field's own name; the env name is not repeated there.
    expect(markup).toContain('settingsKeyLabel')
    expect(markup).toContain('API 密钥')
    expect(markup).not.toContain('凭据 DEEPSEEK_OFFICIAL_API_KEY')
    // The fallback rides the placeholder, and the masked input starts blank.
    expect(markup).toContain('placeholder="留空使用环境认证（DEEPSEEK_OFFICIAL_API_KEY）"')
    expect(markup).toContain('type="password"')
    // No draft, no reveal toggle.
    expect(markup).not.toContain('settingsKeyToggle')
  })


  it('starts a changed draft masked and drops the reveal when the text changes', () => {
    // The reveal holds the exact value it unmasked (`revealedValue === text`),
    // so an edit after revealing falls back to the masked form — a pasted
    // replacement never renders in cleartext (the dsh ApiKeyInput invariant).
    const markup = renderToStaticMarkup(createElement(SettingsSecretField, {
      id: 'key-test',
      label: 'API 密钥',
      text: 'sk-new',
      placeholder: '…',
      configured: true,
      savedCredential: true,
      stateLabel: '已配置',
      hint: '…',
      disabled: false,
      onEdit: () => {},
    }))
    expect(markup).toContain('type="password"')
    expect(markup).toContain('aria-label="显示密钥"')
  })

  it('reveals an entered draft through the eye toggle', () => {
    const markup = renderToStaticMarkup(createElement(SettingsSecretField, {
      id: 'key-test',
      label: 'API 密钥',
      text: 'sk-test',
      placeholder: '…',
      configured: true,
      savedCredential: true,
      stateLabel: '已配置',
      hint: '…',
      disabled: false,
      onEdit: () => {},
    }))
    expect(markup).toContain('settingsKeyToggle')
    expect(markup).toContain('settingsKeyInputFilled')
    expect(markup).toContain('aria-label="显示密钥"')
    expect(markup).toContain('settingsTag')
  })
})

describe('JSON object/array fields (mcp-manager servers)', () => {
  const serversSchema = {
    type: 'object',
    properties: {
      servers: {
        type: 'object',
        additionalProperties: { type: 'object' },
        description: 'Managed servers keyed by server name.',
      },
    },
  }

  it('formats objects as JSON, parses valid objects and rejects wrong shapes', () => {
    const spec = settingsJsonField('servers', 'object')
    expect(spec.format({ github: { transport: 'stdio', command: 'npx' } }))
      .toBe('{\n  "github": {\n    "transport": "stdio",\n    "command": "npx"\n  }\n}')
    expect(spec.parse('{"github":{"transport":"stdio"}}'))
      .toEqual({ kind: 'set', value: { github: { transport: 'stdio' } } })
    expect(spec.parse('')).toEqual({ kind: 'clear' })
    expect(spec.parse('{bad json')).toBeUndefined()
    expect(spec.parse('[]')).toBeUndefined()
    expect(spec.parse('"text"')).toBeUndefined()
  })

  it('keeps an array root an array and rejects an object root', () => {
    const spec = settingsJsonField('items', 'array')
    expect(spec.format(['a', 'b'])).toBe('[\n  "a",\n  "b"\n]')
    expect(spec.parse('["a"]')).toEqual({ kind: 'set', value: ['a'] })
    expect(spec.parse('{"a":1}')).toBeUndefined()
  })

  it('renders an object field as a multi-line textarea in a schema section', async () => {
    const mirror = new SettingsDescribeMirror(describeQueue([
      {
        writable: true,
        hasDocument: true,
        namespaces: [{
          ns: 'mcp-manager',
          autoGenerate: true,
          schema: serversSchema,
          value: { servers: { github: { transport: 'stdio', command: 'npx' } } },
          base: { servers: {} },
          user: null,
          applies: 'restart',
          secrets: [],
          revision: 0,
        }],
      },
    ]))
    await mirror.ensure()
    const controller = new ConfigFormController('mcp-manager', mirror, async () => view('mcp-manager', {}))
    const specs = schemaFieldSpecs(serversSchema)
    expect(specs).toHaveLength(1)
    const model = new SettingsFormModel(controller, specs)
    const markup = renderToStaticMarkup(createElement(SchemaSection, {
      title: 'MCP 服务器',
      description: '装配行 mcp-manager',
      schema: serversSchema,
      model,
      state: {
        available: true,
        writable: true,
        dirty: false,
        invalid: false,
        saving: false,
        failed: false,
        saved: false,
        fields: new Map(specs.map(spec => [spec.field, model.field(spec.field)])),
      },
    }))
    expect(markup).toContain('settingsTextarea')
    expect(markup).toContain('servers')
    expect(markup).toContain('&quot;transport&quot;: &quot;stdio&quot;')
  })
})
