// Fly Rafter PTC child runtime asset: retained Node evaluation loop over
// the inherited control channel (the shared scoped-REPL loop).
{
  async function runPersistentMain(stream, maxMessageBytes, processState) {
    await Ptc.runScopedMain(stream, maxMessageBytes, processState, true)
  }
  Ptc.runPersistentMain = runPersistentMain
}
