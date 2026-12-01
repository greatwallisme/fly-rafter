/** User-text rendering through the `secret` rule (the dsh
 * `ui-conversation/user-text/UserText.tsx` port, narrowed to the one rule fr
 * registers). The text is scanned once for credential ranges; each range draws
 * the masked `SecretText` (interactive runs add the reveal control), and the
 * gaps between ranges draw as plain text. A text with no credential renders as
 * one plain run — never a fabricated mask. */

import { Fragment, useMemo, type ReactNode } from 'react'
import { createSecretRule } from './secret-rule.ts'
import { SecretText } from './SecretText.tsx'
import type { UserTextNode } from './contract.ts'

/** One scanned segment: a secret range or a plain-text run between secrets. */
type Segment =
  | { readonly kind: 'secret'; readonly node: Extract<UserTextNode, { id: 'secret' }>; readonly raw: string }
  | { readonly kind: 'text'; readonly text: string }

/** Scan one text into ordered secret/plain segments (the dsh evaluator's
 * forward walk, accepting every non-overlapping secret candidate). */
export function scanUserText(text: string): readonly Segment[] {
  if (text === '') return []
  const rule = createSecretRule()
  const segments: Segment[] = []
  let cursor = 0
  let from = 0
  while (from < text.length) {
    const node = rule.match(text, from)
    if (node === undefined) break
    if (node.id !== 'secret') break
    if (node.start > cursor) segments.push({ kind: 'text', text: text.slice(cursor, node.start) })
    segments.push({ kind: 'secret', node, raw: text.slice(node.start, node.end) })
    cursor = node.end
    from = node.end
  }
  if (cursor < text.length) segments.push({ kind: 'text', text: text.slice(cursor) })
  return segments
}

/** Render one user message text through the secret rule. */
export function UserText({ text, interactive = false }: {
  readonly text: string
  readonly interactive?: boolean
}): ReactNode {
  const segments = useMemo(() => scanUserText(text), [text])
  if (segments.length === 0) return null
  return (
    <span className="userTextRoot">
      {segments.map((segment, index) => (
        <Fragment key={index}>
          {segment.kind === 'secret'
            ? <SecretText node={segment.node} raw={segment.raw} interactive={interactive} />
            : segment.text}
        </Fragment>
      ))}
    </span>
  )
}