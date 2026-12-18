//! Encoded on-screen label tables (each byte XOR-encoded with [`ENC_KEY`]).
//!
//! Rendering decodes them on the fly; no plain ASCII label text is stored in the binary.

/// XOR key applied to every byte of the label tables.
pub(crate) const ENC_KEY: u8 = 0x5A;

/// Menu heading.
pub(crate) const TXT_00: [u8; 8] = [0x0a, 0x1b, 0x0e, 0x0e, 0x1f, 0x08, 0x14, 0x09];
/// Menu entry 0.
pub(crate) const TXT_01: [u8; 6] = [0x18, 0x16, 0x15, 0x19, 0x11, 0x09];
/// Menu entry 1.
pub(crate) const TXT_02: [u8; 5] = [0x08, 0x1b, 0x16, 0x16, 0x03];
/// Menu entry 2.
pub(crate) const TXT_03: [u8; 5] = [0x0e, 0x08, 0x1b, 0x13, 0x16];
/// Menu entry 3.
pub(crate) const TXT_04: [u8; 6] = [0x18, 0x08, 0x13, 0x19, 0x11, 0x09];
/// Menu entry 4.
pub(crate) const TXT_05: [u8; 5] = [0x09, 0x0d, 0x1b, 0x08, 0x17];
/// Menu entry 5.
pub(crate) const TXT_06: [u8; 7] = [0x1e, 0x1f, 0x09, 0x19, 0x1f, 0x14, 0x0e];
/// Menu entry 6.
pub(crate) const TXT_07: [u8; 5] = [0x1d, 0x16, 0x13, 0x1e, 0x1f];
/// Menu entry 7.
pub(crate) const TXT_08: [u8; 4] = [0x0b, 0x0f, 0x13, 0x0e];
/// End-of-run overlay label.
pub(crate) const TXT_09: [u8; 9] = [0x08, 0x0f, 0x14, 0x7a, 0x1f, 0x14, 0x1e, 0x1f, 0x1e];
/// Count label with a trailing space.
pub(crate) const TXT_10: [u8; 6] = [0x19, 0x15, 0x0f, 0x14, 0x0e, 0x7a];
/// Best label with a trailing space.
pub(crate) const TXT_11: [u8; 5] = [0x18, 0x1f, 0x09, 0x0e, 0x7a];
/// Count label.
pub(crate) const TXT_12: [u8; 5] = [0x19, 0x15, 0x0f, 0x14, 0x0e];
/// Best label.
pub(crate) const TXT_13: [u8; 4] = [0x18, 0x1f, 0x09, 0x0e];
/// Level label.
pub(crate) const TXT_14: [u8; 5] = [0x16, 0x1f, 0x0c, 0x1f, 0x16];
/// Next-piece label.
pub(crate) const TXT_15: [u8; 4] = [0x14, 0x1f, 0x02, 0x0e];
/// Pause overlay label.
pub(crate) const TXT_16: [u8; 6] = [0x0a, 0x1b, 0x0f, 0x09, 0x1f, 0x1e];
/// Spares label with a trailing space.
pub(crate) const TXT_17: [u8; 7] = [0x09, 0x0a, 0x1b, 0x08, 0x1f, 0x09, 0x7a];
/// Pause overlay entry that continues the run.
pub(crate) const TXT_18: [u8; 6] = [0x08, 0x1f, 0x09, 0x0f, 0x17, 0x1f];

#[cfg(test)]
mod tests {
    use super::*;

    /// Every label decodes into the font's range (`' '..='Z'`) and none is stored as plain text.
    #[test]
    fn labels_decode_into_the_font_and_are_not_plain_text() {
        let all: [&[u8]; 19] = [
            &TXT_00, &TXT_01, &TXT_02, &TXT_03, &TXT_04, &TXT_05, &TXT_06, &TXT_07, &TXT_08,
            &TXT_09, &TXT_10, &TXT_11, &TXT_12, &TXT_13, &TXT_14, &TXT_15, &TXT_16, &TXT_17,
            &TXT_18,
        ];
        for label in all {
            assert_ne!(label.len(), 0);
            assert!(
                label
                    .iter()
                    .all(|&b| (b' '..=b'Z').contains(&(b ^ ENC_KEY)))
            );
            assert!(
                !label.iter().all(u8::is_ascii_uppercase),
                "stored as plain text"
            );
        }
        // a label ending in a trailing space keeps every letter (the length of its table)
        assert_eq!(TXT_17.len(), 7);
        assert_eq!(TXT_17[5] ^ ENC_KEY, b'S');
        assert_eq!(TXT_17[6] ^ ENC_KEY, b' ');
    }
}
