//! Reading text files and a few whole-text helpers.

/// What a plain-text file turned out to contain.
#[derive(Debug, PartialEq, Eq)]
pub enum Decoded {
    Text(String),
    /// An image, archive or other binary file: not something to show as text.
    Binary,
    /// Not UTF-8 or UTF-16; the platform may still know the legacy encoding.
    UnknownEncoding,
}

/// UTF-16 (with a byte-order mark), then binary sniffing, then UTF-8.
pub fn decode(data: &[u8]) -> Decoded {
    let utf16 = match data {
        [0xFF, 0xFE, rest @ ..] => Some((rest, u16::from_le_bytes as fn([u8; 2]) -> u16)),
        [0xFE, 0xFF, rest @ ..] => Some((rest, u16::from_be_bytes as fn([u8; 2]) -> u16)),
        _ => None,
    };
    if let Some((rest, from)) = utf16
        && rest.len() % 2 == 0
    {
        let units: Vec<u16> = rest.chunks_exact(2).map(|c| from([c[0], c[1]])).collect();
        if let Ok(s) = String::from_utf16(&units) {
            return Decoded::Text(s);
        }
    }
    // NUL bytes outside UTF-16 mean a binary file (image, archive, executable).
    if data.iter().take(8_192).any(|&b| b == 0) {
        return Decoded::Binary;
    }
    let body = data.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(data);
    match std::str::from_utf8(body) {
        Ok(s) => Decoded::Text(s.to_owned()),
        Err(_) => Decoded::UnknownEncoding,
    }
}

/// Lines as an editor counts them: a trailing newline does not add a line.
pub fn line_count(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    let newlines = text.bytes().filter(|&b| b == b'\n').count();
    if text.ends_with('\n') { newlines } else { newlines + 1 }
}

/// Length in UTF-16 code units, the unit both native text controls count in.
pub fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// The UTF-16 offset at which each line starts, for the line-number gutter.
/// A trailing newline starts one more (empty) line. `\r\n`, `\n` and a lone `\r` all break.
pub fn line_starts_utf16(units: &[u16]) -> Vec<usize> {
    let mut starts = vec![0];
    let mut i = 0;
    while i < units.len() {
        match units[i] {
            0x0D if units.get(i + 1) == Some(&0x0A) => {
                i += 1;
                starts.push(i + 1);
            }
            0x0A | 0x0D | 0x2028 | 0x2029 => starts.push(i + 1),
            _ => {}
        }
        i += 1;
    }
    starts
}

/// Index of the line containing the UTF-16 offset `at`.
pub fn line_of(starts: &[usize], at: usize) -> usize {
    starts.partition_point(|&s| s <= at).saturating_sub(1)
}

/// One line of text for pasting elsewhere ("include line breaks when copying" turned off).
pub fn flatten_line_breaks(s: &str) -> String {
    s.replace("\r\n", " ").replace(['\n', '\r'], " ")
}

pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_utf8_and_strips_bom() {
        assert_eq!(decode(b"hi \xe2\x98\x90"), Decoded::Text("hi \u{2610}".into()));
        assert_eq!(decode(b"\xef\xbb\xbfhi"), Decoded::Text("hi".into()));
    }

    #[test]
    fn decodes_both_utf16_byte_orders() {
        assert_eq!(decode(&[0xFF, 0xFE, b'a', 0, b'b', 0]), Decoded::Text("ab".into()));
        assert_eq!(decode(&[0xFE, 0xFF, 0, b'a', 0, b'b']), Decoded::Text("ab".into()));
    }

    #[test]
    fn rejects_binary_and_flags_legacy_encodings() {
        assert_eq!(decode(b"PNG\0\0\x01"), Decoded::Binary);
        assert_eq!(decode(b"caf\xe9"), Decoded::UnknownEncoding);
    }

    #[test]
    fn counts_lines() {
        assert_eq!(line_count(""), 0);
        assert_eq!(line_count("a"), 1);
        assert_eq!(line_count("a\n"), 1);
        assert_eq!(line_count("a\nb"), 2);
        assert_eq!(line_count("a\r\nb\r\n"), 2);
    }

    #[test]
    fn finds_line_starts_for_every_break_style() {
        let u: Vec<u16> = "a\r\nb\rc\nd\n".encode_utf16().collect();
        let starts = line_starts_utf16(&u);
        assert_eq!(starts, vec![0, 3, 5, 7, 9]);
        assert_eq!(line_of(&starts, 0), 0);
        assert_eq!(line_of(&starts, 4), 1);
        assert_eq!(line_of(&starts, 9), 4);
    }

    #[test]
    fn flattens() {
        assert_eq!(flatten_line_breaks("a\r\nb\nc\rd"), "a b c d");
    }
}
