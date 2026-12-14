/** Canonical subagent right-dock resource (dsh sidebar-chat address). */
export const SUBAGENT_CHAT_ADDRESS = 'dsh-resource://subagentchat/session/'
export function subagentChatAddress(parentSessionId: string, childSessionId: string): string {
  return `${SUBAGENT_CHAT_ADDRESS}${encodeURIComponent(childSessionId)}?${new URLSearchParams({ parent: parentSessionId, mode: 'continuable' })}`
}
export function parseSubagentChatAddress(value: string): { readonly parentSessionId: string, readonly childSessionId: string } | undefined {
  try {
    const url = new URL(value)
    if (url.protocol !== 'dsh-resource:' || url.hostname.toLowerCase() !== 'subagentchat') return undefined
    const parts = url.pathname.split('/').filter(Boolean)
    const parent = url.searchParams.get('parent')
    if (parts.length !== 2 || parts[0] !== 'session' || parent === null || parent === '') return undefined
    const child = decodeURIComponent(parts[1] as string)
    return child === '' ? undefined : { parentSessionId: parent, childSessionId: child }
  } catch { return undefined }
}
