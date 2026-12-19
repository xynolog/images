//! The one writer of Gremlin literals: nothing else puts a value into a
//! script. A statement is sent with its values written in, since Neptune
//! takes no bindings, and so a value written here is where an injection
//! would live. The live leg holds it: any text written through it and read
//! back from JanusGraph is itself (`examples/janusgraph_live.rs`).
//!
//! A string is written between single quotes. A backslash, a single quote,
//! a newline, a carriage return and a tab are written by their short
//! escapes, and every other character outside printable ASCII as `\uXXXX`,
//! one for each of its UTF-16 units. So what is written is printable ASCII
//! alone, and reads the same in `gremlin-lang` and in Groovy, where a
//! single-quoted string interpolates nothing.

use std::fmt::Write as _;

/// `text`, as a Gremlin string literal.
pub(crate) fn string(text: &str) -> String {
    let mut written = String::with_capacity(text.len() + 2);
    written.push('\'');
    for character in text.chars() {
        match character {
            '\\' => written.push_str("\\\\"),
            '\'' => written.push_str("\\'"),
            '\n' => written.push_str("\\n"),
            '\r' => written.push_str("\\r"),
            '\t' => written.push_str("\\t"),
            ' '..='~' => written.push(character),
            other => {
                let mut units = [0u16; 2];
                for unit in other.encode_utf16(&mut units) {
                    write!(written, "\\u{unit:04x}").expect("a String takes what is written to it");
                }
            }
        }
    }
    written.push('\'');
    written
}

/// `value`, as a Gremlin boolean literal.
pub(crate) fn boolean(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

#[cfg(test)]
mod tests {
    use super::{boolean, string};

    #[test]
    fn a_string_is_quoted_and_its_quote_and_backslash_are_escaped() {
        assert_eq!(string("it's"), r"'it\'s'");
        assert_eq!(string(r"back\slash"), r"'back\\slash'");
        assert_eq!(string(r"ends\"), r"'ends\\'");
        assert_eq!(string("'); g.V().drop(); ('"), r"'\'); g.V().drop(); (\''");
        assert_eq!(string(""), "''");
    }

    #[test]
    fn a_line_break_and_a_tab_are_written_by_their_short_escapes() {
        assert_eq!(string("a\nb\r\nc\td"), r"'a\nb\r\nc\td'");
    }

    #[test]
    fn every_other_character_outside_printable_ascii_is_a_utf_16_escape() {
        assert_eq!(string("café"), r"'caf\u00e9'");
        assert_eq!(string("\u{0}\u{7}\u{1b}"), r"'\u0000\u0007\u001b'");
        assert_eq!(string("\u{2028}\u{feff}"), r"'\u2028\ufeff'");
        assert_eq!(string("🧵"), r"'\ud83e\uddf5'");
    }

    #[test]
    fn what_is_written_is_printable_ascii_alone() {
        let every: String = (0..=0x10_ffff).filter_map(char::from_u32).collect();
        assert!(
            string(&every)
                .chars()
                .all(|written| matches!(written, ' '..='~'))
        );
    }

    #[test]
    fn a_boolean_is_its_word() {
        assert_eq!((boolean(true), boolean(false)), ("true", "false"));
    }
}
