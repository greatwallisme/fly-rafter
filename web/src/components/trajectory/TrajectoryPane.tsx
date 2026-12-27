/** The Trajectory pane container: supplies the dsh `TrajectoryView` (ported
 * verbatim) with fr's real data and framework seats.
 *
 * The view consumes a `TrajectorySnapshot` through a selector hook, a session
 * history state, a duration store, an older-page loader, an image loader, a
 * view-request, and a slot renderer. fr binds each to its own state:
 * - the snapshot comes from `buildTrajectorySnapshot` over the live timeline;
 * - the session state reads the timeline's `hasMore` (paging via `session.page`
 *   is not wired in this slice — `hasMore` reports the snapshot's own flag);
 * - the duration store is the persisted `createTrajectoryDurationStore`;
 * - the image loader bridges fr's synchronous resolver to the dsh async +
 *   cache-peek shape;
 * - the slot renderer draws fr's assistant image gallery. */

import { useMemo, useRef, useState, type ReactNode } from 'react'
import { TrajectoryView } from './TrajectoryView.tsx'
import { buildTrajectorySnapshot } from './snapshot.ts'
import type { TrajectorySnapshot } from './trajectory-contract.ts'
import { createTrajectoryDurationStore } from './duration-store.ts'
import { trajectoryT } from './locales.ts'
import type { ImageAttachment } from '../AssistantMarkdown.tsx'
import type { ImageResolver } from '../image-resolver.ts'
import type { MessageImageLoader, MessageImagesOwnerProps } from './deps.ts'
import type { SessionEventLike, AssistantStreamFrame } from '../../api/stream.ts'
import { useSyncExternalStore } from 'react'

/** Props for the Trajectory pane. */
export interface TrajectoryPaneProps {
  readonly events: readonly SessionEventLike[]
  readonly frames: readonly AssistantStreamFrame[]
  /** The latest `request/header` before the snapshot window (the schema seed
   * when the window cut omitted the initial header). */
  readonly requestHeader?: SessionEventLike
  /** The session's history paging state (from the timeline snapshot). */
  readonly hasMore: boolean
  /** fr's synchronous image resolver. */
  readonly imageResolver: ImageResolver
  /** Loads one older history page (the `session/page` walk back). */
  readonly loadOlder: () => Promise<boolean>
  /** A one-shot trajectory focus request from the Chat inspect action (the dsh
   * `openView('trajectory', callId)`); null when none is pending. */
  readonly viewRequest: { readonly view: string; readonly focus: string } | null
  /** Acknowledge a consumed focus request. */
  readonly onViewRequestConsumed: () => void
}

/** Bridge fr's sync image resolver to the dsh async + cache-peek loader. */
function bridgeImageLoader(resolver: ImageResolver): MessageImageLoader {
  const load = (async (attachment: ImageAttachment) => resolver.loadImage(attachment) ?? '') as MessageImageLoader
  load.peek = (attachment: ImageAttachment) => resolver.loadImage(attachment)
  return load
}

/** Render fr's assistant image gallery for one trajectory record's images. */
function renderImages(resolver: ImageResolver, owner: MessageImagesOwnerProps): ReactNode {
  const urls: { readonly url: string; readonly name?: string }[] = []
  for (const image of owner.images) {
    if ('preview' in image) {
      if (image.preview.url !== undefined) urls.push({ url: image.preview.url, name: image.preview.name })
      continue
    }
    const url = resolver.loadImage(image.attachment)
    if (url !== undefined) urls.push({ url, name: image.label })
  }
  if (urls.length === 0) return null
  return (
    <div className={`trajectoryImages trajectoryImages-${owner.align}`}>
      {urls.map((image, index) => (
        <img key={index} src={image.url} alt={image.name ?? ''} className="trajectoryImage" />
      ))}
    </div>
  )
}

/** The Trajectory pane: the ported dsh view over fr's session data. */
export function TrajectoryPane({ events, frames, requestHeader, hasMore, imageResolver, loadOlder, viewRequest, onViewRequestConsumed }: TrajectoryPaneProps): JSX.Element {
  const durationStore = useMemo(() => createTrajectoryDurationStore(), [])
  const actualDuration = useSyncExternalStore(durationStore.subscribe, durationStore.getSnapshot)

  const [loadingOlder, setLoadingOlder] = useState(false)
  const snapshot = useMemo<TrajectorySnapshot>(
    () => buildTrajectorySnapshot(events, frames, requestHeader),
    [events, frames, requestHeader],
  )
  const snapshotRef = useRef(snapshot)
  snapshotRef.current = snapshot
  const loader = useMemo(() => bridgeImageLoader(imageResolver), [imageResolver])

  // The selector hooks the view's body calls: stable identities that read the
  // current snapshot / session / duration.
  const useTrajectory = useMemo(() => (<S,>(sel: (s: TrajectorySnapshot) => S): S => sel(snapshotRef.current)), [])
  const useSession = useMemo(() => (<S,>(sel: (s: { openState: 'loading' | 'ready'; loadingOlder: boolean; hasMore: boolean }) => S): S =>
    sel({ openState: 'ready', loadingOlder, hasMore })), [hasMore, loadingOlder])
  const useDuration = useMemo(() => (<S,>(sel: (actual: boolean) => S): S => sel(actualDuration)), [actualDuration])

  return (
    <TrajectoryView
      useTrajectory={useTrajectory}
      useSession={useSession}
      useDuration={useDuration}
      loadOlder={async () => {
        if (loadingOlder) return false
        setLoadingOlder(true)
        try {
          return await loadOlder()
        } finally {
          setLoadingOlder(false)
        }
      }}
      loadImage={loader}
      setActualDuration={(next) => { durationStore.set(next) }}
      viewRequest={viewRequest}
      completeViewRequest={onViewRequestConsumed}
      renderSlot={(name, owner) => (name === 'conversation.trajectory.images' ? renderImages(imageResolver, owner) : null)}
      t={trajectoryT}
    />
  )
}