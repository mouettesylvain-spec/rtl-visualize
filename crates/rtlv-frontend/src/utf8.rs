//! slang copies the bytes of string literals into its JSON unchanged, so sources in a
//! legacy 8-bit encoding give output (and source text) that is not UTF-8. Every byte
//! that is not part of a UTF-8 sequence is read as Latin-1: nothing is lost, and
//! strings that differ stay different.

use std::borrow::Cow;

pub(crate) fn decode(bytes: &[u8]) -> Cow<'_, str> {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(bytes.len() + bytes.len() / 8);
    for chunk in bytes.utf8_chunks() {
        out.push_str(chunk.valid());
        out.extend(chunk.invalid().iter().map(|&b| char::from(b)));
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_invalid_bytes_are_reinterpreted() {
        assert!(matches!(
            decode("a é \u{1f600}".as_bytes()),
            Cow::Borrowed(_)
        ));
        assert_eq!(
            decode(b"d\xe9bit \xc3\xa9 \"\xc3\" \xed\xa0\x80"),
            "débit é \"Ã\" í\u{a0}\u{80}"
        );
        // a truncated sequence does not swallow the quote that follows it
        assert_eq!(decode(b"\"\xf0\x9f\""), "\"ð\u{9f}\"");
    }
}
