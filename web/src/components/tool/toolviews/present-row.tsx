/** Deliverables `present` call row (dsh `ui-deliverables` `PresentRow`): the
 * delivered file paths plus an expandable result disclosure. Reads only the
 * call's own arguments and result, so no projects/search index is needed. */

import { useState } from 'react'
import { DisclosureRow, IconDeliverDocRegular } from '../../ui-primitives/index.ts'
import type { ToolResultNode, ToolCallViewProps } from '../../ui-primitives/dsh-deps.ts'
import { deliverablesT } from '../../conversation-locale.ts'
import css from './present-row.module.css'

/** Raw arguments can be partial while a call is streaming. */
function fileNames(raw: string): string {
  let args: unknown
  try { args = JSON.parse(raw) } catch { return raw }
  if (typeof args !== 'object' || args === null || !('files' in args) || !Array.isArray((args as { files: unknown }).files)) return raw
  return ((args as { files: unknown[] }).files).flatMap((file: unknown) =>
    typeof file === 'object' && file !== null && 'path' in file && typeof (file as { path: unknown }).path === 'string'
      ? [(file as { path: string }).path] : [],
  ).join(', ')
}

function noop(): void {}

/** Render a present call from its recorded arguments and result. */
export function PresentRow({ block }: ToolCallViewProps): JSX.Element {
  const settled = 'kind' in block
  if (!settled) {
    return (
      <div data-tool="present" data-state="preparing" aria-label={deliverablesT('row.preparing')}>
        <DisclosureRow title={deliverablesT('row.title')} icon={<IconDeliverDocRegular size={14} />}
          open={false} expandable={false} onToggle={noop} running />
      </div>
    )
  }
  return <StartedPresentRow block={block} />
}

function StartedPresentRow({ block }: { readonly block: ToolResultNode }): JSX.Element {
  const state = block.error?.code === 'interrupted' ? 'stopped' : block.isError ? 'error' : 'ok'
  const args = block.call?.argsRaw ?? ''
  const output = block.content.map(item => item.type === 'text' ? item.text ?? '' : JSON.stringify(item)).join('\n')
  const details = output !== '' ? output : (block.error !== undefined ? `${block.error.name}: ${block.error.code}` : '')
  const [expanded, setExpanded] = useState(false)
  return (
    <div data-tool="present" data-state={state}>
      <DisclosureRow title={deliverablesT('row.title')}
        icon={<IconDeliverDocRegular size={14} />}
        open={expanded && details !== ''} expandable={details !== ''} expandOnRowClick keepContentWhenOpen
        onToggle={() => { setExpanded(value => !value) }}
        collapsedContent={<span className={css.summary}><span>{deliverablesT(`row.${state}`)}</span><span className={css.paths}>{fileNames(args)}</span></span>}>
        <pre className={css.output}>{details}</pre>
      </DisclosureRow>
    </div>
  )
}
