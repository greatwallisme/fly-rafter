import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { AuxiliaryModels } from '../../src/components/settings/models/AuxiliaryModels.tsx'
import { zh } from '../../src/components/settings/models/locales.ts'
import { protocolChoices, reasoningLevelChoices } from '../../src/components/settings/models/store.ts'
import { providerNamespace } from '../../src/components/settings/models/CustomProviderCard.tsx'
import { createModelsOperations } from '../../src/components/settings/models/operations.ts'
import { schemaOperations } from '../../src/components/settings/schema-operations.ts'
import { ModelsSettingsStore } from '../../src/components/settings/models/store.ts'
import { SettingsDescribeMirror } from '../../src/state/settings-mirror.ts'
import type { SettingsDescribeValue, SettingsNamespaceView } from '../../src/api/settings.ts'
import type { ModelCatalogValue } from '../../src/api/model-directory.ts'
import type { RpcCaller } from '../../src/transport/rpc.ts'

const schema = {
  anyOf: [{ type: ['object', 'null'], properties: {
    providers: { anyOf: [{ type: ['object', 'null'], additionalProperties: {
      description: 'profile',
      anyOf: [{ type: ['object', 'null'], properties: {
        api: { anyOf: [{ type: ['string', 'null'], enum: ['openai-completions', 'openai-responses'] }, { $ref: '#/$defs/loaderExpression' }] },
      } }, { $ref: '#/$defs/loaderExpression' }],
    } }, { $ref: '#/$defs/loaderExpression' }] },
  } }, { $ref: '#/$defs/loaderExpression' }],
}

function view(ns: string, revision = 0): SettingsNamespaceView {
  return { ns, autoGenerate: true, schema, value: {}, base: {}, user: null, applies: 'live', secrets: [], revision }
}

describe('Models settings adapter', () => {
  it('reads protocol choices through nullable wrappers and dict values', () => {
    const namespace = view('llm-openai')
    expect(protocolChoices(namespace, schemaOperations)).toEqual(['openai-completions', 'openai-responses'])
    expect(reasoningLevelChoices(namespace, schemaOperations)).toEqual([])
    expect(reasoningLevelChoices({ ...namespace, schema: { ...schema, anyOf: [{ type: ['object','null'], properties: { providers: { anyOf: [{ type: ['object','null'], additionalProperties: { anyOf: [{ type: ['object','null'], properties: { models: { anyOf: [{ type: ['array','null'], items: { anyOf: [{ type: ['object','null'], properties: { 'reasoning-efforts': { anyOf: [{ type: ['object','null'] }] } } }] } }] } } }] } }] } } }] } }, schemaOperations)).toEqual(['off','minimal','low','medium','high','xhigh','max'])
  })

  it('refreshes the models snapshot when the describe mirror changes', async () => {
    const mirror = new SettingsDescribeMirror(async () => ({ writable: true, hasDocument: true, namespaces: [view('llm-openai', 1)] }))
    await mirror.ensure()
    const rpc: RpcCaller = { call: async () => ({ ok: true, value: { providers: [] } }) }
    const store = new ModelsSettingsStore(rpc, schemaOperations, mirror)
    await store.load()
    mirror.acceptView(view('llm-openai', 2))
    expect(mirror.namespace('llm-openai')?.revision).toBe(2)
  })

  it('routes each protocol to the provider that serves it', () => {
    expect(providerNamespace('openai-completions')).toBe('llm-openai')
    expect(providerNamespace('openai-responses')).toBe('llm-openai')
    expect(providerNamespace('anthropic-messages')).toBe('llm-anthropic')
  })

  it('folds a write answer into the describe mirror', async () => {
    const next = view('llm-openai', 2)
    const describeValue: SettingsDescribeValue = { writable: true, hasDocument: true, namespaces: [view('llm-openai', 1)] }
    const mirror = new SettingsDescribeMirror(async () => describeValue)
    await mirror.ensure()
    const rpc: RpcCaller = { call: async () => ({ ok: true, value: next }) }
    const outcome = await createModelsOperations(rpc, mirror).writeSettings('llm-openai', [], 1)
    expect(outcome).toEqual({ kind: 'written', view: next })
    expect(mirror.namespace('llm-openai')?.revision).toBe(2)
  })

  it('preserves settings-conflict as a conflict rather than a generic refusal', async () => {
    const describeValue: SettingsDescribeValue = { writable: true, hasDocument: true, namespaces: [] }
    const mirror = new SettingsDescribeMirror(async () => describeValue)
    const rpc: RpcCaller = { call: async () => ({ ok: false, error: { code: 'settings/conflict', message: 'moved', details: {} } }) }
    const outcome = await createModelsOperations(rpc, mirror).writeSettings('llm-openai', [], 1)
    expect(outcome).toEqual({ kind: 'conflict', message: 'moved' })
  })

  it('surfaces credential refusal text without inviting a settings rewrite', async () => {
    const describeValue: SettingsDescribeValue = { writable: true, hasDocument: true, namespaces: [] }
    const mirror = new SettingsDescribeMirror(async () => describeValue)
    const rpc: RpcCaller = { call: async () => ({ ok: false, error: { code: 'credentials/read-only', message: 'credential refused', details: {} } }) }
    expect(await createModelsOperations(rpc, mirror).storeCredential('KEY', 'secret')).toBe('credential refused')
  })
})

describe('Auxiliary models settings', () => {
  const auxiliaryCatalog = {
    default: { provider: 'alpha', model: 'a-1' },
    auxiliarySlots: [{
      settingsNs: 'auxiliary-model-session-title',
      notice: 'sessionLog',
      id: 'session-title',
      label: { en: 'Session titles', zh: '会话标题' },
      defaultModel: 'auxiliary',
      defaultEffort: 'lowest',
    }],
    auxiliaryAutomatic: { provider: 'alpha', model: 'a-1' },
    routableProviders: ['alpha'],
    groups: [{ id: 'alpha', name: 'Alpha', models: [{ id: 'a-1', name: 'A One' }] }],
    failures: [],
  }

  function auxiliaryRpc(catalog = auxiliaryCatalog): RpcCaller {
    return {
      call: async (_channel, endpoint) => {
        if (endpoint === 'llm/listProviders') return { ok: true, value: { providers: [{ id: 'alpha', name: 'Alpha' }] } }
        if (endpoint === 'llm/listConfigurableProviders') return { ok: true, value: { providers: [] } }
        if (endpoint === 'credentials/describe') return { ok: true, value: {} }
        if (endpoint === 'models/catalog') return { ok: true, value: catalog }
        return { ok: true, value: {} }
      },
    }
  }

  it('joins the auxiliary namespace with the model catalog', async () => {
    const namespace = { ...view('auxiliary-model', 3), value: { model: 'automatic' } }
    const mirror = new SettingsDescribeMirror(async () => ({
      writable: true,
      hasDocument: true,
      namespaces: [namespace, view('auxiliary-model-session-title', 2)],
    }))
    await mirror.ensure()
    const store = new ModelsSettingsStore(auxiliaryRpc(), schemaOperations, mirror)
    await store.load()
    const state = store.store.getSnapshot()
    expect(state.auxiliary).toBeDefined()
    if (state.auxiliary === undefined || 'error' in state.auxiliary) throw new Error('expected auxiliary data')
    expect(state.auxiliary.namespace.ns).toBe('auxiliary-model')
    expect(state.auxiliary.catalog.auxiliarySlots?.[0]?.id).toBe('session-title')
    expect(state.auxiliary.catalog.auxiliaryAutomatic).toEqual({ provider: 'alpha', model: 'a-1' })
    expect(store.slotLabel({ en: 'Session titles', zh: '会话标题' })).toBe('会话标题')
  })

  it('records the catalog failure when the auxiliary read fails', async () => {
    const mirror = new SettingsDescribeMirror(async () => ({
      writable: true,
      hasDocument: true,
      namespaces: [view('auxiliary-model', 1)],
    }))
    const rpc: RpcCaller = {
      call: async (_channel, endpoint) => {
        if (endpoint === 'llm/listProviders') return { ok: true, value: { providers: [] } }
        if (endpoint === 'llm/listConfigurableProviders') return { ok: true, value: { providers: [] } }
        if (endpoint === 'credentials/describe') return { ok: true, value: {} }
        if (endpoint === 'models/catalog') return { ok: false, error: { code: 'gateway/internal', message: 'catalog unavailable', details: {} } }
        return { ok: true, value: {} }
      },
    }
    await mirror.ensure()
    const store = new ModelsSettingsStore(rpc, schemaOperations, mirror)
    await store.load()
    const state = store.store.getSnapshot()
    expect(state.auxiliary).toEqual({ error: 'catalog unavailable' })
  })

  it('omits the auxiliary section when the catalog has no slots', async () => {
    const mirror = new SettingsDescribeMirror(async () => ({
      writable: true,
      hasDocument: true,
      namespaces: [view('auxiliary-model', 1)],
    }))
    const { auxiliarySlots: _slots, auxiliaryAutomatic: _automatic, ...withoutAuxiliary } = auxiliaryCatalog
    const store = new ModelsSettingsStore(auxiliaryRpc(withoutAuxiliary as typeof auxiliaryCatalog), schemaOperations, mirror)
    await store.load()
    expect(store.store.getSnapshot().auxiliary).toBeUndefined()
  })
})

describe('AuxiliaryModels component', () => {
  it('renders the shared default row with the resolved model and effort', () => {
    const namespace = { ...view('auxiliary-model', 1), value: { model: { provider: 'alpha', model: 'a-1' } } }
    const namespaceWithEffort = { ...namespace, value: { ...namespace.value, reasoningEffort: 'high' } }
    const catalog = {
      default: { provider: 'alpha', model: 'a-1' },
      auxiliarySlots: [],
      auxiliaryAutomatic: { provider: 'alpha', model: 'a-1' },
      routableProviders: ['alpha'],
      groups: [{ id: 'alpha', name: 'Alpha', models: [{ id: 'a-1', name: 'A One', reasoning: { efforts: [{ id: 'low', name: 'Low' }, { id: 'high', name: 'High' }] } }] }],
      failures: [],
    }
    const html = renderToStaticMarkup(createElement(AuxiliaryModels, {
      schema: schemaOperations,
      slotLabel: label => typeof label === 'string' ? label : label.zh ?? label.en ?? '',
      reload: async () => null,
      save: async () => ({ kind: 'refused' as const, message: 'unused' }),
      data: { catalog, namespace: namespaceWithEffort },
      readOnly: false,
      loading: false,
      t: key => zh[key],
    }))
    expect(html).toContain('辅助模型')
    expect(html).toContain('默认辅助模型')
    expect(html).toContain('A One · Alpha')
    expect(html).toContain('High')
  })

  it('renders a task row with its localized label and privacy notice', () => {
    const shared = { ...view('auxiliary-model', 1), value: { model: 'automatic' } }
    const taskNamespace = { ...view('auxiliary-model-session-title', 2), value: { task: 'session-title', model: 'auxiliary' } }
    const catalog: ModelCatalogValue = {
      default: { provider: 'alpha', model: 'a-1' },
      auxiliarySlots: [{
        settingsNs: 'auxiliary-model-session-title',
        notice: 'sessionLog',
        id: 'session-title',
        label: { en: 'Session titles', zh: '会话标题' },
        defaultModel: 'auxiliary',
        defaultEffort: 'lowest',
      }],
      auxiliaryAutomatic: 'primary',
      routableProviders: ['alpha'],
      groups: [{ id: 'alpha', name: 'Alpha', models: [{ id: 'a-1', name: 'A One' }] }],
      failures: [],
    }
    const html = renderToStaticMarkup(createElement(AuxiliaryModels, {
      schema: schemaOperations,
      slotLabel: label => typeof label === 'string' ? label : label.zh ?? label.en ?? '',
      reload: async () => null,
      save: async () => ({ kind: 'refused' as const, message: 'unused' }),
      tasks: [{
        settingsNs: 'auxiliary-model-session-title',
        notice: 'sessionLog',
        id: 'session-title',
        label: { en: 'Session titles', zh: '会话标题' },
        defaultModel: 'auxiliary',
        defaultEffort: 'lowest',
        namespace: taskNamespace,
      }],
      data: { catalog, namespace: shared },
      readOnly: false,
      loading: false,
      t: key => zh[key],
    }))
    expect(html).toContain('标题总结模型')
    expect(html).toContain('使用辅助模型')
    expect(html).toContain('生成标题时，请求可能发给其他提供方')
    expect(html).not.toContain('默认辅助模型')
  })
})
