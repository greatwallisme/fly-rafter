import { describe, expect, it } from 'vitest'
import { reusableBlankSession, workspaceMainFolder } from '../../src/app/new-session.ts'
import type { SessionSummaryRow } from '../../src/api/rpc.ts'
import type { WorkspaceBaseline } from '../../src/api/workspace.ts'
import { AppStore } from '../../src/state/app-store.ts'

const baseline: WorkspaceBaseline = {
  items: [{
    workspaceId: 'w1',
    defaultEnvironmentId: 'e1',
    path: '/workspace',
    title: 'ws',
    sessionIds: ['s1', 's2', 's3', 's4', 's5'],
    createdAt: '2026-01-01T00:00:00Z',
    updatedAt: '2026-01-01T00:00:00Z',
  }],
  environments: [{
    environmentId: 'e1',
    resources: [{ kind: 'dir', path: '/main' }],
    createdAt: '2026-01-01T00:00:00Z',
    updatedAt: '2026-01-01T00:00:00Z',
  }],
  archivedSessionIds: ['s5'],
  pinnedSessionIds: [],
}

const row = (sessionId: string, extra: Partial<SessionSummaryRow> = {}): SessionSummaryRow => ({
  sessionId,
  updatedAt: 1,
  agentAvailable: false,
  running: false,
  blank: true,
  cwd: '/main',
  ...extra,
})

describe('reusableBlankSession', () => {
  it('reads the main folder from the default environment, falling back to the workspace path', () => {
    expect(workspaceMainFolder(baseline, baseline.items[0]!)).toBe('/main')
    expect(workspaceMainFolder({ ...baseline, environments: [] }, baseline.items[0]!)).toBe('/workspace')
  })

  it('reuses the first blank in the workspace main folder and skips archived, foreign-cwd, started and non-member rows', () => {
    const rows: readonly SessionSummaryRow[] = [
      row('s1', { cwd: '/workspace' }),
      row('s2', { blank: false }),
      row('s3'),
      row('s4', { cwd: '/other' }),
      row('s5'),
    ]
    expect(reusableBlankSession({ baseline, rows, workspaceId: 'w1' })).toBe('s3')
    expect(reusableBlankSession({ baseline, rows, workspaceId: 'missing' })).toBeUndefined()
  })

  it('skips a blank listing another preset when a preset is requested', () => {
    const rows: readonly SessionSummaryRow[] = [
      row('s3', { projections: { kind: 'sequenced', asOfSeq: 1, values: { agentPreset: 'ptc' } } }),
      row('s1'),
    ]
    expect(reusableBlankSession({ baseline, rows, workspaceId: 'w1' })).toBe('s3')
    expect(reusableBlankSession({ baseline, rows, workspaceId: 'w1', agentPreset: 'standard' })).toBe('s1')
    expect(reusableBlankSession({ baseline, rows, workspaceId: 'w1', agentPreset: 'ptc' })).toBe('s3')
  })

  it('never reuses an archived blank', () => {
    const rows: readonly SessionSummaryRow[] = [row('s5')]
    expect(reusableBlankSession({ baseline, rows, workspaceId: 'w1' })).toBeUndefined()
  })
})

describe('declined blank projection refresh', () => {
  it('updates the row projections and blankness from refreshed values', () => {
    const store = new AppStore()
    store.setSessionRows([{
      sessionId: 's-old',
      updatedAt: 1,
      agentAvailable: false,
      running: false,
      blank: true,
      cwd: '/main',
      projections: { kind: 'cached', asOfSeq: 2, values: { agentPreset: 'ptc' } },
    }])
    store.applySessionProjectionValues('s-old', {
      sessionListMetadata: { blank: false, lastPromptAt: 50 },
    })
    const row = store.getSnapshot().sessions.rows[0]!
    expect(row.blank).toBe(false)
    expect(row.projections?.values.sessionListMetadata).toEqual({ blank: false, lastPromptAt: 50 })
    expect(row.projections?.kind).toBe('cached')
  })
})
