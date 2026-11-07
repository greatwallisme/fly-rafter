// Fly Rafter PTC child runtime asset: the program-environment scrub
// (dsh `@deepseek-ai/dsh-ptc-runtime-node/src/environment.ts` 1:1 hand
// port, behavior and message texts verbatim).
//
// Bundle contract: the host concatenates the assets into one
// `--input-type=module --eval` module (see src/child.rs). This file is
// first and owns the shared `Ptc` aggregator; every asset body is a
// top-level block that publishes its public names on `Ptc` and keeps
// its helpers block-scoped (the dsh per-module scopes, flattened).
// Module-scope bindings are invisible to the evaluated program
// (AsyncFunction chains to the global scope, never the module scope),
// which matches the dsh multi-file ESM visibility exactly.

const Ptc = {}

{
  // Native executable search, Windows system paths, and sandbox
  // scratch paths retained in the OS environment (dsh
  // `STARTUP_ENVIRONMENT_NAMES`, environment.ts line 4).
  const STARTUP_ENVIRONMENT_NAMES = new Set(['PATH', 'PATHEXT', 'SYSTEMROOT', 'WINDIR', 'TEMP', 'TMP'])

  // Clear inherited credentials while preserving native child-process
  // startup paths (dsh `clearProgramEnvironment`, environment.ts
  // lines 10-15): delete every non-whitelist variable, then replace
  // the program-visible object with a null-prototype empty one.
  function clearProgramEnvironment(state) {
    for (const key of Object.keys(state.env)) {
      if (!STARTUP_ENVIRONMENT_NAMES.has(key.toUpperCase())) Reflect.deleteProperty(state.env, key)
    }
    state.env = Object.create(null)
  }

  Ptc.STARTUP_ENVIRONMENT_NAMES = STARTUP_ENVIRONMENT_NAMES
  Ptc.clearProgramEnvironment = clearProgramEnvironment
}
