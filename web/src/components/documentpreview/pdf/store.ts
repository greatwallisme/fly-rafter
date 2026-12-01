/** Restorable PDF viewing preferences; document objects and canvases remain component-local. */
import { defineStore, type EngineStoreHandle } from '../../questions/store/index.ts'
import type { ZoomPreference } from '../zoom/types.ts'
/** One tab's last visible page and optional PDF zoom preference. */
export interface PdfView {
  readonly page: number
  readonly zoom?: ZoomPreference
}

/** Page state isolated by the owning tab record. */
export interface PdfState {
  byTab: Record<string, PdfView>
}

type PdfActions = {
  page: (draft: PdfState, tabId: string, page: number) => void
  zoom: (draft: PdfState, tabId: string, zoom: ZoomPreference) => void
  forget: (draft: PdfState, tabId: string) => void
}

/**
 * Declare the last visible page and zoom preference isolated by tab identity.
 * @returns a store declaration instantiated by the document owner per session.
 */
export function createPdfStore(): EngineStoreHandle<PdfState, PdfActions> {
  return defineStore({
    init: (): PdfState => ({ byTab: {} }),
    actions: {
      /** @param draft - view state. @param tabId - owning tab. @param page - selected 1-based page. */
      page: (draft, tabId: string, page: number) => {
        draft.byTab[tabId] = { ...draft.byTab[tabId], page }
      },
      /** @param draft - view state. @param tabId - owning tab. @param zoom - selected scale multiplier. */
      zoom: (draft, tabId: string, zoom: ZoomPreference) => {
        draft.byTab[tabId] = { page: draft.byTab[tabId]?.page ?? 1, zoom }
      },
      /** @param draft - view state. @param tabId - closed tab whose preferences are discarded. */
      forget: (draft, tabId: string) => {
        const remaining: PdfState['byTab'] = {}
        for (const [id, view] of Object.entries(draft.byTab) as [string, PdfView][]) {
          if (id !== tabId) remaining[id] = view
        }
        draft.byTab = remaining
      },
    },
  })
}

/** The store declaration (handle) — the owner keeps one per session. */
export type PdfStore = EngineStoreHandle<PdfState, PdfActions>

/** A live store instance (create()'s product) as the body consumes it. */
export type PdfStoreInstance = ReturnType<PdfStore['create']>
