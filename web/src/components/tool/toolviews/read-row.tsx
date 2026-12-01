import type { PropsLocale } from '../../ui-primitives/dsh-deps.ts'
import type { ToolCallViewProps } from '../../ui-primitives/dsh-deps.ts'
import { readCallLine, readCardModel } from '../models/read-card-model.ts'
import { readFamilyRow } from './read-family-row.tsx'

type ReadRowProps = ToolCallViewProps & PropsLocale<'conversation'>

/**
 * Lets users expand a completed read result and open its reported path at the
 * line the call started from.
 */
export function ReadRow(props: ReadRowProps) {
  const { block, cwd, home } = props
  return readFamilyRow(props, {
    read: readCardModel(block, cwd, home),
    filePathLine: readCallLine(block),
  })
}

