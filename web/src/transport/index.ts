/** The fr web transport client: the W1-e-2 slice of REQ-FR-WEB-TRANSPORT.
 *
 * Faces:
 * - `rpc.ts` — unary fetch RPC (envelope, response validation, multipart refills)
 * - `recovery.ts` — the connection recovery ladder (fixture-pinned timings)
 * - `mux.ts` — one physical WebSocket multiplexing independent logical streams
 * - `events.ts` — the `$events` generation source (the only one)
 * - `fixtures.ts` — typed loaders for the shared protocol fact anchors
 */

export {
  createWebConnectionRpc,
  type ClientRequest,
  type ConnectionRpcResult,
  type ParsedConnectionResponse,
  type RpcCaller,
  type RpcFailureError,
  type RpcFetch,
} from './rpc.ts'
export {
  ConnectionController,
  resolveRecoveryConfig,
  type ConnectionGeneration,
  type ConnectionGenerationSource,
  type ConnectionHostInfo,
  type ConnectionRecoveryConfig,
  type ConnectionState,
  type ConnectionSinks,
} from './recovery.ts'
export {
  ClientUplinkQueue,
  RemoteStreamCarrierError,
  RemoteStreamMuxClient,
  RemoteStreamTerminalError,
  remoteStreamUrl,
} from './mux.ts'
export {
  CARRIER_CLOSE_BINARY,
  CARRIER_CLOSE_INVALID,
  CARRIER_REASON_BINARY,
  CARRIER_REASON_INVALID,
  parseRemoteStreamClientMessage,
  parseRemoteStreamServerMessage,
  REMOTE_EVENT_RESULT_ENDPOINT,
  REMOTE_EVENT_STREAM_ENDPOINT,
  REMOTE_EVENT_STREAM_PAYLOAD,
  REMOTE_STREAM_MUX_PATH,
} from './protocol.ts'
export {
  ClientRemoteEvents,
  newEventClientId,
  parseRemoteEventFrame,
  parseRemoteEventReady,
  projectRemoteEventRejection,
  type RemoteEventListener,
  type RemoteEventReplyOutcome,
  type WaterfallAnswerer,
  type WaterfallDelivery,
} from './events.ts'
export type {
  RemoteEventCancellationFrame,
  RemoteEventDownlinkFrame,
  RemoteEventEmitFrame,
  RemoteEventInvocationFrame,
  RemoteEventReadyFrame,
} from './events-frames.ts'
export {
  loadEventsFrames,
  loadMuxFrames,
  loadRecoveryLadder,
  loadUnaryEnvelope,
} from './fixtures.ts'
export { randomUuid } from './uuid.ts'
export { isRemoteJsonValue, isRemoteUplinkItem } from './json-value.ts'
export { openConnectionWebSocket, type ConnectionWebSocket } from './socket.ts'
