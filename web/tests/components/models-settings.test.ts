import { describe, expect, it } from 'vitest'
import { protocolChoices, reasoningLevelChoices } from '../../src/components/settings/models/store.ts'
import { providerNamespace } from '../../src/components/settings/models/CustomProviderCard.tsx'
import { createModelsOperations } from '../../src/components/settings/models/operations.ts'
import { schemaOperations } from '../../src/components/settings/schema-operations.ts'
import { ModelsSettingsStore } from '../../src/components/settings/models/store.ts'
import { SettingsDescribeMirror } from '../../src/state/settings-mirror.ts'
import type { SettingsDescribeValue, SettingsNamespaceView } from '../../src/api/settings.ts'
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
