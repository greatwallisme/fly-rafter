// Rust guideline compliant 2026-12-27
//! The generation landing and the deferred publication's lifecycle (the
//! 2026-12-27 review): a generation that lands after disposal is
//! discarded, the startup settle serializes on the wakeup mutex, and the
//! one-shot section publication survives a reconnect, a refusal, and an
//! empty first generation. The fixtures live in `connection::tests`.

use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use super::tests::{
    FakeSeams, control_done_of, detached_connection, happy_responder, policy, single_tool_list,
    stdio_config, wait_for, wait_until,
};
use super::{AttemptOutcome, Connection, LiveGeneration};

/// The scripted fail-soft connection under test: the deferred constructor
/// with the first attempt settled (live) inside the grace.
fn deferred_demo(seams: &Arc<FakeSeams>) -> Arc<Connection> {
    let connection = Connection::start_deferred(
        stdio_config("demo", false, 60_000.0),
        policy(true, 1.0, 10),
        seams.erased(),
    );
    let outcome = connection
        .startup_within(Duration::from_secs(2))
        .expect("a scripted server settles inside the grace");
    assert!(
        outcome.error.is_none(),
        "the first attempt is live: {outcome:?}"
    );
    connection
}

/// The sections the seams saw published.
fn sections_of(seams: &FakeSeams) -> Vec<(String, String)> {
    seams
        .sections
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Downs the live generation (`previous`) with a scripted successor
/// queued, and answers once the connection is live on another generation.
fn reconnect(
    seams: &Arc<FakeSeams>,
    connection: &Arc<Connection>,
    previous: &Arc<LiveGeneration>,
    instructions: Option<&'static str>,
) {
    let _next = seams.queue_transport(happy_responder(single_tool_list(), instructions));
    previous.transport.close();
    wait_until(Duration::from_secs(5), "the reconnect", || {
        connection
            .live_generation()
            .is_some_and(|live| !Arc::ptr_eq(&live, previous))
    });
}

/// A generation that lands after disposal is discarded: the deferred
/// activation answers at the grace while the handshake may still be
/// running, and a teardown that outlives the close barrier leaves the
/// supervisor detached with a copied vtable. The attempt has already
/// announced the server and registered its tools by the time it lands;
/// committing it would add the section with nobody left to withdraw any
/// of it (a replacement instance would then hit the stale hub name).
#[test]
fn a_generation_landing_after_disposal_is_discarded() {
    let seams = FakeSeams::new();
    let transport = seams.queue_transport(happy_responder(single_tool_list(), Some("Too late.")));
    transport.set_delay(Duration::from_millis(300));
    let connection = Connection::start_deferred(
        stdio_config("demo", false, 60_000.0),
        policy(true, 1.0, 10),
        seams.erased(),
    );
    // The disposer's first move — while the handshake is in flight (the
    // counter turns before the request's delay, tools/list still ahead).
    let initialize = transport.initialize_counter();
    wait_until(
        Duration::from_secs(2),
        "the attempt to start its handshake",
        || initialize.load(Ordering::SeqCst) >= 1,
    );
    connection
        .control
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .stopping = true;
    connection.wakeup.notify_all();
    wait_until(
        Duration::from_secs(5),
        "the supervisor to run the attempt and exit",
        || control_done_of(&connection),
    );
    assert_eq!(
        seams.registered_names(),
        ["mcp__demo__alpha"],
        "the attempt registered its tool before landing: the discard has something to withdraw"
    );
    assert!(
        sections_of(&seams).is_empty(),
        "no instructions section lands after disposal: {:?}",
        sections_of(&seams)
    );
    assert_eq!(
        seams
            .unregistered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_slice(),
        ["mcp__demo__alpha"],
        "the discarded generation's tools are withdrawn"
    );
    assert_eq!(
        seams
            .hub_registered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_slice(),
        ["demo"],
        "the attempt announced the server before landing"
    );
    assert_eq!(
        seams
            .hub_unregistered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_slice(),
        ["demo"],
        "the late hub announcement is withdrawn"
    );
    assert!(
        connection.live_generation().is_none(),
        "the discarded generation is never the live one"
    );
    connection.dispose();
}

/// The startup settle writes its outcome under the wakeup mutex: a waiter
/// holding it (predicate read as `None`, not yet parked) must be parked
/// before the notify lands, or the wakeup is lost and the waiter sleeps
/// out its whole grace (`startup_within`) or until the next state flip
/// (`startup`). The settle therefore blocks while the mutex is held.
#[test]
fn the_startup_settle_serializes_on_the_wakeup_mutex() {
    let connection = detached_connection(FakeSeams::new(), policy(false, 1.0, 1));
    let held = connection
        .control
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (settled, settled_rx) = std::sync::mpsc::channel();
    let worker = Arc::clone(&connection);
    std::thread::spawn(move || {
        worker.settle_startup(&AttemptOutcome::Failed {
            reason: "scripted".to_owned(),
        });
        let () = settled.send(()).expect("the test thread is waiting");
    });
    assert!(
        settled_rx.recv_timeout(Duration::from_millis(150)).is_err(),
        "the settle waits for the wakeup mutex instead of racing the waiter's read→park window"
    );
    drop(held);
    settled_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the settle completes once the mutex is released");
    assert!(
        connection
            .snapshot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .startup
            .as_ref()
            .is_some_and(|outcome| outcome.error.as_deref() == Some("scripted")),
        "the settled outcome is the attempt's failure"
    );
}

/// A refused section registration does not spend the publication: the
/// next live generation retries it, and the generation after that does
/// not publish again (the one-shot flag survives the reconnect once a
/// registration has landed).
#[test]
fn a_refused_section_registration_is_retried_once_on_the_next_generation() {
    let seams = FakeSeams::new();
    let _first = seams.queue_transport(happy_responder(single_tool_list(), Some("Second time.")));
    *seams
        .section_refusals
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = 1;
    let connection = deferred_demo(&seams);
    wait_until(
        Duration::from_secs(2),
        "the refused first registration",
        || {
            *seams
                .section_refusals
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                == 0
        },
    );
    assert!(
        sections_of(&seams).is_empty(),
        "the refused registration published nothing"
    );
    let first_generation = connection
        .live_generation()
        .expect("live before the reconnect");
    reconnect(&seams, &connection, &first_generation, Some("Second time."));
    wait_until(Duration::from_secs(2), "the retried publication", || {
        !sections_of(&seams).is_empty()
    });
    let second_generation = connection
        .live_generation()
        .expect("live on the second generation");
    reconnect(&seams, &connection, &second_generation, Some("Third time."));
    // A negative assertion needs its grace: a wrong third publication
    // would follow the second landing's commit within microseconds.
    wait_for(Duration::from_millis(100), || false);
    assert_eq!(
        sections_of(&seams),
        [(
            "demo".to_owned(),
            "### MCP server: demo\n\nSecond time.".to_owned()
        )],
        "the retry lands the section once; the next generation does not publish again"
    );
    connection.dispose();
}

/// An empty first generation publishes nothing, and a later non-empty
/// one still lands (the flag is only spent on a real publication).
#[test]
fn an_empty_first_generation_leaves_the_publication_to_a_later_one() {
    let seams = FakeSeams::new();
    let _first = seams.queue_transport(happy_responder(single_tool_list(), None));
    let connection = deferred_demo(&seams);
    let first_generation = connection.live_generation().expect("live after startup");
    // Negative-assertion grace: a wrong publish would have landed by now.
    wait_for(Duration::from_millis(100), || false);
    assert!(
        sections_of(&seams).is_empty(),
        "no instructions, no section: {:?}",
        sections_of(&seams)
    );
    reconnect(
        &seams,
        &connection,
        &first_generation,
        Some("Late but welcome."),
    );
    wait_until(Duration::from_secs(2), "the late publication", || {
        !sections_of(&seams).is_empty()
    });
    assert_eq!(
        sections_of(&seams),
        [(
            "demo".to_owned(),
            "### MCP server: demo\n\nLate but welcome.".to_owned()
        )],
        "the first non-empty generation lands the section"
    );
    connection.dispose();
}
