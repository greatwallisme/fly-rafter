/** The `skill` tool row (dsh `ui-skill` `SkillRow`): the skill name as the
 * summary plus an expandable Instructions disclosure. Reads only the call's
 * own arguments and result; the live skill catalog is not consulted. */

import { useState, type KeyboardEvent, type ReactNode } from 'react'
import {
  IconChevronDownOutlineRegular, IconInspectOutlineRegular, IconSkillOutlineRegular, TextShimmer,
} from '../../ui-primitives/index.ts'
import type { StartedToolCallBlock, ToolCallViewProps } from '../../ui-primitives/dsh-deps.ts'
import { skillT } from '../../conversation-locale.ts'
import css from './skill-row.module.css'

type SkillRowState = 'running' | 'ok' | 'error' | 'stopped'

interface SkillRowModel {
  readonly name: string
  readonly output: string | null
  readonly errorSummary: string | null
  readonly state: SkillRowState
}

function firstLine(text: string): string {
  const newline = text.indexOf('\n')
  return newline === -1 ? text : text.slice(0, newline)
}

/** Skill names are the only call argument the compact row presents. */
function skillName(argsRaw: string, callId: string): string {
  try {
    const parsed: unknown = JSON.parse(argsRaw)
    if (typeof parsed === 'object' && parsed !== null) {
      const name = (parsed as Record<string, unknown>).name
      if (typeof name === 'string' && name !== '') return firstLine(name)
    }
  } catch {
    // A truncated streaming prefix is still more useful than an unrelated lookup.
  }
  return argsRaw === '' ? callId : firstLine(argsRaw)
}

function resultText(block: StartedToolCallBlock): string | null {
  if (!('kind' in block)) return null
  const parts: string[] = []
  for (const item of block.content) parts.push(item.type === 'text' ? item.text ?? '' : JSON.stringify(item, null, 2))
  if (parts.length === 0 && block.error !== undefined) parts.push(`${block.error.name}: ${block.error.code}`)
  return parts.join('\n') || null
}

function skillRowModel(block: StartedToolCallBlock): SkillRowModel {
  const settled = 'kind' in block
  const argsRaw = (settled ? block.call?.argsRaw : block.argsRaw) ?? ''
  const state: SkillRowState = !settled
    ? 'running'
    : block.error?.code === 'interrupted' ? 'stopped' : block.isError ? 'error' : 'ok'
  const output = resultText(block)
  return {
    name: skillName(argsRaw, block.callId),
    output,
    errorSummary: state === 'error' && output !== null ? firstLine(output) : null,
    state,
  }
}

function disclosureLeading(open: boolean, expandable: boolean): ReactNode {
  if (open) return <IconChevronDownOutlineRegular className={css.chevron} />
  const icon = <IconSkillOutlineRegular size={14} />
  if (!expandable) return icon
  return (
    <>
      <span className={css.iconIdle}>{icon}</span>
      <IconChevronDownOutlineRegular className={`${css.chevron} ${css.chevronHover}`} />
    </>
  )
}

function stateStatus(state: SkillRowState): string | null {
  switch (state) {
    case 'running': return skillT('row.running')
    case 'error': return skillT('row.failed')
    default: return null
  }
}

/** Render one `skill` tool call as a summary and instructions disclosure. */
export function SkillRow({ block, inspect }: ToolCallViewProps): JSX.Element {
  if (!('kind' in block) && block.phase === 'preparing') {
    return (
      <div className={css.card} data-tool="skill" data-state="preparing">
        <div className={css.row}>
          <span className={css.leading}><IconSkillOutlineRegular size={14} /></span>
          <span className={css.visuallyHidden}>{skillT('row.preparing')}</span>
          <TextShimmer active className={css.title}>{skillT('row.title')}</TextShimmer>
        </div>
      </div>
    )
  }
  return <StartedSkillRow block={block} inspect={inspect} />
}

function StartedSkillRow({ block, inspect }: {
  readonly block: StartedToolCallBlock
  readonly inspect: (() => void) | undefined
}): JSX.Element {
  const model = skillRowModel(block)
  const [expanded, setExpanded] = useState(false)
  const expandable = model.output !== null
  const open = expanded && expandable
  const status = stateStatus(model.state)
  const running = model.state === 'running'
  const summary = model.state === 'stopped' ? skillT('row.stopped') : model.errorSummary ?? model.name
  const toggleExpand = (): void => { setExpanded(value => !value) }
  const toggleFromKeyboard = (event: KeyboardEvent<HTMLDivElement>): void => {
    if (!expandable || (event.key !== 'Enter' && event.key !== ' ')) return
    event.preventDefault()
    toggleExpand()
  }
  const disclosureProps = expandable
    ? { role: 'button' as const, tabIndex: 0, 'aria-expanded': open, onClick: toggleExpand, onKeyDown: toggleFromKeyboard }
    : {}
  const leading = disclosureLeading(open, expandable)
  return (
    <div className={css.card} data-tool="skill" data-state={model.state}>
      <div className={css.row} data-expandable={expandable || undefined} {...disclosureProps}>
        <span className={css.leading}>{leading}</span>
        {status !== null ? <span className={css.visuallyHidden}>{status}</span> : null}
        <TextShimmer active={running}>
          <span className={css.title}><TextShimmer>{skillT('row.title')}</TextShimmer></span>
          <span className={css.separator} data-shimmer-decoration aria-hidden />
          <span className={`${css.summary}${
            model.state === 'error' ? ` ${css.errorSummary}`
              : model.state === 'stopped' ? ` ${css.stoppedSummary}` : ''
          }`}>
            <TextShimmer>{summary}</TextShimmer>
          </span>
        </TextShimmer>
      </div>
      {open ? (
        <div className={css.bodyWrap}>
          <section className={css.instructionsCard} aria-label={skillT('row.instructions')}>
            <div className={css.instructionsHeader}>{skillT('row.instructions')}</div>
            <pre className={css.instructions} data-error={model.state === 'error' || undefined}>{model.output}</pre>
          </section>
          {inspect !== undefined ? (
            <button type="button" className={css.inspectButton} onClick={inspect}>
              <IconInspectOutlineRegular />
              {skillT('row.inspect')}
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  )
}
