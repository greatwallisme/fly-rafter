/** Turn-aware trajectory event ledger with a local record inspector. */

import css from './TrajectoryTable.module.css'
import { useTrajectoryController } from './controller.ts'
import { TrajectoryInspector } from './TrajectoryInspector.tsx'
import { TrajectoryVirtualList } from './TrajectoryVirtualList.tsx'
import type { TrajectoryTableProps } from './model.ts'

export type {
  TrajectoryRequestNumber,
  TrajectoryTableProps,
  TrajectoryUsage,
} from './model.ts'

export function TrajectoryTable(props: TrajectoryTableProps): JSX.Element {
  const c = useTrajectoryController(props)
  return (
    <div ref={c.rootRef} className={css.split} style={c.splitStyle}>
      <TrajectoryVirtualList c={c} />
      <TrajectoryInspector c={c} />
    </div>
  )
}
