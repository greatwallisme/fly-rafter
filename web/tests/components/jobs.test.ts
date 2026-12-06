/** The header background-jobs control (W4-c) as rebuilt for the D19
 * four-tuple: dsh `JobListAction` renders nothing while the roster is empty
 * (`if (visibleCount === 0) return null`), so fr must show no permanent "0"
 * button. The non-empty arm renders the live count label and the rows.
 *
 * The web toolchain carries no DOM environment, so the pure view renders
 * through `react-dom/server` `renderToStaticMarkup`.
 */

import { describe, expect, it } from 'vitest'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { JobMenuView } from '../../src/components/JobMenu.tsx'
import type { JobView } from '../../src/api/jobs.ts'

function view(overrides: Partial<Parameters<typeof JobMenuView>[0]> = {}): string {
  return renderToStaticMarkup(
    createElement(JobMenuView, {
      jobs: [],
      open: false,
      confirming: undefined,
      failed: undefined,
      settledExpanded: false,
      now: 1_700_000_060_000,
      rootRef: { current: null },
      onToggle: () => {},
      onStop: () => {},
      onToggleSettled: () => {},
      ...overrides,
    }),
  )
}

const runningJob: JobView = {
  id: 'j1',
  kind: 'bash',
  label: 'slow command',
  status: 'running',
  startedAt: 1_700_000_000_000,
  output: { total: 0, earliest: 0 },
}

describe('JobMenuView (D19)', () => {
  it('draws no trigger while the roster is empty (dsh returns null)', () => {
    expect(view()).toBe('')
  })

  it('draws the trigger and rows once a job exists', () => {
    const open = view({ jobs: [runningJob], open: true })
    expect(open).toContain('jobTrigger')
    expect(open).toContain('jobMenu')
    expect(open).toContain('slow command')
    // One live job reads the live-count label ("N 个后台任务运行中").
    expect(open).toContain('1 个后台任务运行中')
  })
})
