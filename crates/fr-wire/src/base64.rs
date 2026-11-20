//! The shared base64 codec for byte payloads crossing the dynamic
//! channel (the fr byte-transport spelling): the standard RFC 4648
//! alphabet with padding, the shape the fs byte reads already ride.
//!
//! The kernel-family service faces carry JSON; binary payloads ride
//! this encoding inside the JSON document (the `attachments` save
//! face's image bytes, the fs byte reads).

const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Encodes one byte slice as padded standard base64.
#[must_use]
pub fn encode_base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).map_or(0, |byte| u32::from(*byte));
        let b2 = chunk.get(2).map_or(0, |byte| u32::from(*byte));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// The base64 decode failure: which character position was invalid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeError {
    /// The zero-based index of the offending character.
    pub position: usize,
}

/// Decodes one padded standard base64 string; whitespace and invalid
/// characters reject with the first offending position.
///
/// # Errors
///
/// [`DecodeError`] at the first invalid character or a dangling
/// non-canonical tail.
pub fn decode_base64(text: &str) -> Result<Vec<u8>, DecodeError> {
    const fn value(byte: u8) -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let mut index = 0;
    while index < bytes.len() {
        let end = (index + 4).min(bytes.len());
        let window = &bytes[index..end];
        // Canonical text carries only full four-character groups; a
        // dangling short tail is non-canonical.
        if window.len() != 4 {
            return Err(DecodeError { position: index });
        }
        let mut sextets = [0_u8; 4];
        let mut written = 0;
        let mut padding_at: Option<usize> = None;
        for (offset, &byte) in window.iter().enumerate() {
            if byte == b'=' {
                // Padding is legal only as the final group's last one or two
                // characters: a padded group that is not the string's last
                // group is concatenation ("Zg==Zm9v"), and interior
                // positions are non-canonical outright.
                let is_last_group = index + 4 == bytes.len();
                if offset + 1 != window.len() && offset + 2 != window.len() || !is_last_group {
                    return Err(DecodeError {
                        position: index + offset,
                    });
                }
                for &tail in &window[offset..] {
                    if tail != b'=' {
                        return Err(DecodeError {
                            position: index + offset,
                        });
                    }
                }
                padding_at = Some(offset);
                break;
            }
            let Some(decoded) = value(byte) else {
                return Err(DecodeError {
                    position: index + offset,
                });
            };
            sextets[written] = decoded;
            written += 1;
        }
        // The dropped low bits a canonical encoder always leaves zero must
        // actually be zero (RFC 4648 non-canonical-tail rule): "Zh==" (0x68
        // in the low 4 sextet bits) never comes out of an encoder, and
        // accepting it would silently reinterpret concatenated payloads
        // (foundation.md item 12).
        match padding_at {
            Some(2) => {
                if sextets[1] & 0x0f != 0 {
                    return Err(DecodeError {
                        position: index + 1,
                    });
                }
            }
            Some(3) => {
                if sextets[2] & 0x03 != 0 {
                    return Err(DecodeError {
                        position: index + 2,
                    });
                }
            }
            // The scan above already refuses pad positions that are not the
            // last one or two characters of the final group, so padding at
            // offset 0 or 1 of a full four-character group cannot be
            // canonical either (it would leave no payload sextets or a
            // one-sextet group, both non-decodable).
            Some(0 | 1) => {
                return Err(DecodeError {
                    position: index + padding_at.unwrap_or(0),
                });
            }
            _ => {}
        }
        match written {
            0 => {}
            1 => {
                return Err(DecodeError { position: index });
            }
            2 => out.push(sextets[0] << 2 | sextets[1] >> 4),
            3 => {
                out.push(sextets[0] << 2 | sextets[1] >> 4);
                out.push(sextets[1] << 4 | sextets[2] >> 2);
            }
            _ => {
                out.push(sextets[0] << 2 | sextets[1] >> 4);
                out.push(sextets[1] << 4 | sextets[2] >> 2);
                out.push(sextets[2] << 6 | sextets[3]);
            }
        }
        index = end;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{decode_base64, encode_base64};

    #[test]
    fn round_trips_known_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foob"), "Zm9vYg==");
        assert_eq!(encode_base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
        for vector in [
            &b""[..],
            b"f",
            b"fo",
            b"foo",
            b"foob",
            b"fooba",
            b"foobar",
            &[0_u8, 255, 10, 128, 7],
        ] {
            assert_eq!(
                decode_base64(&encode_base64(vector)).expect("decodes"),
                vector
            );
        }
    }

    #[test]
    fn decode_rejects_invalid_characters_and_tails() {
        let _ = decode_base64("Zg==x").unwrap_err();
        let _ = decode_base64("Z*==").unwrap_err();
        let _ = decode_base64("Z").unwrap_err();
        let _ = decode_base64("Zg=").unwrap_err();
        let error = decode_base64("Zg*=Zm9v").expect_err("first bad position");
        assert_eq!(error.position, 2);
    }

    /// RFC 4648 canonical-tail rules (foundation.md item 12): padding is
    /// legal only in the final group, a non-final group must not carry
    /// `=`, and the dropped low bits of the final group must be zero.
    #[test]
    fn decode_rejects_concatenation_and_nonzero_dropped_bits() {
        // Concatenation ("Zg==" + "Zm9v") must refuse: `=` appears inside a
        // group that is not the string's final group. The old decoder
        // accepted it and returned the concatenation of both payloads
        // ([102,102,111,111]). The refusal points at the first `=`
        // (position 2).
        let error = decode_base64("Zg==Zm9v").expect_err("padding not in final group");
        assert_eq!(error.position, 2);
        // A non-final group with interior padding refuses the same way.
        let error = decode_base64("Zm==Zm9v").expect_err("interior padding");
        assert_eq!(error.position, 2);
        // Nonzero dropped bits in the final group refuse: "Zh==" carries
        // 0x8 in the low 4 sextet bits, which no encoder emits.
        let error = decode_base64("Zh==").expect_err("nonzero dropped bits (one pad)");
        assert_eq!(error.position, 1);
        // One-pad form: "Zm9=" has nonzero low 2 bits on the third sextet
        // (61 & 0x03 = 1); the canonical encoding of those bytes is "Zm8=".
        let error = decode_base64("Zm9=").expect_err("nonzero dropped bits (two pads)");
        assert_eq!(error.position, 2);
        // The canonical forms still decode.
        assert_eq!(decode_base64("Zg==").unwrap_or_default(), b"f");
        assert_eq!(decode_base64("Zm8=").unwrap_or_default(), b"fo");
        assert_eq!(decode_base64("Zm9v").unwrap_or_default(), b"foo");
    }

    /// Mutation check for the canonical-tail guard: every dropped bit the
    /// decoder ignores must actually be zero in the canonical alphabet.
    #[test]
    fn encoder_output_always_satisfies_the_canonical_tail_guard() {
        for len in 0..=64usize {
            let payload: Vec<u8> = (0..len)
                .map(|index| u8::try_from(index * 37 % 256).unwrap_or(0))
                .collect();
            let encoded = encode_base64(&payload);
            let decoded = decode_base64(&encoded)
                .unwrap_or_else(|error| panic!("{encoded} must decode: {error:?}"));
            assert_eq!(decoded, payload);
        }
    }
}
