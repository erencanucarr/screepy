use std::collections::BTreeMap;

use super::model::RawWord;
use super::models::Script;
use crate::config::{Engine, Ocr};

// ---- scripts

pub fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x11FF
        | 0x2E80..=0x2FDF
        | 0x3005..=0x3007
        | 0x3041..=0x3096
        | 0x309D..=0x309F
        | 0x30A1..=0x30FA
        | 0x30FD..=0x30FF
        | 0x3105..=0x312F
        | 0x3131..=0x318E
        | 0x31A0..=0x31BF
        | 0x31F0..=0x31FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA960..=0xA97F
        | 0xAC00..=0xD7FF
        | 0xF900..=0xFAFF
        | 0xFF66..=0xFF6F
        | 0xFF71..=0xFF9D
        | 0xFFA0..=0xFFDC
        | 0x20000..=0x323AF)
}

pub fn has_cjk(text: &str) -> bool {
    text.chars().any(is_cjk)
}

// ---- languages

pub fn other_languages(ocr: &Ocr) -> Vec<String> {
    if ocr.engine != Engine::Auto {
        return Vec::new();
    }
    let (cjk, other): (Vec<&String>, Vec<&String>) = ocr
        .languages
        .iter()
        .partition(|l| Script::of_language(l).is_some());
    if cjk.is_empty() {
        return Vec::new();
    }
    other.into_iter().cloned().collect()
}

// ---- lines

struct Span {
    x: f64,
    y: f64,
    r: f64,
    b: f64,
    cjk: bool,
}

impl Span {
    fn holds(&self, w: &RawWord) -> bool {
        let (cx, cy) = (w.x + w.w / 2.0, w.y + w.h / 2.0);
        cx >= self.x && cx <= self.r && cy >= self.y && cy <= self.b
    }
}

type Key = (i64, i64, i64);

fn key(w: &RawWord) -> Key {
    (w.block, w.par, w.line)
}

fn spans(words: &[RawWord]) -> BTreeMap<Key, Span> {
    let mut out: BTreeMap<Key, Span> = BTreeMap::new();
    for w in words {
        let s = out.entry(key(w)).or_insert(Span {
            x: w.x,
            y: w.y,
            r: w.x + w.w,
            b: w.y + w.h,
            cjk: false,
        });
        s.x = s.x.min(w.x);
        s.y = s.y.min(w.y);
        s.r = s.r.max(w.x + w.w);
        s.b = s.b.max(w.y + w.h);
        s.cjk |= has_cjk(&w.text);
    }
    out
}

pub fn wants_second_pass(first: &[RawWord]) -> bool {
    first.is_empty() || spans(first).values().any(|s| !s.cjk)
}

pub fn merge(first: Vec<RawWord>, second: Vec<RawWord>) -> Vec<RawWord> {
    if second.is_empty() {
        return first;
    }
    let lines = spans(&first);
    if !lines.values().any(|s| s.cjk) {
        return second;
    }
    let second: Vec<RawWord> = second
        .into_iter()
        .filter(|w| !lines.values().any(|s| s.cjk && s.holds(w)))
        .collect();
    let shift = first.iter().map(|w| w.block).max().unwrap_or(0).max(0) + 1;
    let mut out: Vec<RawWord> = first
        .into_iter()
        .filter(|w| {
            let s = &lines[&key(w)];
            s.cjk || !second.iter().any(|t| s.holds(t))
        })
        .collect();
    out.extend(second.into_iter().map(|mut w| {
        w.block += shift;
        w
    }));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(line: i64, x: f64, y: f64, text: &str) -> RawWord {
        RawWord {
            block: 1,
            par: line,
            line: 1,
            x,
            y,
            w: 40.0,
            h: 20.0,
            text: text.into(),
        }
    }

    fn texts(words: &[RawWord]) -> Vec<&str> {
        words.iter().map(|w| w.text.as_str()).collect()
    }

    fn ocr(langs: &[&str], engine: Engine) -> Ocr {
        Ocr {
            languages: langs.iter().map(|s| s.to_string()).collect(),
            engine,
            ..Ocr::default()
        }
    }

    #[test]
    fn han_kana_and_hangul_are_cjk() {
        for c in ['日', 'の', 'テ', 'ｶ', '한', 'ㄱ', '々', '𠀋', 'ㄅ'] {
            assert!(is_cjk(c), "{c}");
        }
    }

    #[test]
    fn latin_digits_and_punctuation_are_not_cjk() {
        for c in [
            'a', 'Z', '7', 'ş', 'ğ', 'ı', 'İ', 'ç', 'ö', 'ü', 'я', ' ', '。', '、', '「', 'ー',
            '・', '！', 'Ａ', '１', '〒',
        ] {
            assert!(!is_cjk(c), "{c}");
        }
        assert!(has_cjk("Windows の設定"));
        assert!(!has_cjk("Şeker güzel ıslak İstanbul"));
        assert!(!has_cjk(""));
    }

    #[test]
    fn only_mixed_auto_lists_have_other_languages() {
        assert_eq!(
            other_languages(&ocr(&["eng", "tur", "jpn"], Engine::Auto)),
            ["eng", "tur"]
        );
        assert_eq!(
            other_languages(&ocr(&["kor", "tur", "chi_sim", "eng"], Engine::Auto)),
            ["tur", "eng"]
        );
        assert!(other_languages(&ocr(&["jpn", "jpn_vert", "kor"], Engine::Auto)).is_empty());
        assert!(other_languages(&ocr(&["tur", "eng"], Engine::Auto)).is_empty());
        assert!(other_languages(&ocr(&["eng", "jpn"], Engine::Paddle)).is_empty());
        assert!(other_languages(&ocr(&["eng", "jpn"], Engine::Tesseract)).is_empty());
    }

    #[test]
    fn second_pass_runs_only_for_lines_without_cjk() {
        assert!(wants_second_pass(&[]));
        assert!(wants_second_pass(&[word(1, 0.0, 0.0, "Seker")]));
        assert!(!wants_second_pass(&[
            word(1, 0.0, 0.0, "日"),
            word(1, 40.0, 0.0, "本"),
            word(2, 0.0, 40.0, "Windows"),
            word(2, 40.0, 40.0, "の"),
        ]));
        assert!(wants_second_pass(&[
            word(1, 0.0, 0.0, "日"),
            word(2, 0.0, 40.0, "Hello"),
        ]));
    }

    #[test]
    fn text_without_cjk_takes_the_second_reading() {
        let first = vec![word(1, 0.0, 0.0, "Seker"), word(2, 0.0, 40.0, "guzel")];
        let second = vec![word(1, 0.0, 0.0, "Şeker")];
        assert_eq!(merge(first, second.clone()), second);
    }

    #[test]
    fn an_empty_second_reading_keeps_the_first() {
        let first = vec![word(1, 0.0, 0.0, "Seker")];
        assert_eq!(merge(first.clone(), Vec::new()), first);
    }

    #[test]
    fn lines_are_picked_by_script() {
        let first = vec![
            word(1, 0.0, 0.0, "日"),
            word(1, 40.0, 0.0, "本"),
            word(1, 80.0, 0.0, "PDF"),
            word(2, 0.0, 40.0, "Seker"),
            word(3, 0.0, 80.0, "kept"),
        ];
        let second = vec![
            word(1, 10.0, 2.0, "HA"),
            word(1, 70.0, 2.0, "POF"),
            word(2, 2.0, 42.0, "Şeker"),
            word(4, 300.0, 200.0, "extra"),
        ];
        let out = merge(first, second);
        assert_eq!(texts(&out), ["日", "本", "PDF", "kept", "Şeker", "extra"]);
        assert!(out[..4].iter().all(|w| w.block == 1));
        assert!(out[4..].iter().all(|w| w.block == 3));
    }
}
