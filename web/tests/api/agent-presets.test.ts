/** The agent-preset api surface contract (9g): the roster/compositions
 * normalization, the select passthrough, and the default-preset write's
 * wholesale-override patch (the deployment `default` rides the write so
 * the settings document keeps a valid row).
 */

import { describe, expect, it } from 'vitest'
import {
  AGENT_PRESET_SETTINGS_NS,
  agentPresetCompositions,
  agentPresetRoster,
  agentPresetSelect,
  writeDefaultPreset,
} from '../../src/api/agent-presets.ts'
import { ApiError } from '../../src/api/rpc.ts'
import type { SettingsDescribeValue } from '../../src/api/settings.ts'

/** A scripted caller keyed by endpoint (the last payload recorded). */
function scripted(handlers: Record<string, (args: unknown) => unknown>) {
  const payloads: Record<string, unknown> = {}
  return {
    payloads,
    async call(_channel: string, endpoint: string, payload: unknown) {
      const args = (payload as { args?: unknown }).args
      payloads[endpoint] = args
      const handler = handlers[endpoint]
      if (handler === undefined) throw new ApiError('gateway/invocation-unavailable', `no handler for ${endpoint}`, {})
      return { ok: true as const, value: handler(args) }
    },
  }
}

describe('agentPresetRoster', () => {
  it('normalizes the presets array', async () => {
    const rpc = scripted({
      'agentPresets/remoteExportList': () => ({
        presets: [{ id: 'standard', isDefault: true, name: 'Standard' }],
      }),
    })
    const roster = await agentPresetRoster(rpc as never)
    expect(roster.presets).toEqual([{ id: 'standard', isDefault: true, name: 'Standard' }])
    expect(rpc.payloads['agentPresets/remoteExportList']).toEqual({})
  })

  it('answers an empty roster when the reply omits presets', async () => {
    const rpc = scripted({ 'agentPresets/remoteExportList': () => ({}) })
    const roster = await agentPresetRoster(rpc as never)
    expect(roster.presets).toEqual([])
  })
})

describe('agentPresetCompositions', () => {
  it('normalizes the agentPresets groups', async () => {
    const rpc = scripted({
      'agentPresets/compositionInventory': () => ({
        agentPresets: [{
          id: 'ptc',
          isDefault: false,
          rows: [{ entryId: 'plan-mode', moduleName: 'fr-ptc', enabled: true }],
        }],
      }),
    })
    const groups = await agentPresetCompositions(rpc as never)
    expect(groups).toHaveLength(1)
    expect(groups[0]?.rows[0]?.moduleName).toBe('fr-ptc')
  })

  it('answers empty when the reply omits groups', async () => {
    const rpc = scripted({ 'agentPresets/compositionInventory': () => ({}) })
    expect(await agentPresetCompositions(rpc as never)).toEqual([])
  })
})

describe('agentPresetSelect', () => {
  it('passes the session id and preset verbatim and answers the committed id', async () => {
    const rpc = scripted({
      'agentPresets/select': (args) => ({
        agentPreset: (args as { agentPreset: string }).agentPreset,
      }),
    })
    const committed = await agentPresetSelect(rpc as never, 'session-x', 'ptc')
    expect(committed).toBe('ptc')
    expect(rpc.payloads['agentPresets/select']).toEqual({ agentId: 'session-x', agentPreset: 'ptc' })
  })

  it('raises the registry refusal verbatim', async () => {
    const rpc = scripted({
      'agentPresets/select': () => {
        throw new ApiError('agent-preset/locked', 'the preset is locked', {})
      },
    })
    await expect(agentPresetSelect(rpc as never, 'session-x', 'minimal'))
      .rejects.toMatchObject({ code: 'agent-preset/locked' })
  })
})

describe('writeDefaultPreset', () => {
  const describeValue: SettingsDescribeValue = {
    writable: true,
    hasDocument: true,
    namespaces: [{
      ns: AGENT_PRESET_SETTINGS_NS,
      autoGenerate: false,
      schema: null,
      value: { default: 'standard' },
      base: { default: 'standard' },
      user: null,
      applies: 'restart',
      secrets: [],
      revision: 0,
    }],
  }

  it('carries the deployment default back in the patch', async () => {
    const rpc = scripted({
      'settings/describe': () => describeValue,
      'settings/update': () => ({ ns: AGENT_PRESET_SETTINGS_NS }),
    })
    const failure = await writeDefaultPreset(rpc as never, 'minimal')
    expect(failure).toBeUndefined()
    expect(rpc.payloads['settings/update']).toEqual({
      ns: AGENT_PRESET_SETTINGS_NS,
      patch: { default: 'standard', 'selected-default': 'minimal' },
    })
  })

  it('falls back to the boot base when the user layer lost the default key', async () => {
    // A hand-edited document whose user row carries only
    // `selected-default`: the wholesale override drops `default` from
    // `value`, so the write must read the boot fact from `base`.
    const overwritten: SettingsDescribeValue = {
      writable: true,
      hasDocument: true,
      namespaces: [{
        ns: AGENT_PRESET_SETTINGS_NS,
        autoGenerate: false,
        schema: null,
        value: { 'selected-default': 'ptc' },
        base: { default: 'standard' },
        user: { 'selected-default': 'ptc' },
        applies: 'restart',
        secrets: [],
        revision: 1,
      }],
    }
    const rpc = scripted({
      'settings/describe': () => overwritten,
      'settings/update': () => ({ ns: AGENT_PRESET_SETTINGS_NS }),
    })
    const failure = await writeDefaultPreset(rpc as never, 'minimal')
    expect(failure).toBeUndefined()
    expect(rpc.payloads['settings/update']).toEqual({
      ns: AGENT_PRESET_SETTINGS_NS,
      patch: { default: 'standard', 'selected-default': 'minimal' },
    })
  })

  it('refuses when the describe cannot read the deployment default', async () => {
    const rpc = scripted({
      'settings/describe': () => ({ writable: true, hasDocument: true, namespaces: [] }),
    })
    const failure = await writeDefaultPreset(rpc as never, 'minimal')
    expect(failure).toBeDefined()
    expect(rpc.payloads['settings/update']).toBeUndefined()
  })

  it('returns the write refusal message', async () => {
    const rpc = scripted({
      'settings/describe': () => describeValue,
      'settings/update': () => {
        throw new ApiError('settings/rejected', 'the document could not be rewritten', {})
      },
    })
    const failure = await writeDefaultPreset(rpc as never, 'minimal')
    expect(failure).toBe('the document could not be rewritten')
  })
})
