/** Coordinates and strict wire validation for one turn's workspace comparison. */
export const CHANGES_REVIEW_ADDRESS = 'dsh-resource://changes-review/session/'

export interface ChangesReviewCoordinates {
  readonly sessionId: string
  readonly seq: number
  readonly turn: number
}

/** Mint the address a changes-review tab owns. */
export function changesReviewAddress(coordinates: ChangesReviewCoordinates): string {
  const { sessionId, seq, turn } = coordinates
  return `${CHANGES_REVIEW_ADDRESS}${encodeURIComponent(sessionId)}/${String(seq)}/${String(turn)}`
}

/** Accept only canonical addresses with a positive turn and integer sequence. */
export function parseChangesReviewAddress(address: string): ChangesReviewCoordinates | undefined {
  if (!address.startsWith(CHANGES_REVIEW_ADDRESS)) return undefined
  const parts = address.slice(CHANGES_REVIEW_ADDRESS.length).split('/')
  if (parts.length !== 3) return undefined
  const [sessionId, seq, turn] = parts as [string, string, string]
  if (sessionId === '' || !/^\d+$/.test(seq) || !/^[1-9]\d*$/.test(turn)) return undefined
  try {
    const parsedSeq = Number(seq)
    const parsedTurn = Number(turn)
    if (!Number.isSafeInteger(parsedSeq) || !Number.isSafeInteger(parsedTurn) || !/^(0|[1-9]\d*)$/.test(seq)) return undefined
    return { sessionId: decodeURIComponent(sessionId), seq: parsedSeq, turn: parsedTurn }
  } catch {
    return undefined
  }
}
