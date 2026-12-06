//! The revolver ("drum") effect: each letter spins through its own alphabet and stops
//! on its character, left to right.
//!
//! Pure and side-effect free, so the frames can be tested against the brief's numbers.

/// The effect's parameters, straight from `[drum]`.
#[derive(Clone, Copy, Debug)]
pub struct Params {
    pub frame_ms: u64,
    pub start_frame: usize,
    pub step: usize,
    pub max_chars: usize,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            frame_ms: 35,
            start_frame: 5,
            step: 1,
            max_chars: 40,
        }
    }
}

const LOWER: &str = "abcdefghijklmnopqrstuvwxyz";
const UPPER: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGIT: &str = "0123456789";

/// The alphabet a character spins through, or `None` if it stays fixed.
fn alphabet(ch: char) -> Option<&'static str> {
    if ch.is_ascii_lowercase() {
        Some(LOWER)
    } else if ch.is_ascii_uppercase() {
        Some(UPPER)
    } else if ch.is_ascii_digit() {
        Some(DIGIT)
    } else {
        None
    }
}

/// How many characters take part: the first `max_chars` characters of the text.
fn animated_len(text: &str, params: &Params) -> usize {
    text.chars().count().min(params.max_chars)
}

/// The frame the i-th character stops on.
fn stop_of(i: usize, params: &Params) -> usize {
    params.start_frame + i * params.step
}

/// The last frame the effect draws: the highest stop among the characters that spin.
pub fn last_frame(text: &str, params: &Params) -> usize {
    let n = animated_len(text, params);
    text.chars()
        .take(n)
        .enumerate()
        .filter(|(_, ch)| alphabet(*ch).is_some())
        .map(|(i, _)| stop_of(i, params))
        .max()
        .unwrap_or(0)
}

/// The text at frame `frame`. Frame 0 is the first turn; at `last_frame` it is settled.
pub fn frame(text: &str, frame: usize, params: &Params) -> String {
    let n = animated_len(text, params);
    let mut out = String::with_capacity(text.len());
    for (i, ch) in text.chars().enumerate() {
        let stop = stop_of(i, params);
        let spin = i < n && frame < stop;
        match (spin, alphabet(ch)) {
            (true, Some(letters)) => {
                let len = letters.chars().count();
                let at = letters.chars().position(|c| c == ch).unwrap_or(0);
                let back = (stop - frame) % len;
                let index = (at + len - back) % len;
                out.push(letters.chars().nth(index).unwrap());
            }
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> Params {
        Params::default()
    }

    #[test]
    fn the_last_frame_is_the_settled_text() {
        let p = params();
        let text = "Hello 42";
        let last = last_frame(text, &p);
        assert_eq!(frame(text, last, &p), text);
        assert_eq!(frame(text, last + 3, &p), text);
    }

    #[test]
    fn the_first_letter_stops_on_frame_five() {
        let p = params();
        // 'a' is the first letter of the lower alphabet, so at frame 4 it shows the one
        // before it in the spin; at frame 5 it is itself.
        assert_eq!(frame("a", 5, &p), "a");
        assert_eq!(frame("a", 4, &p), "z");
        assert_eq!(frame("a", 0, &p), "v");
    }

    #[test]
    fn each_letter_stops_one_frame_later_than_the_one_before() {
        let p = params();
        // "ab": a stops at frame 5, b at frame 6.
        assert_eq!(frame("ab", 5, &p), "aa");
        assert_eq!(frame("ab", 6, &p), "ab");
        assert_eq!(frame("ab", 0, &p), "vv");
    }

    #[test]
    fn spaces_punctuation_and_cjk_stay_fixed() {
        let p = params();
        // The space and the hyphen never move, and neither does the CJK character.
        for f in 0..=last_frame("a-b あい", &p) {
            let shown = frame("a-b あい", f, &p);
            let chars: Vec<char> = shown.chars().collect();
            assert_eq!(chars[1], '-');
            assert_eq!(chars[3], ' ');
            assert_eq!(chars[4], 'あ');
            assert_eq!(chars[5], 'い');
        }
    }

    #[test]
    fn only_the_first_forty_characters_animate() {
        let p = params();
        let text = "a".repeat(60);
        // The 41st character never moves, so at frame 0 it is already settled.
        let shown = frame(&text, 0, &p);
        let chars: Vec<char> = shown.chars().collect();
        assert_eq!(chars[40], 'a');
        // The 40th still does.
        assert_ne!(chars[39], 'a');
    }

    #[test]
    fn all_three_alphabets_follow_the_same_rule() {
        let p = params();
        assert_eq!(frame("A", 4, &p), "Z");
        assert_eq!(frame("0", 4, &p), "9");
        assert_eq!(frame("0", 5, &p), "0");
    }

    #[test]
    fn an_empty_or_fixed_only_text_has_nothing_to_do() {
        let p = params();
        assert_eq!(last_frame("", &p), 0);
        assert_eq!(last_frame("   ", &p), 0);
        assert_eq!(frame("   ", 0, &p), "   ");
    }
}
