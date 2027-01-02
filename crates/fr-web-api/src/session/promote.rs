//! The in-flight `session.follow` `activate` promotions (dsh `promote`).

use fr_wire::web_rpc::RpcResult;

/// The in-flight background promotions (`session.follow` `activate`): their
/// threads hold a copied vtable, so teardown joins them before the
/// activation goes away (the `HostLink` copy-validity contract).
static PROMOTIONS: std::sync::Mutex<Vec<std::thread::JoinHandle<()>>> =
    std::sync::Mutex::new(Vec::new());

/// Spawns one background promotion of a cold session (dsh `promote`); the
/// handle is kept so [`join_promotions`] can join it at teardown.
pub fn spawn_promotion(session_id: String, max_file_bytes: u64, link: crate::wire_link::WireLink) {
    let finished: Vec<std::thread::JoinHandle<()>> = {
        let mut promotions = PROMOTIONS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (finished, running): (Vec<_>, Vec<_>) = promotions
            .drain(..)
            .partition(std::thread::JoinHandle::is_finished);
        *promotions = running;
        finished
    };
    for handle in finished {
        let _ = handle.join();
    }
    let spawned = std::thread::Builder::new()
        .name("fr-web-api-session-promote".to_owned())
        .spawn(move || {
            let services = crate::services::WireServices {
                link: &link,
                max_file_bytes,
                rpc_id: None,
            };
            if let Err(failure) = super::ensure_live(&services, &session_id) {
                let detail = match failure {
                    RpcResult::Err(failure) => failure.error.message,
                    RpcResult::Ok(_) => "unknown failure".to_owned(),
                };
                let _ = std::io::Write::write_fmt(
                    &mut std::io::stderr(),
                    format_args!(
                        "fr-web-api: session follow activation for \"{session_id}\" failed: {detail}\n"
                    ),
                );
            }
        });
    match spawned {
        Ok(handle) => PROMOTIONS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(handle),
        Err(error) => {
            let _ = std::io::Write::write_fmt(
                &mut std::io::stderr(),
                format_args!(
                    "fr-web-api: session follow activation thread spawn failed: {error}\n"
                ),
            );
        }
    }
}

/// Joins every in-flight background promotion (the teardown drain).
pub fn join_promotions() {
    let handles: Vec<std::thread::JoinHandle<()>> = {
        let mut promotions = PROMOTIONS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut *promotions)
    };
    for handle in handles {
        let _ = handle.join();
    }
}
