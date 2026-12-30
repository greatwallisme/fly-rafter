// Rust guideline compliant 2026-11-08
//! The `run_code` bridge (dsh `tools/src/ptc.ts` 1:1): the reserved
//! transport definition, the execute orchestration, the per-run
//! sub-dispatch lane seams, and the presentation projections.
//!
//! The bridge is transport-shaped: every host capability it needs
//! arrives as a seam (the unit tests script them; the plugin shell
//! bridges them over the dynamic channel).

pub mod tool;

#[cfg(test)]
mod tool_tests;
