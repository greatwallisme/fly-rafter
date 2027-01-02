/** The plugins API client: the experimental bundle switch rides the
 * `pluginManager.setPluginEnabled` face with the exact `{id, enabled}` args. */

import { describe, expect, it } from 'vitest'
import { pluginManagerSetPluginEnabled } from '../../src/api/plugins.ts'

describe('plugin manager setPluginEnabled client', () => {
  it('posts the row id and enabled flag and returns the change result', async () => {
    const payloads: Record<string, unknown> = {}
    const rpc = {
      async call(_channel: string, endpoint: string, payload: unknown) {
        payloads[endpoint] = (payload as { args?: unknown }).args
        return {
          ok: true,
          value: { changed: true, application: 'applied', stage: 'enable', target: 'session-auto-resume', enabled: true },
        }
      },
    }
    const result = await pluginManagerSetPluginEnabled(rpc as never, 'session-auto-resume', true)
    expect(payloads['pluginManager/setPluginEnabled']).toEqual({ id: 'session-auto-resume', enabled: true })
    expect(result.application).toBe('applied')
    expect(result.changed).toBe(true)
  })
})
