/** Localized chrome copy for the Markdown renderer (dsh
 * `ui-chat/src/client/markdown-labels.ts`, ported to a static zh table: fr's
 * web bundle carries no i18n seat, so the locale is fixed and the label object
 * is a module constant whose identity stays stable across renders — a fresh
 * object per render would rebuild MarkdownText's cached component table every
 * chunk). */

import type { MarkdownLabels } from './ui-primitives/markdown/MarkdownText.tsx'

/** The fixed Markdown chrome: fence copy buttons and the footnotes heading. */
export const MARKDOWN_LABELS: MarkdownLabels = {
  code: {
    copyLabel: '复制',
    copiedLabel: '已复制',
    toolbarLabels: { codeLabel: '代码', wrapLabel: '换行', unwrapLabel: '不换行' },
  },
  footnotes: '脚注',
}
