// Word helpers shared by the PDF and EPUB views: finding saved words in a page
// (port of src/lib/highlight.ts), the word under a tap, cleaning a selection and
// the sentence around it. Offsets are char indices into a Vec<char>.

use std::collections::HashMap;

pub fn is_letter(c: char) -> bool {
    c.is_alphabetic() || is_mark(c)
}

fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F | 0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E | 0x3099..=0x309A)
}

/// Chinese, Japanese and Thai: no spaces between words.
pub fn no_spaces(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF | 0x31F0..=0x31FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F | 0x0E00..=0x0E7F | 0x3005 | 0x30FC)
}

fn hangul(c: char) -> bool {
    matches!(c as u32, 0xAC00..=0xD7AF | 0x1100..=0x11FF | 0x3130..=0x318F)
}

/// Korean particles written onto the noun before them, longest first.
const PARTICLES: [&str; 37] = [
    "으로부터",
    "에게서",
    "한테서",
    "으로서",
    "으로써",
    "이에요",
    "입니다",
    "에서",
    "에게",
    "한테",
    "까지",
    "부터",
    "처럼",
    "보다",
    "으로",
    "이랑",
    "하고",
    "께서",
    "이다",
    "예요",
    "은",
    "는",
    "이",
    "가",
    "을",
    "를",
    "에",
    "의",
    "도",
    "와",
    "과",
    "로",
    "만",
    "랑",
    "께",
    "요",
    "야",
];
const MAX_RUN: usize = 16;

fn particle_at(text: &[char], i: usize) -> bool {
    PARTICLES.iter().any(|p| {
        let pc: Vec<char> = p.chars().collect();
        text.len() >= i + pc.len() && text[i..i + pc.len()] == pc[..] && !text.get(i + pc.len()).is_some_and(|c| is_letter(*c))
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    pub start: usize,
    pub end: usize,
    pub color: [u8; 3],
}

pub fn parse_hex(c: &str) -> [u8; 3] {
    let h = c.trim_start_matches('#');
    let p = |i: usize| u8::from_str_radix(h.get(i..i + 2).unwrap_or("ea"), 16).unwrap_or(0xea);
    if h.len() >= 6 {
        [p(0), p(2), p(4)]
    } else {
        [0xea, 0xb3, 0x08]
    }
}

struct Entry {
    color: [u8; 3],
    bounded: bool,
}

/// Finds saved words and phrases: at each word start the longest saved entry wins.
pub struct Highlighter {
    words: HashMap<String, Entry>,
    max_len: usize,
}

impl Highlighter {
    pub fn new(colors: &[(String, String)]) -> Self {
        let mut words = HashMap::new();
        let mut max_len = 0;
        for (phrase, color) in colors {
            let key = phrase.to_lowercase();
            let n = key.chars().count();
            if n == 0 || n != phrase.chars().count() || words.contains_key(&key) {
                continue;
            }
            let bounded = !key.chars().any(no_spaces);
            words.insert(
                key,
                Entry {
                    color: parse_hex(color),
                    bounded,
                },
            );
            max_len = max_len.max(n);
        }
        Self { words, max_len }
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    pub fn ranges(&self, text: &[char]) -> Vec<Range> {
        let mut found = Vec::new();
        if self.words.is_empty() {
            return found;
        }
        // Per-char lowercase keeps offsets lined up ("İ" lowercases to two chars: keep it)
        let lower: Vec<char> = text
            .iter()
            .map(|c| {
                let mut l = c.to_lowercase();
                match (l.next(), l.next()) {
                    (Some(x), None) => x,
                    _ => *c,
                }
            })
            .collect();
        let mut key = String::new();
        let mut i = 0;
        while i < lower.len() {
            let first = lower[i];
            let mut best: Option<(usize, [u8; 3])> = None;
            if is_letter(first) {
                let at_start = i == 0 || !is_letter(lower[i - 1]);
                let cjk = no_spaces(first);
                let limit = lower.len().min(i + self.max_len);
                key.clear();
                key.push(first);
                let mut j = i + 1;
                while j <= limit {
                    let next = lower.get(j).copied();
                    let word_end = !next.is_some_and(is_letter);
                    let bounded_end = at_start && (word_end || (hangul(lower[j - 1]) && particle_at(&lower, j)));
                    if bounded_end || (cjk && j - i <= MAX_RUN) {
                        if let Some(e) = self.words.get(&key) {
                            if !e.bounded || bounded_end {
                                best = Some((j, e.color));
                            }
                        }
                    }
                    match next {
                        Some(n) if j < limit => key.push(n),
                        _ => break,
                    }
                    j += 1;
                }
            }
            match best {
                Some((end, color)) => {
                    found.push(Range { start: i, end, color });
                    i = end;
                }
                None => i += 1,
            }
        }
        found
    }
}

fn word_char(c: char) -> bool {
    is_letter(c) || c.is_numeric()
}

/// The word around char `i` ("don't" and "well-known" stay whole). Chinese and
/// Japanese have no word breaks: a saved word under the tap, else the one char.
pub fn word_at(text: &[char], i: usize, ranges: &[Range]) -> Option<(usize, usize)> {
    let c = *text.get(i)?;
    if let Some(r) = ranges.iter().find(|r| r.start <= i && i < r.end) {
        return Some((r.start, r.end));
    }
    if !word_char(c) {
        return None;
    }
    if no_spaces(c) {
        return Some((i, i + 1));
    }
    let inner = |k: usize| {
        matches!(text.get(k), Some('\'' | '’' | '-' | '‐'))
            && k > 0
            && text.get(k - 1).is_some_and(|c| word_char(*c))
            && text.get(k + 1).is_some_and(|c| word_char(*c))
    };
    let mut s = i;
    while s > 0 && (word_char(text[s - 1]) && !no_spaces(text[s - 1]) || inner(s - 1)) {
        s -= 1;
    }
    let mut e = i + 1;
    while e < text.len() && (word_char(text[e]) && !no_spaces(text[e]) || inner(e)) {
        e += 1;
    }
    Some((s, e))
}

/// Widens a dragged selection [s, e) to whole words at both ends.
pub fn snap(text: &[char], s: usize, e: usize) -> (usize, usize) {
    let e = e.min(text.len());
    if s >= e {
        return (s, e);
    }
    let start = word_at(text, s, &[]).map(|(a, _)| a).unwrap_or(s);
    let end = word_at(text, e - 1, &[]).map(|(_, b)| b).unwrap_or(e);
    (start.min(s), end.max(e))
}

/// Trims punctuation and quotes from both ends ("étals," → "étals"), joins lines
/// with single spaces, and drops line breaks between Chinese/Japanese characters.
pub fn clean_selection(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            let mut j = i;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            let joins_cjk = i > 0 && no_spaces(chars[i - 1]) && chars.get(j).is_some_and(|c| no_spaces(*c));
            if !joins_cjk {
                out.push(' ');
            }
            i = j;
        } else {
            out.push(c);
            i += 1;
        }
    }
    let t = out.trim_matches(|c: char| !(c.is_alphanumeric() || is_mark(c)));
    t.trim().to_string()
}

/// The sentence around [start, end), for saving with the word.
pub fn sentence_around(text: &[char], start: usize, end: usize) -> String {
    let stop = |c: char| matches!(c, '.' | '!' | '?' | '。' | '！' | '？' | '…');
    let mut s = start.min(text.len());
    let mut n = 0;
    while s > 0 && !stop(text[s - 1]) && n < 400 {
        s -= 1;
        n += 1;
    }
    let mut e = end.min(text.len());
    n = 0;
    while e < text.len() && n < 400 {
        let c = text[e];
        e += 1;
        n += 1;
        if stop(c) {
            break;
        }
    }
    let s: String = text[s..e].iter().collect();
    clean_spaces(&s)
}

pub fn clean_spaces(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn finds_words_and_phrases() {
        let h = Highlighter::new(&[
            ("ice cream".into(), "#ff0000".into()),
            ("ice".into(), "#00ff00".into()),
            ("猫".into(), "#0000ff".into()),
        ]);
        let t = chars("Ice cream, nice ice. 我的猫很好");
        let r = h.ranges(&t);
        assert_eq!(r.len(), 3);
        assert_eq!((r[0].start, r[0].end, r[0].color), (0, 9, [255, 0, 0]));
        assert_eq!((r[1].start, r[1].end), (16, 19));
        assert_eq!(t[r[2].start], '猫');
    }

    #[test]
    fn korean_particles() {
        let h = Highlighter::new(&[("친구".into(), "#ff0000".into())]);
        assert_eq!(h.ranges(&chars("친구와 갔다")).len(), 1);
        assert_eq!(h.ranges(&chars("친구들")).len(), 0);
    }

    #[test]
    fn words() {
        let t = chars("I don't know well-known «étals», ok");
        assert_eq!(word_at(&t, 3, &[]), Some((2, 7)));
        let (s, e) = word_at(&t, 15, &[]).unwrap();
        assert_eq!(t[s..e].iter().collect::<String>(), "well-known");
        assert_eq!(clean_selection(" «étals», "), "étals");
        assert_eq!(clean_selection("今日は\n天気"), "今日は天気");
        assert_eq!(sentence_around(&chars("One. Two words here! Three"), 5, 8), "Two words here!");
    }
}
