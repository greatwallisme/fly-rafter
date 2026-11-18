//! Pins for the shared scripted-HTTP helper (`common`).
//!
//! The defect these replace was recorded as a "load-dependent flake":
//! `ptc_run` went red on two consecutive full-gate runs at the same
//! point, and the cause was a single `read` stopping inside a segmented
//! request body, so the title marker was never seen and every later
//! turn shifted by one script. A regression test that only reproduces
//! under load is not a pin, so these tests drive the segmentation
//! explicitly: the head is written, the writer sleeps, and only then
//! does the body land.

use std::io::Write as _;
use std::net::{TcpListener, TcpStream};
use std::thread::JoinHandle;
use std::time::Duration;

mod common;

/// Writes one request over loopback in two segments split at `split`,
/// with a pause between them, and returns what [`common::read_http_request`]
/// reassembled.
fn read_a_split_request(body: &str, split: usize) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("the listener binds");
    let address = listener.local_addr().expect("the listener addr");
    let head = format!(
        "POST /v1/messages HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let (first, second) = (body[..split].to_owned(), body[split..].to_owned());
    let writer: JoinHandle<()> = std::thread::spawn(move || {
        let mut stream = TcpStream::connect(address).expect("the writer connects");
        stream.write_all(head.as_bytes()).expect("the head writes");
        stream.write_all(first.as_bytes()).expect("the first part");
        // The gap that makes the segmentation real: a reader that stops
        // after one `read` returns before the second part exists.
        std::thread::sleep(Duration::from_millis(100));
        stream
            .write_all(second.as_bytes())
            .expect("the second part");
    });
    let (mut reader, _) = listener.accept().expect("the reader accepts");
    let request = common::read_http_request(&mut reader);
    writer.join().expect("the writer joins");
    request
}

#[test]
fn a_segmented_body_is_read_to_its_declared_length() {
    let request = read_a_split_request("{\"purpose\":\"session-title\",\"messages\":[]}", 0);
    assert!(
        request.contains("\"purpose\":\"session-title\""),
        "the body crosses the segment boundary and must be reassembled: {request:?}"
    );
}

#[test]
fn a_marker_split_across_segments_is_still_recognized() {
    // Split inside the marker itself: neither half carries it.
    let request = read_a_split_request("{\"purpose\":\"session-title\",\"messages\":[]}", 12);
    assert!(
        common::is_title_request(&request),
        "a marker split inside itself is only visible after reassembly: {request:?}"
    );
}

#[test]
fn the_title_predicate_covers_every_provider_spelling() {
    let spellings = [
        "{\"purpose\":\"session-title\"}",
        "Create a concise title for an AI coding-assistant session: ...",
        "Generate the session title from this JSON array of human messages: ...",
    ];
    for spelling in spellings {
        assert!(
            common::is_title_request(spelling),
            "the title face is spelled {spelling:?} by some assembly"
        );
    }
    assert!(
        !common::is_title_request("{\"messages\":[{\"role\":\"user\",\"content\":\"say hi\"}]}"),
        "a plain conversation turn is not a title request"
    );
}
