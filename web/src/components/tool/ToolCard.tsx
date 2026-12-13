/** One tool-call card in the chat timeline. Delegates recursion and per-call
 * dispatch to the ported {@link ToolCallTree}; supplies its `renderSlot` (the
 * keyed row lookup), a disclosure hook factory, and the image loader. The image
 * gallery child slot is empty until the right-dock slice, so a call's images
 * still render as their text metadata. */

import type { ReactNode } from 'react'
import type { ImageAttachmentRef, MessageImageLoader, ToolCallBlock, ToolCallViewProps, UseTodoHistory } from '../ui-primitives/dsh-deps.ts'
import { ToolCallTree } from './ToolCallTree.tsx'
import { conversationT } from '../conversation-locale.ts'
import { messageImageLoader, toolRowFor, useToolDisclosure } from './registry.ts'

/** The chrome the chat mount supplies every card (session workspace + loader). */
export interface ToolCardChrome {
  readonly cwd?: string | undefined
  readonly home?: string | undefined
  /** Synchronous attachment resolver; absent = no inline images. */
  readonly resolveImage?: ((attachment: ImageAttachmentRef) => string | undefined) | undefined
  readonly inspectCall?: ((callId: string) => void) | undefined
  /** Durable predecessor lookup for todo_write calls (root and nested). */
  readonly useTodoHistory?: UseTodoHistory | undefined
  readonly hasMore?: boolean | undefined
}

const NO_IMAGE_LOADER: MessageImageLoader = Object.assign(
  async (): Promise<string> => '',
  { peek: (): string | undefined => undefined },
)

/** One tool call and, recursively, its dispatched children. */
export function ToolCard({ block, chrome }: { readonly block: ToolCallBlock; readonly chrome: ToolCardChrome }): ReactNode {
  const loadImage = chrome.resolveImage === undefined
    ? NO_IMAGE_LOADER
    : messageImageLoader(chrome.resolveImage)
  return (
    <div className="toolCallCard" data-call-id={block.callId}>
      <ToolCallTree
        node={{ data: { root: block } }}
        cwd={chrome.cwd}
        openFile={undefined}
        inspectCall={chrome.inspectCall}
        loadImage={loadImage}
        useDisclosure={useToolDisclosure}
        useHostInfo={selector => selector({ home: chrome.home ?? '' })}
        t={conversationT}
        renderSlot={(_key, owner) => {
          // The tree's owner carries the phase-neutral call identity and the
          // phase block; add the locale seat and the empty image child slot.
          const view = owner as unknown as ToolCallViewProps
          const Row = toolRowFor(view.toolName)
          return <Row {...view} renderSlot={() => null}
            useTodoHistory={chrome.useTodoHistory}
            useSession={(selector: (snapshot: { readonly hasMore: boolean }) => unknown) =>
              selector({ hasMore: chrome.hasMore ?? false })}
          />
        }}
      />
    </div>
  )
}
