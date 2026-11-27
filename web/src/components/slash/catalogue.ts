/** Slash-menu candidate synthesis: the dsh `ui-commands` client's directory,
 * presentation, and resolution faces (W6-b, REQ-FR-WEB-W6B-3).
 *
 * A candidate row is either a host catalogue descriptor (the five core
 * built-ins switch to the localized face below) or a client contribution
 * (whose behaviour lives entirely here). A contribution colliding with a host
 * command's name fails loud — never a silent shadow. An empty query sections
 * the rows in usage order; a typed query ranks them by name and label.
 */

import type { InputTriggerCandidate } from './menu.ts'

/** The two menu sections (dsh `MenuSection`). */
export type MenuSection = 'add' | 'commands'

/** Row names per section, highest usage first; rows outside both lists close
 * the Commands section in catalog order (dsh `SECTION_ROWS` verbatim). */
export const SECTION_ROWS: Readonly<Record<MenuSection, readonly string[]>> = {
  add: ['file', 'goal', 'plan', 'feedback'],
  commands: ['compact', 'permission', 'model', 'export'],
}

/** The section headings (dsh `locales.ts` `section.add` / `section.commands`). */
export const SECTION_LABELS: Readonly<Record<MenuSection, string>> = {
  add: '添加',
  commands: '指令',
}

/** One built-in Host command's client face (dsh `locales.ts` verbatim). */
export interface BuiltinFace {
  readonly label: string
  readonly description: string
  /** The localized spelling a menu pick writes into the draft (`token.*`). */
  readonly token: string
}

/** The built-in faces (dsh `locales.ts` zh dictionary, verbatim). */
export const BUILTIN_FACES: Readonly<Record<string, BuiltinFace>> = {
  goal: { label: '目标', description: '设置或查看长期任务目标', token: '目标' },
  plan: { label: '计划', description: '进入或退出计划模式', token: '计划' },
  feedback: { label: '反馈', description: '发送关于当前会话的反馈', token: '反馈' },
  compact: { label: '压缩', description: '压缩以上对话内容', token: '压缩' },
  permission: { label: '权限', description: '切换权限预设（沙箱模式与审批策略）', token: '权限' },
  export: { label: '下载日志', description: '将当前会话内容导出为 ZIP', token: '导出' },
}

/** One host catalogue descriptor (the `commands.list` row). */
export interface HostDescriptor {
  readonly name: string
  readonly description: string
  readonly hint?: string
}

/** One client-owned contribution (dsh `CommandContribution`, data half). */
export interface Contribution {
  readonly name: string
  readonly label: string
  readonly description?: string
  readonly icon?: 'file' | 'folder' | 'session'
  /** The capability filter; a false answer hides the row for this session. */
  readonly available: boolean
}

/** The localized face of one built-in host row, or undefined for a
 * third-party definition (which keeps its catalog text and gets no glyph). */
export function builtinFace(name: string): BuiltinFace | undefined {
  return BUILTIN_FACES[name]
}

/** The input spelling a menu pick writes for one descriptor (dsh
 * `claimToken`): the localized token for a built-in, the registered name
 * otherwise. */
export function claimToken(name: string): string {
  return BUILTIN_FACES[name]?.token ?? name
}

/**
 * Arrange the empty-query menu: the Add section, then the Commands section,
 * each in usage order, with unlisted rows closing Commands in their input
 * order (dsh `sectionRows` verbatim).
 * @param rows - the visible candidates in catalog-then-contribution order.
 * @returns the sectioned rows.
 */
export function sectionRows(rows: readonly InputTriggerCandidate[]): readonly InputTriggerCandidate[] {
  const listed = new Set([...SECTION_ROWS.add, ...SECTION_ROWS.commands])
  const byName = new Map(rows.map(row => [row.name, row]))
  const pick = (names: readonly string[]): InputTriggerCandidate[] =>
    names.flatMap((name) => {
      const row = byName.get(name)
      return row === undefined ? [] : [row]
    })
  const add = pick(SECTION_ROWS.add).map(row => ({ ...row, section: SECTION_LABELS.add }))
  const commands = [...pick(SECTION_ROWS.commands), ...rows.filter(row => !listed.has(row.name))]
    .map(row => ({ ...row, section: SECTION_LABELS.commands }))
  return [...add, ...commands]
}

/**
 * Rank typed-query rows by name and label (a case-insensitive substring
 * score; exact prefix ranks first, then name hits, then label hits). Rows
 * with no hit are dropped.
 * @param rows - the visible candidates.
 * @param query - the text after the trigger character.
 * @returns the ranked rows.
 */
export function rankRows(rows: readonly InputTriggerCandidate[], query: string): readonly InputTriggerCandidate[] {
  const needle = query.trim().toLowerCase()
  if (needle === '') return rows
  const scored: { row: InputTriggerCandidate, score: number, order: number }[] = []
  for (const [order, row] of rows.entries()) {
    const name = row.name.toLowerCase()
    const label = (row.label ?? '').toLowerCase()
    const score = name === needle || label === needle
      ? 0
      : name.startsWith(needle)
        ? 1
        : label.startsWith(needle)
          ? 2
          : name.includes(needle)
            ? 3
            : label.includes(needle) ? 4 : -1
    if (score >= 0) scored.push({ row, score, order })
  }
  scored.sort((left, right) => left.score - right.score || left.order - right.order)
  return scored.map(entry => entry.row)
}

/**
 * Build one host catalogue row with its localized face when it is a
 * built-in (dsh `builtinRowFace`).
 */
function hostRow(descriptor: HostDescriptor): InputTriggerCandidate {
  const face = builtinFace(descriptor.name)
  return {
    name: descriptor.name,
    ...(face === undefined
      ? { description: descriptor.description }
      : { label: face.label, description: face.description }),
    ...(descriptor.hint !== undefined ? { hint: descriptor.hint } : {}),
  }
}

/**
 * The candidate-synthesis failure modes.
 */
export class CatalogueCollisionError extends Error {
  /** The colliding command name. */
  readonly commandName: string

  constructor(name: string) {
    super(`ui-commands: contribution /${name} collides with a host command`)
    this.name = 'CatalogueCollisionError'
    this.commandName = name
  }
}

/**
 * Compose the menu candidates (dsh `CommandUiRuntime.candidates` verbatim,
 * minus the RPC fetch the caller performs).
 * @param catalog - the host catalogue descriptors in catalog order.
 * @param contributions - the registered contributions.
 * @param query - the text after the trigger character.
 * @param position - `leading` or `inline`.
 * @returns the sectioned (empty query) or ranked (typed query) rows.
 * @throws CatalogueCollisionError when a contribution reuses a host name.
 */
export function composeCandidates(
  catalog: readonly HostDescriptor[],
  contributions: readonly Contribution[],
  query: string,
  position: 'leading' | 'inline',
): readonly InputTriggerCandidate[] {
  const rows: InputTriggerCandidate[] = []
  const seen = new Set<string>()
  for (const descriptor of catalog) {
    seen.add(descriptor.name)
    rows.push(hostRow(descriptor))
  }
  for (const contribution of contributions) {
    if (!contribution.available) continue
    if (seen.has(contribution.name)) throw new CatalogueCollisionError(contribution.name)
    rows.push({
      name: contribution.name,
      label: contribution.label,
      ...(contribution.description === undefined ? {} : { description: contribution.description }),
      ...(contribution.icon === undefined ? {} : { icon: contribution.icon }),
    })
  }
  const visible = rows.filter(row => position === 'leading' || row.hint === undefined)
  return query === '' ? sectionRows(visible) : rankRows(visible, query)
}
