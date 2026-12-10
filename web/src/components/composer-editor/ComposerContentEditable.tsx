/** Copied from dsh ComposerContentEditable: the one owner of a Lexical
 * contenteditable root's binding and editable gate.
 */
import type { HTMLAttributes, ReactNode } from 'react'
import type { LexicalEditor } from 'lexical'
import { useRef, type RefObject } from 'react'
import { useIsomorphicLayoutEffect as useLayoutEffect } from '../use-isomorphic-layout-effect.ts'

export interface ComposerContentEditableProps extends HTMLAttributes<HTMLDivElement> {
  readonly editor: LexicalEditor
  readonly editable: boolean
  readonly inputRef?: RefObject<HTMLDivElement | null> | undefined
}

export function ComposerContentEditable({ editor, editable, inputRef, ...rest }: ComposerContentEditableProps): ReactNode {
  const ref = useRef<HTMLDivElement | null>(null)
  const bridge = useRef({ current: null as HTMLDivElement | null })
  if (inputRef !== undefined) bridge.current = inputRef
  useLayoutEffect(() => {
    const root = ref.current
    if (root !== null) {
      editor.setRootElement(root)
      editor.setEditable(editable)
    }
    return () => { editor.setRootElement(null) }
  }, [editor])
  useLayoutEffect(() => {
    editor.setEditable(editable)
  }, [editor, editable])
  return (
    <div
      ref={(element) => {
        ref.current = element
        bridge.current.current = element
      }}
      contentEditable={editable}
      suppressContentEditableWarning
      role="textbox"
      aria-multiline="true"
      data-composer-input
      {...rest}
    />
  )
}
