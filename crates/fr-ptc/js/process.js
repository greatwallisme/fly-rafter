// Fly Rafter PTC child runtime asset: one-shot Node child execution
// over the inherited control channel (dsh
// `@deepseek-ai/dsh-ptc-runtime-node/src/process.ts` 1:1 hand port).
//
// Decision D1 (2026-11-07, user ruling 1A): the dsh host is Node and
// strips the program before the boot frame; the fr host is Rust and
// cannot, so the shared strip helper (see `js/bootstrap.js`,
// `Ptc.stripProgram`) runs child-side. The boot frame's `code` carries
// the raw TypeScript program; the strip happens after the boot
// handshake and before `runProgram`. A strip failure settles the run
// as an `exception` with the raw error message — the dsh host-side
// `parsing` arm classification — and the program never executes.

{
  // Run one host-supplied program after the control handshake (dsh
  // `runNodeMain`, process.ts lines 24-86). `processState` carries the
  // environment, output streams, and exit status of this Node child.
  async function runNodeMain(stream, maxMessageBytes, processState) {
    if (!Number.isSafeInteger(maxMessageBytes) || maxMessageBytes <= 0 || maxMessageBytes > 0xffff_ffff) {
      throw new Error('invalid control message limit')
    }
    Ptc.clearProgramEnvironment(processState)
    let bootResolve
    let bootReject
    const boot = new Promise((resolve, reject) => {
      bootResolve = resolve
      bootReject = reject
    })
    const listeners = []
    let started = false
    let failed = false
    let terminalSent = false
    let hostClosedResolve
    const hostClosed = new Promise((resolve) => { hostClosedResolve = resolve })
    const onClose = () => { hostClosedResolve() }
    stream.once('close', onClose)
    const channel = new Ptc.JsonChannel(stream, maxMessageBytes, (raw) => {
      if (!started) {
        started = true
        if (typeof raw !== 'object' || raw === null || raw.type !== 'boot') {
          bootReject(new Error('expected program boot frame'))
          return
        }
        bootResolve(raw.data)
        return
      }
      if (terminalSent) return
      for (const listener of listeners) listener(raw)
    }, (error, kind) => {
      if (!terminalSent || kind === 'protocol') {
        failed = true
        bootReject(error)
        channel.close()
        processState.exitCode = 1
      }
      hostClosedResolve()
    })
    const pending = new Set()
    const send = (message) => {
      if (terminalSent) return
      if (message.type === 'done') terminalSent = true
      const task = channel.send(message).catch(() => {
        failed = true
        channel.close()
        processState.exitCode = 1
        hostClosedResolve()
      }).finally(() => { pending.delete(task) })
      pending.add(task)
    }
    try {
      await channel.send({ type: 'ready' })
      const data = await boot
      // D1 child-side strip: a failure here is the dsh host-side parse
      // arm — an `exception` done frame with the raw strip message, and
      // the program does not execute.
      try {
        data.code = await Ptc.stripProgram(data.code)
      } catch (error) {
        send({
          type: 'done',
          error: { kind: 'exception', message: error instanceof Error ? error.message : String(error) },
        })
        return
      }
      await Ptc.runProgram({
        postMessage: send,
        on: (_event, listener) => { listeners.push(listener) },
      }, data, { stdout: processState.stdout, stderr: processState.stderr })
      while (pending.size > 0) await Promise.all(pending)
      await channel.drain()
      // Host binding replies can race the terminal frame; the host owns
      // channel shutdown.
      await hostClosed
    } finally {
      stream.off('close', onClose)
      channel.close()
      // Transport callbacks can set failed while the awaited program
      // executes.
      if (failed) processState.exitCode = 1
    }
  }

  Ptc.runNodeMain = runNodeMain
}
