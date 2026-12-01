/** Local barrel mirroring `@deepseek-ai/dsh-client-ui-primitives` exports the
 * tool-card layer imports. Re-exports the Phase 1 markdown primitives together
 * with the tool-specific block components (Terminal/Diff/Read/Search/Web block,
 * DisclosureRow, TextShimmer, CommandText, Tag) and the icon set. */

export { CodeBlock } from './markdown/CodeBlock.tsx'
export type { CodeToolbarLabels } from './CodeToolbar.tsx'
export { CommandText } from './CommandText.tsx'
export { DiffBlock, diffTotals } from './DiffBlock.tsx'
export type { DiffBlockLabels, DiffBlockProps, DiffHunk } from './DiffBlock.tsx'
export { DisclosureRow } from './DisclosureRow.tsx'
export { MarkdownText } from './markdown/MarkdownText.tsx'
export type { MarkdownLabels } from './markdown/render.tsx'
export { ReadBlock } from './ReadBlock.tsx'
export type { ReadBlockLabels, ReadBlockLine, ReadBlockProps } from './ReadBlock.tsx'
export { SearchBlock } from './SearchBlock.tsx'
export type { SearchBlockLabels, SearchBlockProps, SearchFileGroup } from './SearchBlock.tsx'
export { Tag } from './Tag.tsx'
export { TerminalBlock } from './TerminalBlock.tsx'
export type { TerminalBlockLabels, TerminalBlockProps } from './TerminalBlock.tsx'
export { TextShimmer } from './TextShimmer.tsx'
export { WebBlock } from './WebBlock.tsx'
export type { WebBlockLabels, WebBlockProps } from './WebBlock.tsx'
export * from './icons/index.tsx'
