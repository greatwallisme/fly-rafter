// Fly Rafter PTC child runtime asset: one-shot Node child execution over
// the inherited control channel (the shared scoped-REPL loop).
{
  async function runNodeMain(stream, maxMessageBytes, processState) {
    await Ptc.runScopedMain(stream, maxMessageBytes, processState, false)
  }
  Ptc.runNodeMain = runNodeMain
}
