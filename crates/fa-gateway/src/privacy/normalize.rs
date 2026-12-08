//! Text normalisation for matching, with a map back to the original.
//!
//! Matching never runs on the raw text. It runs on a folded copy: compatibility
//! decomposition (NFKD, so fullwidth letters and ligatures become plain ones),
//! accents and other combining marks dropped, format characters (zero-width
//! spaces, bidi marks, soft hyphens, variation selectors) dropped, a few
//! look-alike Cyrillic and Greek letters folded to Latin, case folded,
//! whitespace runs collapsed to one space. Every byte of the folded text
//! remembers the range of the original it came from, so a redaction replaces
//! the original characters.

use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// The folded text and its way back.
#[derive(Debug, Clone)]
pub(crate) struct Norm {
    /// Folded text.
    pub text: String,
    /// For each byte of `text`, where its source character starts in the original.
    start: Vec<usize>,
    /// For each byte of `text`, where its source character ends in the original.
    end: Vec<usize>,
}

impl Norm {
    pub(crate) fn new(original: &str) -> Self {
        let mut norm = Self {
            text: String::with_capacity(original.len()),
            start: Vec::with_capacity(original.len()),
            end: Vec::with_capacity(original.len()),
        };
        let mut last_space = false;
        for (i, c) in original.char_indices() {
            let e = i + c.len_utf8();
            if is_format(c) {
                continue;
            }
            if c.is_whitespace() {
                if last_space {
                    if let Some(last) = norm.end.last_mut() {
                        *last = e;
                    }
                } else if !norm.text.is_empty() {
                    norm.push(' ', i, e);
                    last_space = true;
                }
                continue;
            }
            for d in std::iter::once(c).nfkd() {
                if is_combining_mark(d) {
                    continue;
                }
                for l in d.to_lowercase() {
                    norm.push(fold(l), i, e);
                }
            }
            last_space = false;
        }
        // A trailing space carries no meaning.
        if norm.text.ends_with(' ') {
            norm.text.pop();
            norm.start.pop();
            norm.end.pop();
        }
        norm
    }

    fn push(&mut self, c: char, s: usize, e: usize) {
        self.text.push(c);
        for _ in 0..c.len_utf8() {
            self.start.push(s);
            self.end.push(e);
        }
    }

    /// The range of the original text that folded bytes `a..b` came from.
    pub(crate) fn original_range(&self, a: usize, b: usize) -> (usize, usize) {
        debug_assert!(a < b && b <= self.text.len());
        (self.start[a], self.end[b - 1])
    }
}

/// Invisible characters (Unicode `Cf` and a few look-alikes) that can split a
/// word without changing how it reads.
fn is_format(c: char) -> bool {
    matches!(c as u32,
        0x00AD | 0x034F | 0x0600..=0x0605 | 0x061C | 0x06DD | 0x070F | 0x115F | 0x1160
        | 0x17B4 | 0x17B5 | 0x180B..=0x180F
        | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F
        | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0xFFF9..=0xFFFB
        | 0xE0000..=0xE007F | 0xE0100..=0xE01EF)
}

/// Folds look-alike letters and punctuation. Not a full confusables table.
fn fold(c: char) -> char {
    match c {
        '\u{2019}' | '\u{2018}' | '\u{02BC}' | '\u{2032}' => '\'',
        '\u{0430}' | '\u{03B1}' => 'a',
        '\u{0435}' | '\u{0451}' => 'e',
        '\u{043E}' | '\u{03BF}' => 'o',
        '\u{0440}' | '\u{03C1}' => 'p',
        '\u{0441}' => 'c',
        '\u{0445}' => 'x',
        '\u{0443}' => 'y',
        '\u{0456}' | '\u{0131}' => 'i',
        '\u{0455}' => 's',
        '\u{0458}' => 'j',
        '\u{043D}' => 'h',
        '\u{043A}' | '\u{03BA}' => 'k',
        '\u{043C}' => 'm',
        '\u{0442}' | '\u{03C4}' => 't',
        '\u{0432}' | '\u{03B2}' => 'b',
        '\u{03BD}' => 'v',
        _ => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_case_width_and_invisible_characters() {
        let n = Norm::new("A\u{200b}NN\u{ff21}  Lee\u{a0}\u{a0}x");
        assert_eq!(n.text, "anna lee x");
    }

    #[test]
    fn maps_a_folded_range_back_to_the_original() {
        let original = "Hi A\u{200b}nna!";
        let n = Norm::new(original);
        let a = n.text.find("anna").unwrap();
        let (s, e) = n.original_range(a, a + 4);
        assert_eq!(&original[s..e], "A\u{200b}nna");
    }

    #[test]
    fn drops_accents_and_folds_homoglyphs() {
        assert_eq!(Norm::new("Zo\u{eb}").text, "zoe");
        assert_eq!(Norm::new("\u{410}nn\u{430}").text, "anna");
    }
}
