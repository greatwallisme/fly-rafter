/** The dsh terminal roster transitions: the opener's unseen Agent
 * terminals, the tab reconciliation (open new Agent terminals, close
 * ended Agent-controlled ones), and the consumed focus requests. */

import { describe, expect, it } from 'vitest'
import type { WebTerminalInfo } from '../../src/api/terminal.ts'
import {
  agentControlledIds,
  applyTerminalRoster,
  drainTerminalFocus,
  newAgentTerminals,
  requestTerminalFocus,
  type TerminalTab,
} from '../../src/components/terminal-roster.ts'

function info(id: string, overrides: Partial<WebTerminalInfo> = {}): WebTerminalInfo {
  return {
    id,
    title: id,
    shell: { path: '/bin/bash', args: ['-i'], name: 'bash' },
    cwd: '/tmp',
    cols: 80,
    rows: 24,
    state: 'running',
    exitCode: null,
    origin: 'user',
    control: 'user',
    ...overrides,
  }
}

describe('terminal roster opener', () => {
  it('surfaces only running Agent terminals not yet seen', () => {
    const seen = new Set(['a1'])
    const roster = [
      info('a1', { origin: 'agent', control: 'agent' }),
      info('a2', { origin: 'agent', control: 'agent' }),
      info('a3', { origin: 'agent', control: 'agent', state: 'exited', exitCode: 0 }),
      info('u1'),
    ]
    expect(newAgentTerminals(roster, seen).map((row) => row.id)).toEqual(['a2'])
  })
})

describe('terminal roster tab reconciliation', () => {
  it('adds running Agent terminals and adopts fresh terminal state', () => {
    const user = info('u1')
    const tabs: TerminalTab[] = [{ id: 'u1', info: user }]
    const roster = [
      info('u1', { title: 'renamed' }),
      info('a1', { origin: 'agent', control: 'agent' }),
      info('a2', { origin: 'agent', control: 'agent', state: 'exited', exitCode: 0 }),
    ]
    const next = applyTerminalRoster(tabs, roster, new Set())
    expect(next.added).toEqual(['a1'])
    expect(next.ended).toEqual([])
    expect(next.tabs.map((tab) => tab.id)).toEqual(['u1', 'a1'])
    expect(next.tabs[0]?.info?.title).toBe('renamed')
    expect([...next.agentControlled]).toEqual(['a1', 'a2'])
  })

  it('closes tabs of Agent-controlled terminals that left the roster', () => {
    const a1 = info('a1', { origin: 'agent', control: 'agent' })
    const u1 = info('u1')
    const tabs: TerminalTab[] = [{ id: 'a1', info: a1 }, { id: 'u1', info: u1 }]
    const next = applyTerminalRoster(tabs, [u1], agentControlledIds([a1]))
    expect(next.ended).toEqual(['a1'])
    expect(next.tabs.map((tab) => tab.id)).toEqual(['u1'])
    expect(next.added).toEqual([])
  })
})

describe('terminal focus requests', () => {
  it('drains each requested identity once in request order', () => {
    requestTerminalFocus('s1', 'a1')
    requestTerminalFocus('s1', 'a2')
    requestTerminalFocus('s1', 'a1')
    expect(drainTerminalFocus('s1')).toEqual(['a1', 'a2'])
    expect(drainTerminalFocus('s1')).toEqual([])
  })
})
