use super::*;

#[test]
fn write_guidance_composes_both_arms() {
    assert_eq!(
        write_guidance(true),
        "Read an existing file before overwriting it with write and prefer edit for targeted changes."
    );
    assert_eq!(
        write_guidance(false),
        "Read an existing file before overwriting it with write."
    );
}
