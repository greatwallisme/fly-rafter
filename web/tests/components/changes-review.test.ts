import { describe, expect, it, vi, beforeEach } from 'vitest'
import { appStore } from '../../src/state/app-store'
import { getChangesReadState, loadChangesDiff, loadChangesSummary, resetChangesReads } from '../../src/components/deliverables/changes-reads'
import { decodeChangesDiff, fetchChangesDiff, type ChangesDiff, type DiffHunk } from '../../src/api/deliverables'
import { hunkRows, renderedHunks, splitRows } from '../../src/components/deliverables/FileDiff'
import { changesReviewAddress, parseChangesReviewAddress } from '../../src/components/deliverables/changes'
import { forgetReviewView, reviewViewStore } from '../../src/components/deliverables/review-state'

const hunk: DiffHunk = { oldStart: 3, oldLines: 4, newStart: 3, newLines: 4, lines: [' keep', '-old one', '-old two', '+new one', '+new two', ' tail'] }
const text: ChangesDiff = { kind: 'text', path: 'src/demo.ts', display: 'demo.ts', before: true, after: true, coarse: false, hunks: [hunk] }

describe('changes reads at a connection boundary', () => {
  beforeEach(() => { vi.unstubAllGlobals(); resetChangesReads() })
  it('fences a late old summary and retries a rejected summary', async () => {
    let rejectOld: ((error: Error) => void) | undefined
    vi.stubGlobal('fetch', vi.fn().mockReturnValue(new Promise<never>((_, reject) => { rejectOld = reject })))
    loadChangesSummary('s', 42)
    appStore.advanceConnectionGeneration()
    vi.stubGlobal('fetch', vi.fn().mockReturnValueOnce(Promise.reject(new Error('offline'))).mockResolvedValueOnce(Response.json({ turn: 1, cwd: '/', snapshot: '', files: [], total: 0, added: 0, deleted: 0 })))
    loadChangesSummary('s', 42)
    await vi.waitFor(() => { expect(getChangesReadState().summary.get('s:42')).toBe('error') })
    loadChangesSummary('s', 42, true)
    await vi.waitFor(() => { expect(getChangesReadState().summary.get('s:42')).toEqual({ turn: 1, files: [], total: 0, added: 0, deleted: 0 }) })
    rejectOld?.(new Error('stale connection'))
    await new Promise(resolve => { setTimeout(resolve, 0) })
    expect(getChangesReadState().summary.get('s:42')).not.toBe('error')
  })

  it('keeps the new connection comparison when the old request fails last', async () => {
    let resolveOld: ((response: Response) => void) | undefined
    vi.stubGlobal('fetch', vi.fn().mockReturnValue(new Promise<Response>(resolve => { resolveOld = resolve })))
    loadChangesDiff('s', 42, 0)
    appStore.advanceConnectionGeneration()
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(Response.json(text)))
    loadChangesDiff('s', 42, 0)
    await vi.waitFor(() => { expect(getChangesReadState().diff.get('s:42:0')).toEqual(text) })
    resolveOld?.(new Response(null, { status: 404 }))
    await new Promise(resolve => { setTimeout(resolve, 0) })
    expect(getChangesReadState().diff.get('s:42:0')).toEqual(text)
  })
})

describe('changes comparison', () => {
  it('numbers source and target rows independently and pairs replacement runs', () => {
    expect(hunkRows(hunk)).toEqual([
      { kind: 'context', old: 3, new: 3, text: 'keep' },
      { kind: 'del', old: 4, new: undefined, text: 'old one' },
      { kind: 'del', old: 5, new: undefined, text: 'old two' },
      { kind: 'add', old: undefined, new: 4, text: 'new one' },
      { kind: 'add', old: undefined, new: 5, text: 'new two' },
      { kind: 'context', old: 6, new: 6, text: 'tail' },
    ])
    expect(splitRows(hunk)).toEqual([
      { left: { no: 3, text: 'keep', kind: 'context' }, right: { no: 3, text: 'keep', kind: 'context' } },
      { left: { no: 4, text: 'old one', kind: 'del' }, right: { no: 4, text: 'new one', kind: 'add' } },
      { left: { no: 5, text: 'old two', kind: 'del' }, right: { no: 5, text: 'new two', kind: 'add' } },
      { left: { no: 6, text: 'tail', kind: 'context' }, right: { no: 6, text: 'tail', kind: 'context' } },
    ])
  })

  it('renders exactly 5000 lines and explicitly truncates further lines', () => {
    const huge: DiffHunk = { ...hunk, lines: Array.from({ length: 5001 }, (_, i) => `+${String(i)}`) }
    const result = renderedHunks([huge])
    expect(result.hunks[0]?.lines).toHaveLength(5000)
    expect(result.truncated).toBe(true)
  })

  it('rejects malformed hunks instead of drawing unverified content or crashes', () => {
    expect(decodeChangesDiff(text)).toEqual(text)
    expect(decodeChangesDiff({ ...text, hunks: [{ ...hunk, oldStart: -1 }] })).toBeUndefined()
    expect(decodeChangesDiff({ ...text, hunks: [{ ...hunk, lines: ['+a', '-b', '+c'] }] })).toBeUndefined()
  })

  it('maps 404 to missing, propagates failure, and rejects a successful malformed body', async () => {
    await expect(fetchChangesDiff('s', 2, 1, async () => new Response(null, { status: 404 }))).resolves.toBe('missing')
    await expect(fetchChangesDiff('s', 2, 1, async () => new Response(null, { status: 500 }))).rejects.toThrow('changes.diff 500')
    await expect(fetchChangesDiff('s', 2, 1, async () => Response.json({ kind: 'text' }))).rejects.toThrow('malformed')
  })

  it('retains view choices per live tab and clears them only on tab lifetime', () => {
    forgetReviewView('s:tab')
    const first = reviewViewStore('s:tab', 0)
    first.update({ index: 1, split: false, wrap: true })
    expect(reviewViewStore('s:tab', 0).getSnapshot()).toEqual({ index: 1, split: false, wrap: true })
    expect(reviewViewStore('s:other', 0).getSnapshot()).toEqual({ index: 0, split: true, wrap: false })
    forgetReviewView('s:tab')
    expect(reviewViewStore('s:tab', 0).getSnapshot()).toEqual({ index: 0, split: true, wrap: false })
  })

  it('round trips encoded coordinates and rejects noncanonical addresses', () => {    const value = { sessionId: 'child/a b', seq: 5, turn: 2 }
    expect(parseChangesReviewAddress(changesReviewAddress(value))).toEqual(value)
    for (const address of ['dsh-resource://changes-review/session//5/2', 'dsh-resource://changes-review/session/s/x/2', 'dsh-resource://changes-review/session/%E0%A4%A/5/2', 'dsh-resource://changes-review/session/s/01/2', 'dsh-resource://changes-review/session/s/99999999999999999999999/1']) {
      expect(parseChangesReviewAddress(address)).toBeUndefined()
    }
  })
})
