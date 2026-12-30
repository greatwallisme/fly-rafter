// Rust guideline compliant 2026-12-27
//! The supervisor's generation landing: the one place a built generation
//! becomes the live one, decided under the wakeup mutex, and the discard
//! of a generation that lands after disposal.
//!
//! A dispose that arrives while an attempt is in flight (the deferred
//! activation's routine shape: the shell answered at the grace and the
//! handshake is still running) finds no live generation to close, and once
//! the generation-close barrier expires it detaches the supervisor. That
//! thread still holds a copied vtable, and the attempt has already
//! announced the server in the hub and registered its tools by the time
//! its handshake lands — a commit here would add the instructions
//! section, and nothing would be left to withdraw any of it (a
//! replacement instance for the same server would then be refused by the
//! stale hub announcement on every attempt). The landing therefore reads
//! `stopping` under the condvar's mutex — the disposer sets it under the
//! same mutex, so the two cannot interleave — and discards the generation
//! when the disposer has been there first.

use std::sync::{Arc, PoisonError};

use super::{Connection, LiveGeneration};

impl Connection {
    /// Commits `live` as the live generation unless disposal got there
    /// first; answers whether the generation landed. A discarded
    /// generation has its transport closed and every registration the
    /// attempt made withdrawn, and the discard reaches the diagnostic
    /// sink (the operator can tell why the server never came up).
    pub(super) fn land_generation(self: &Arc<Self>, live: &Arc<LiveGeneration>) -> bool {
        let landed = {
            let control = self.control.lock().unwrap_or_else(PoisonError::into_inner);
            if control.stopping {
                false
            } else {
                let mut snapshot = self.snapshot.lock().unwrap_or_else(PoisonError::into_inner);
                snapshot.generation = Some(Arc::clone(live));
                snapshot.instructions.clone_from(&live.instructions);
                true
            }
        };
        if landed {
            return true;
        }
        live.transport.close();
        let _ = self.unregister_generation_tools(live);
        self.withdraw_hub();
        crate::diagnostics::line(format!(
            "fr: mcp-client({}): connection attempt landed after disposal — tools, announcement, and instructions withdrawn",
            self.config.server_name()
        ));
        false
    }
}
