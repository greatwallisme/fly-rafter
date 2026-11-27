/** Document-level drop and paste intake for one composer (W6-a).
 *
 * Both faces mirror the dsh transcriptions:
 *
 * - **drop** (`ui-attachment/src/client/drop-events.ts`): a nested-drag
 *   counter so a drag over child elements does not flicker the overlay, a
 *   `Files`-only gate so a text drag is never intercepted, a `dropEffect`
 *   that follows the accept decision, a viewport-leave reset, and a
 *   directory check through the entry API (a directory drop yields a `File`
 *   indistinguishable from an empty one, so the entry is the only source of
 *   that fact).
 * - **paste** (`ui-conversation/src/client/input/editor/keymap.ts`): file
 *   items enter intake, plain text keeps its ordinary paste path, and an
 *   all-empty clipboard is left alone.
 *
 * The hook owns listeners for exactly its own lifetime and returns the
 * cleanup for them.
 */

import { useEffect, useRef, useState } from 'react'

/** Files a drop carried, plus the directory members the entry API identified. */
export interface DropIntake {
  readonly files: readonly File[]
  readonly directories: ReadonlySet<File>
}

/** The members of a drop that are directories (the only source of that fact). */
export function droppedDirectories(
  dataTransfer: DataTransfer,
  files: readonly File[],
): ReadonlySet<File> {
  const directories = new Set<File>()
  let index = 0
  for (const item of dataTransfer.items) {
    if (item.kind !== 'file') continue
    const file = files[index]
    index += 1
    if (typeof item.webkitGetAsEntry !== 'function') continue
    if (item.webkitGetAsEntry()?.isDirectory !== true) continue
    if (file !== undefined) directories.add(file)
  }
  return directories
}

/** The file transfer of one drag event, or `null` when the drag carries no files. */
function fileTransfer(event: DragEvent): DataTransfer | null {
  const dataTransfer = event.dataTransfer
  if (dataTransfer === null || !dataTransfer.types.includes('Files')) return null
  return dataTransfer
}

/** Install one composer's document drop listeners. */
export function installDocumentDropEvents(
  canAcceptDrop: () => boolean,
  onAddFiles: (intake: DropIntake) => void,
  dragDepth: { current: number },
  setDragActive: (active: boolean) => void,
): () => void {
  const reset = (): void => {
    dragDepth.current = 0
    setDragActive(false)
  }
  const onDragEnter = (event: DragEvent): void => {
    if (fileTransfer(event) === null) return
    event.preventDefault()
    dragDepth.current += 1
    setDragActive(true)
  }
  const onDragOver = (event: DragEvent): void => {
    const dataTransfer = fileTransfer(event)
    if (dataTransfer === null) return
    event.preventDefault()
    dataTransfer.dropEffect = canAcceptDrop() ? 'copy' : 'none'
  }
  const onDragLeave = (event: DragEvent): void => {
    if (fileTransfer(event) === null) return
    dragDepth.current = Math.max(0, dragDepth.current - 1)
    if (dragDepth.current === 0) setDragActive(false)
    // A drag that leaves the viewport entirely (no target inside the
    // document) must reset outright: the counter alone can miss the final
    // leave when the pointer exits through the chrome.
    const leftViewport = event.clientX <= 0 || event.clientY <= 0
      || event.clientX >= window.innerWidth || event.clientY >= window.innerHeight
    const onDocumentChrome = event.target === document.documentElement || event.target === document.body
    if (onDocumentChrome && leftViewport) reset()
  }
  const onDrop = (event: DragEvent): void => {
    const dataTransfer = fileTransfer(event)
    if (dataTransfer === null) return
    event.preventDefault()
    reset()
    if (!canAcceptDrop()) return
    const files = [...dataTransfer.files]
    onAddFiles({ files, directories: droppedDirectories(dataTransfer, files) })
  }
  document.addEventListener('dragenter', onDragEnter)
  document.addEventListener('dragover', onDragOver)
  document.addEventListener('dragleave', onDragLeave)
  document.addEventListener('drop', onDrop)
  window.addEventListener('dragend', reset)
  return () => {
    document.removeEventListener('dragenter', onDragEnter)
    document.removeEventListener('dragover', onDragOver)
    document.removeEventListener('dragleave', onDragLeave)
    document.removeEventListener('drop', onDrop)
    window.removeEventListener('dragend', reset)
  }
}

/** Read the file members and the plain text of one clipboard payload. */
export function readClipboard(data: DataTransfer): {
  readonly files: File[]
  readonly text: string
  readonly directories: ReadonlySet<File>
} {
  const files: File[] = []
  const directories = new Set<File>()
  for (const item of data.items) {
    if (item.kind !== 'file') continue
    const file = item.getAsFile()
    if (file === null) continue
    files.push(file)
    if (typeof item.webkitGetAsEntry === 'function' && item.webkitGetAsEntry()?.isDirectory === true) {
      directories.add(file)
    }
  }
  return { files, text: data.getData('text/plain'), directories }
}

/** The drop/paste state one composer renders. */
export interface IntakeState {
  readonly dragActive: boolean
}

/**
 * Install one composer's drop + paste intake.
 *
 * @param options.canAcceptDrop - whether this composer takes new attachments now.
 * @param options.onAddFiles - intake callback.
 * @param options.onPasteText - the ordinary text-paste path (paste already
 *   prevented when this runs).
 * @param options.onPasteFiles - intake for pasted file items.
 * @returns the overlay state.
 */
export function useAttachmentIntake(options: {
  readonly canAcceptDrop: boolean
  readonly onAddFiles: (intake: DropIntake) => void
  readonly onPasteText: (text: string) => boolean
  readonly onPasteFiles: (intake: DropIntake) => void
  /** The element whose paste events belong to this composer. When absent the
   * hook installs no paste listener and the composer's own `onPaste` is the
   * one paste seat (one listener per paste, never two). */
  readonly container?: HTMLElement | null
}): IntakeState {
  const [dragActive, setDragActive] = useState(false)
  const dragDepth = useRef(0)
  const accept = useRef(options.canAcceptDrop)
  accept.current = options.canAcceptDrop
  const add = useRef(options.onAddFiles)
  add.current = options.onAddFiles
  const pasteText = useRef(options.onPasteText)
  pasteText.current = options.onPasteText
  const pasteFiles = useRef(options.onPasteFiles)
  pasteFiles.current = options.onPasteFiles

  useEffect(
    () => installDocumentDropEvents(
      () => accept.current,
      (intake) => { add.current(intake) },
      dragDepth,
      setDragActive,
    ),
    [],
  )

  useEffect(() => {
    const container = options.container ?? null
    if (container === null) return
    const onPaste = (event: ClipboardEvent): void => {
      const data = event.clipboardData
      if (data === null) return
      const { files, text, directories } = readClipboard(data)
      if (files.length > 0) pasteFiles.current({ files, directories })
      if (text === '') {
        // A file-only clipboard: intake took it and the paste is consumed.
        // An empty clipboard stays untouched (the browser's own default).
        if (files.length > 0) event.preventDefault()
        return
      }
      event.preventDefault()
      pasteText.current(text)
    }
    container.addEventListener('paste', onPaste)
    return () => { container.removeEventListener('paste', onPaste) }
  }, [options.container])

  return { dragActive }
}
