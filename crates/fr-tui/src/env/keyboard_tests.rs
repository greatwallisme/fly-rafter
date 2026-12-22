use super::keyboard::{TerminalProbe, classify_terminal_probe};

#[test]
fn da_reply_ends_the_probe_when_a_query_is_unanswered() {
    let (keyboard_only, done) = classify_terminal_probe(b"\x1b[?1;2$u\x1b[?62;22c");
    assert_eq!(
        keyboard_only,
        TerminalProbe {
            keyboard_enhanced: true,
            program_status: false,
        }
    );
    assert!(done, "DA after CSI-u decides the missing OSC 7501 query");

    let (none, done) = classify_terminal_probe(b"\x1b[?62;22c");
    assert_eq!(none, TerminalProbe::default());
    assert!(done, "DA alone decides both queries are unsupported");

    let (waiting, done) = classify_terminal_probe(b"\x1b[?1;2$u");
    assert!(waiting.keyboard_enhanced && !waiting.program_status);
    assert!(!done, "no DA yet: still waiting for the OSC reply");
}

#[test]
fn both_replies_or_osc_plus_da_decide_the_probe() {
    let both = b"\x1b[?1;2$u\x1b]7501;?\x1b\\";
    let (probe, done) = classify_terminal_probe(both);
    assert_eq!(
        probe,
        TerminalProbe {
            keyboard_enhanced: true,
            program_status: true,
        }
    );
    assert!(done);

    let (probe, done) = classify_terminal_probe(b"\x1b]7501;?:states=idle\x1b\\\x1b[?62;22c");
    assert_eq!(
        probe,
        TerminalProbe {
            keyboard_enhanced: false,
            program_status: true,
        }
    );
    assert!(done);
}
