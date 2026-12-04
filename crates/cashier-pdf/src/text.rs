//! Text in the standard Helvetica fonts: encoding, measuring and wrapping.

use crate::metrics::{HELVETICA, HELVETICA_BOLD};

/// One of the two fonts the renderer uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Font {
    Regular,
    Bold,
}

impl Font {
    fn widths(self) -> &'static [u16; 256] {
        match self {
            Self::Regular => &HELVETICA,
            Self::Bold => &HELVETICA_BOLD,
        }
    }
}

/// Encodes `text` in `WinAnsiEncoding`. A character the encoding has no code
/// for becomes `?`.
pub(crate) fn encode(text: &str) -> Vec<u8> {
    text.chars().map(win_ansi).collect()
}

fn win_ansi(c: char) -> u8 {
    match c {
        ' '..='~' | '\u{a0}'..='\u{ff}' => u8::try_from(u32::from(c)).unwrap_or(b'?'),
        '€' => 0x80,
        '‚' => 0x82,
        'ƒ' => 0x83,
        '„' => 0x84,
        '…' => 0x85,
        '†' => 0x86,
        '‡' => 0x87,
        'ˆ' => 0x88,
        '‰' => 0x89,
        'Š' => 0x8a,
        '‹' => 0x8b,
        'Œ' => 0x8c,
        'Ž' => 0x8e,
        '\u{2018}' => 0x91,
        '\u{2019}' => 0x92,
        '\u{201c}' => 0x93,
        '\u{201d}' => 0x94,
        '•' => 0x95,
        '\u{2013}' => 0x96,
        '\u{2014}' => 0x97,
        '˜' => 0x98,
        '™' => 0x99,
        'š' => 0x9a,
        '›' => 0x9b,
        'œ' => 0x9c,
        'ž' => 0x9e,
        'Ÿ' => 0x9f,
        '\t' | '\n' | '\r' => b' ',
        _ => b'?',
    }
}

/// The width of `text` in points at `size`.
pub(crate) fn width(text: &str, font: Font, size: f32) -> f32 {
    let widths = font.widths();
    let units: u32 = encode(text)
        .into_iter()
        .map(|code| u32::from(widths[usize::from(code)]))
        .sum();
    // Widths of a few hundred characters stay far below f32's exact range.
    #[allow(clippy::cast_precision_loss, reason = "the sum stays far below 2^24")]
    let units = units as f32;
    units * size / 1000.0
}

/// Breaks `text` into lines no wider than `max` points. Words longer than a
/// line are broken between characters. Line breaks in `text` are kept.
pub(crate) fn wrap(text: &str, font: Font, size: f32, max: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if width(&candidate, font, size) <= max {
                line = candidate;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            for c in word.chars() {
                let mut longer = line.clone();
                longer.push(c);
                if !line.is_empty() && width(&longer, font, size) > max {
                    lines.push(std::mem::take(&mut line));
                    line.push(c);
                } else {
                    line = longer;
                }
            }
        }
        lines.push(line);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_maps_currency_signs_and_replaces_the_rest() {
        assert_eq!(encode("€£$¥"), [0x80, 0xa3, b'$', 0xa5]);
        assert_eq!(encode("a→b"), b"a?b");
    }

    #[test]
    fn width_sums_the_glyph_widths() {
        // H 722, e 556, l 222, l 222, o 556 in Helvetica.
        assert!((width("Hello", Font::Regular, 10.0) - 22.78).abs() < 0.001);
        assert!(width("Hello", Font::Bold, 10.0) > width("Hello", Font::Regular, 10.0));
    }

    #[test]
    fn wrap_breaks_between_words() {
        let lines = wrap("one two three four", Font::Regular, 10.0, 40.0);
        assert_eq!(lines, ["one two", "three", "four"]);
    }

    #[test]
    fn wrap_breaks_a_long_word_between_characters() {
        let lines = wrap("abcdefghijklmnop", Font::Regular, 10.0, 30.0);
        assert!(lines.len() > 1);
        assert_eq!(lines.concat(), "abcdefghijklmnop");
        assert!(
            lines
                .iter()
                .all(|line| width(line, Font::Regular, 10.0) <= 30.0)
        );
    }

    #[test]
    fn wrap_keeps_line_breaks_and_empty_text() {
        assert_eq!(wrap("a\nb", Font::Regular, 10.0, 100.0), ["a", "b"]);
        assert_eq!(wrap("", Font::Regular, 10.0, 100.0), [""]);
    }
}
