// Fly Rafter PTC child runtime asset: the inherited byte-channel
// opener (dsh `@deepseek-ai/dsh-subprocess/src/control.ts` 1:1 hand
// port: fd 7 plus the `DSH_SUBPROCESS_CONTROL=pipe` launch marker, the
// protocol names kept verbatim as part of the wire surface). `Socket`
// arrives from the bundle header import (node:net).

{
  // Child descriptor reserved for the subprocess control channel (dsh
  // `SUBPROCESS_CONTROL_FD`, control.ts line 7).
  const SUBPROCESS_CONTROL_FD = 7

  // Private launch marker consumed before a Node child executes
  // application code (dsh `SUBPROCESS_CONTROL_ENV`, control.ts line
  // 10).
  const SUBPROCESS_CONTROL_ENV = 'DSH_SUBPROCESS_CONTROL'

  // Consume the launch marker and open the inherited control pipe at
  // fd 7 (dsh `openInheritedControlChannel`, control.ts lines 19-25):
  // the returned stream owns the descriptor; messages remain untrusted
  // even though the endpoint was inherited.
  function openInheritedControlChannel() {
    const marker = process.env[SUBPROCESS_CONTROL_ENV]
    Reflect.deleteProperty(process.env, SUBPROCESS_CONTROL_ENV)
    if (marker !== 'pipe') throw new Error('subprocess control channel was not inherited')
    return new Socket({ fd: SUBPROCESS_CONTROL_FD, readable: true, writable: true, allowHalfOpen: true })
  }

  Ptc.SUBPROCESS_CONTROL_FD = SUBPROCESS_CONTROL_FD
  Ptc.SUBPROCESS_CONTROL_ENV = SUBPROCESS_CONTROL_ENV
  Ptc.openInheritedControlChannel = openInheritedControlChannel
}
