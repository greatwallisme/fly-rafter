/** The right dock's start page (dsh `ui-sidebar-right/tabs/guide`: a muted
 * compass over one capsule per page type). Picking a capsule opens that page in
 * this tab's place, so the guide is a doorway rather than a page that stays
 * open (LEDGER I3: the Workspace files / New terminal entries).
 */

import type { JSX } from 'react'
import { IconFolderOpenRegular, IconCodeOutlineRegular } from '../ui-primitives/icons/index.tsx'

/** The two doors out of a fresh dock: files and a new terminal. */
export interface GuideEntry {
  readonly kind: 'files' | 'terminal'
  readonly title: string
  readonly description: string
}

/** The shipped entries (the dsh guide capsule set for fr's tab families). */
export const GUIDE_ENTRIES: readonly GuideEntry[] = [
  { kind: 'files', title: '工作区文件', description: '浏览会话工作区里的文件。' },
  { kind: 'terminal', title: '新终端', description: '在工作区里开一个终端。' },
]

/** A muted compass, the guide's hero mark (dsh `CompassGlyph`). */
function CompassGlyph({ size }: { readonly size: number }): JSX.Element {
  return (
    <svg width={size} height={size} viewBox="0 0 56 56" fill="none" aria-hidden="true">
      <circle cx="28" cy="28" r="22" stroke="currentColor" strokeWidth="2" opacity="0.5" />
      <path d="M36 20 30 30l-4 6 6-10 4-6Z" fill="currentColor" opacity="0.7" />
      <circle cx="28" cy="28" r="2.4" fill="currentColor" />
    </svg>
  )
}

/** The guide body: the compass over the entry capsules, centred. */
export function GuideBody({ onPick }: { readonly onPick: (kind: GuideEntry['kind']) => void }): JSX.Element {
  return (
    <div className="rdGuide" data-right-dock-guide>
      <span className="rdGuideHero" aria-hidden="true"><CompassGlyph size={56} /></span>
      <div className="rdGuideEntries">
        {GUIDE_ENTRIES.map((entry) => (
          <button
            key={entry.kind}
            type="button"
            className="rdGuideEntry"
            data-right-dock-guide-entry={entry.kind}
            onClick={() => { onPick(entry.kind) }}
          >
            <span className="rdGuideEntryIcon">
              {entry.kind === 'files'
                ? <IconFolderOpenRegular size={24} />
                : <IconCodeOutlineRegular size={24} />}
            </span>
            <span className="rdGuideEntryText">
              <span className="rdGuideEntryTitle">{entry.title}</span>
              <span className="rdGuideEntryDescription">{entry.description}</span>
            </span>
          </button>
        ))}
      </div>
    </div>
  )
}
