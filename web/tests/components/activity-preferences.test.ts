/** Phase 13: real activity projections and General presentation preferences. */
import { describe, expect, it } from 'vitest'
import { activityDuration, formatDuration, formatExactDuration, formatTokens, subagentTimingOf, tokenTotal, tokenUsageOf } from '../../src/components/subagent-activity.ts'
import { parseSubagentChatAddress, subagentChatAddress } from '../../src/components/subagent-chat-address.ts'
import { refreshSessionProjections } from '../../src/api/projection-refresh.ts'
import { projectionStores } from '../../src/state/projections.ts'
import { presentationPolicyFor, readChatPreferences, shouldFoldTurn, writeChatPreferences } from '../../src/components/chat-preferences.ts'
import type { RpcCaller } from '../../src/transport/rpc.ts'
describe('subagent durable activity', () => {
  it('sums all four provider buckets and rejects malformed missing totals', () => {
    expect(tokenTotal(tokenUsageOf({ uncachedInputTokens: 100, outputTokens: 23, cacheReadTokens: 7, cacheWriteTokens: 2 }))).toBe(132)
    expect(tokenUsageOf({ uncachedInputTokens: 100 })).toBeUndefined()
    expect(tokenUsageOf({ uncachedInputTokens: 0, outputTokens: 0 })?.outputTokens).toBe(0)
  })
  it('scales tokens using dsh thresholds', () => {
    expect(formatTokens(999)).toBe('999'); expect(formatTokens(1_000)).toBe('1K')
    expect(formatTokens(1_234)).toBe('1.2K'); expect(formatTokens(1_234_567)).toBe('1.2M')
  })
  it('freezes elapsed activity when inactive and accumulates completed turns', () => {
    const timing = subagentTimingOf({ settledMs: 60_000, lastTurnCompleted: true, active: { since: 100_000, through: 250_000 } })
    expect(activityDuration(timing, false, 999_999)).toBe(210_000)
    expect(activityDuration(timing, true, 310_000)).toBe(210_000)
    expect(subagentTimingOf({ settledMs: 'bad' })).toBeUndefined()
  })
  it('formats scale-dependent compact and exact durations', () => {
    expect(formatDuration(9_000)).toBe('9秒')
    expect(formatDuration(61_000)).toBe('1分01秒')
    expect(formatDuration(3_661_000)).toBe('1小时01分01秒')
    expect(formatExactDuration(90_061_000)).toContain('01小时01分01秒')
  })
  it('hydrates from real session/projections with its watermark and permits refreshed upgrades', async () => {
    const id = `projection-test-${crypto.randomUUID()}`
    let seq = 3
    const rpc = (async () => ({ ok: true, value: { kind: 'sequenced', asOfSeq: seq, values: { subagentTiming: { settledMs: seq * 1000 } } } })) as RpcCaller
    await refreshSessionProjections(rpc, id)
    expect(projectionStores.store(id).get('subagentTiming')).toEqual({ settledMs: 3000 })
    projectionStores.store(id).apply('subagentTiming', { settledMs: 4 }, 4)
    expect(projectionStores.store(id).get('subagentTiming')).toEqual({ settledMs: 4 })
    seq = 5
    await refreshSessionProjections(rpc, id)
    expect(projectionStores.store(id).get('subagentTiming')).toEqual({ settledMs: 4 })
  })
  it('round-trips the dsh right-sidebar address and refuses non-chat resources', () => {
    expect(parseSubagentChatAddress(subagentChatAddress('parent', 'child/encoded'))).toEqual({ parentSessionId: 'parent', childSessionId: 'child/encoded' })
    expect(parseSubagentChatAddress('https://example.com/child')).toBeUndefined()
    expect(parseSubagentChatAddress('dsh-resource://subagentchat/session/child')).toBeUndefined()
  })
})
describe('general chat preferences', () => {
  function harness() {
    const rows = new Map<string, string>()
    return { getItem: (key: string) => rows.get(key) ?? null, setItem: (key: string, value: string) => { rows.set(key, value) } }
  }
  it('defaults to web detailed completion with coding view and persists independently', () => {
    const store = harness()
    expect(readChatPreferences(store)).toEqual({ transcriptView: 'detailed', collapseTiming: 'completion', codingView: true })
    writeChatPreferences({ transcriptView: 'compact', collapseTiming: 'next-input', codingView: false }, store)
    expect(readChatPreferences(store)).toEqual({ transcriptView: 'compact', collapseTiming: 'next-input', codingView: false })
    expect(store.getItem('settings')).toBeNull()
  })
  it('keeps working when browser storage is restricted at operation time', () => {
    const store = { getItem: () => { throw new Error('denied') }, setItem: () => { throw new Error('quota') } }
    expect(readChatPreferences(store)).toEqual({ transcriptView: 'detailed', collapseTiming: 'completion', codingView: true })
    expect(writeChatPreferences({ codingView: false }, store).codingView).toBe(false)
  })
  it('drives folding and preview from the actual preferences', () => {
    expect(presentationPolicyFor({ transcriptView: 'compact', collapseTiming: 'completion' })).toEqual({ foldCompletedTurns: true, settledReasoningPreview: false })
    expect(presentationPolicyFor({ transcriptView: 'verbose', collapseTiming: 'completion' })).toEqual({ foldCompletedTurns: false, settledReasoningPreview: true })
    expect(shouldFoldTurn({ transcriptView: 'standard', collapseTiming: 'next-input' }, true, false)).toBe(false)
    expect(shouldFoldTurn({ transcriptView: 'standard', collapseTiming: 'next-input' }, true, true)).toBe(true)
    expect(shouldFoldTurn({ transcriptView: 'standard', collapseTiming: 'next-input' }, false, true)).toBe(false)
    expect(shouldFoldTurn({ transcriptView: 'verbose', collapseTiming: 'completion' }, true, true)).toBe(false)
  })
})
