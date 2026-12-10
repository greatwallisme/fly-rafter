/** dsh DraftEditorRuntime's plain-text core. Fr's current menu supplies
 * literal mention strings; Lexical owns paragraphs, history, IME and selection.
 */
import type { LexicalEditor } from 'lexical'
import {
  $addUpdateTag, $createParagraphNode, $createTextNode, $getRoot,
  BLUR_COMMAND, CLEAR_HISTORY_COMMAND, COMMAND_PRIORITY_CRITICAL,
  createEditor, HISTORY_MERGE_TAG, RootNode, SELECTION_CHANGE_COMMAND, SKIP_DOM_SELECTION_TAG,
} from 'lexical'
import { registerPlainText } from '@lexical/plain-text'
import { createEmptyHistoryState, registerHistory } from '@lexical/history'
import { mergeRegister } from '@lexical/utils'
import { $projectComposerText, type ComposerTextProjection } from './projection.ts'

export class ComposerTextEditor {
  readonly editor: LexicalEditor = createEditor({ namespace: 'fr-composer', onError: error => { throw error } })
  private projected: ComposerTextProjection = { text: '', selection: null, caret: null }

  refresh(): ComposerTextProjection {
    return this.editor.getEditorState().read(() => $projectComposerText())
  }

  register(onUpdate: (projection: ComposerTextProjection) => void): () => void {
    const preserveExternalSelection = (): false => {
      const root = this.editor.getRootElement()
      if (root !== null && !root.contains(root.ownerDocument.activeElement)) {
        $addUpdateTag(SKIP_DOM_SELECTION_TAG)
      }
      return false
    }
    return mergeRegister(
      registerPlainText(this.editor),
      this.editor.registerCommand(BLUR_COMMAND, () => {
        this.editor.update(preserveExternalSelection, { discrete: true })
        return false
      }, COMMAND_PRIORITY_CRITICAL),
      this.editor.registerCommand(SELECTION_CHANGE_COMMAND, preserveExternalSelection, COMMAND_PRIORITY_CRITICAL),
      this.editor.registerNodeTransform(RootNode, preserveExternalSelection),
      registerHistory(this.editor, createEmptyHistoryState(), 1000),
      this.editor.registerUpdateListener(() => {
        this.projected = this.refresh()
        onUpdate(this.projected)
      }),
    )
  }

  snapshot(): ComposerTextProjection {
    return this.projected.caret === null ? this.refresh() : this.projected
  }

  replaceSpan(span: { start: number; end: number }, value: string): void {
    const text = this.refresh().text
    this.setText(text.slice(0, span.start) + value + text.slice(span.end))
  }

  setText(text: string): void {
    if (text === this.refresh().text) return
    this.editor.update(() => {
      const root = $getRoot()
      root.clear()
      for (const line of text.split('\n')) {
        const paragraph = $createParagraphNode()
        if (line !== '') paragraph.append($createTextNode(line))
        root.append(paragraph)
      }
      root.selectEnd()
    }, { discrete: true, tag: HISTORY_MERGE_TAG })
  }

  clearHistory(): void {
    this.editor.dispatchCommand(CLEAR_HISTORY_COMMAND, undefined)
  }
}
