use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub text: String,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub block: i64,
    pub par: i64,
    pub row: usize,
    pub tab: bool,
    pub first: usize,
    pub last: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Doc {
    pub lines: Vec<Line>,
    pub words: Vec<Word>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawWord {
    pub block: i64,
    pub par: i64,
    pub line: i64,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub text: String,
}

pub const COLUMN_GAP: f64 = 2.5;

// ---- tesseract tsv

pub fn parse_tsv(tsv: &str, scale: f64) -> Vec<RawWord> {
    let s = if scale > 0.0 { scale } else { 1.0 };
    tsv.lines()
        .filter_map(|row| {
            let cols: Vec<&str> = row.split('\t').collect();
            if cols.len() < 12 || cols[0] != "5" {
                return None;
            }
            let int = |i: usize| cols[i].trim().parse::<i64>().ok();
            let num = |i: usize| cols[i].trim().parse::<f64>().ok().map(|v| v / s);
            let text = cols[11..].join("\t").trim().to_owned();
            if text.is_empty() {
                return None;
            }
            Some(RawWord {
                block: int(2)?,
                par: int(3)?,
                line: int(4)?,
                x: num(6)?,
                y: num(7)?,
                w: num(8)?,
                h: num(9)?,
                text,
            })
        })
        .collect()
}

fn median_height(words: &[RawWord]) -> f64 {
    let mut hs: Vec<f64> = words.iter().map(|w| w.h).collect();
    hs.sort_by(f64::total_cmp);
    hs.get(hs.len() / 2).copied().unwrap_or(0.0)
}

fn split_columns(words: Vec<RawWord>) -> Vec<Vec<RawWord>> {
    let gap = median_height(&words) * COLUMN_GAP;
    let mut out: Vec<Vec<RawWord>> = Vec::new();
    for w in words {
        match out.last_mut() {
            Some(seg) if seg.last().is_some_and(|p| w.x - (p.x + p.w) <= gap) => seg.push(w),
            _ => out.push(vec![w]),
        }
    }
    out
}

struct Segment {
    words: Vec<RawWord>,
    x: f64,
    y: f64,
    r: f64,
    b: f64,
    block: i64,
    par: i64,
}

impl Segment {
    fn new(words: Vec<RawWord>) -> Option<Segment> {
        let head = words.first()?;
        let (block, par) = (head.block, head.par);
        let x = words.iter().map(|w| w.x).fold(f64::INFINITY, f64::min);
        let y = words.iter().map(|w| w.y).fold(f64::INFINITY, f64::min);
        let r = words
            .iter()
            .map(|w| w.x + w.w)
            .fold(f64::NEG_INFINITY, f64::max);
        let b = words
            .iter()
            .map(|w| w.y + w.h)
            .fold(f64::NEG_INFINITY, f64::max);
        Some(Segment {
            words,
            x,
            y,
            r,
            b,
            block,
            par,
        })
    }
}

pub const ROW_OVERLAP: f64 = 0.5;
pub const TALL_SEGMENT: f64 = 2.0;

struct Row {
    top: f64,
    bottom: f64,
    open: bool,
    members: Vec<Segment>,
}

fn visual_rows(mut segs: Vec<Segment>, median: f64) -> Vec<Vec<Segment>> {
    segs.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    let mut rows: Vec<Row> = Vec::new();
    for s in segs {
        let h = s.b - s.y;
        let open = median <= 0.0 || h <= median * TALL_SEGMENT;
        let need = ROW_OVERLAP * median.min(h);
        let row = rows
            .iter_mut()
            .rev()
            .filter(|r| open && r.open)
            .find(|r| s.b.min(r.bottom) - s.y.max(r.top) > need);
        match row {
            Some(r) => {
                r.top = r.top.min(s.y);
                r.bottom = r.bottom.max(s.b);
                r.members.push(s);
            }
            None => rows.push(Row {
                top: s.y,
                bottom: s.b,
                open,
                members: vec![s],
            }),
        }
    }
    rows.sort_by(|a, b| a.top.total_cmp(&b.top));
    rows.into_iter()
        .map(|mut r| {
            r.members.sort_by(|a, b| a.x.total_cmp(&b.x));
            r.members
        })
        .collect()
}

pub fn group_lines(words: Vec<RawWord>) -> Doc {
    let median = median_height(&words);
    let gap = median * COLUMN_GAP;
    let mut groups: BTreeMap<(i64, i64, i64), Vec<RawWord>> = BTreeMap::new();
    for w in words {
        groups.entry((w.block, w.par, w.line)).or_default().push(w);
    }
    let segs = groups
        .into_values()
        .flat_map(split_columns)
        .filter_map(Segment::new)
        .collect();
    let mut doc = Doc::default();
    for (row, members) in visual_rows(segs, median).into_iter().enumerate() {
        let mut right: Option<f64> = None;
        for seg in members {
            let index = doc.lines.len();
            let first = doc.words.len();
            let tab = right.is_some_and(|r| seg.x - r > gap);
            right = Some(right.map_or(seg.r, |r| r.max(seg.r)));
            doc.lines.push(Line {
                x: seg.x,
                y: seg.y,
                w: seg.r - seg.x,
                h: seg.b - seg.y,
                block: seg.block,
                par: seg.par,
                row,
                tab,
                first,
                last: first + seg.words.len() - 1,
            });
            doc.words.extend(seg.words.into_iter().map(|w| Word {
                x: w.x,
                y: w.y,
                w: w.w,
                h: w.h,
                text: w.text,
                line: index,
            }));
        }
    }
    doc
}

// ---- selection

impl Doc {
    pub fn from_tsv(tsv: &str, scale: f64) -> Doc {
        group_lines(parse_tsv(tsv, scale))
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    pub fn hit(&self, px: f64, py: f64) -> Option<usize> {
        let gap = |lo: f64, len: f64, p: f64| 0f64.max(lo - p).max(p - lo - len);
        let line = self
            .lines
            .iter()
            .map(|l| (gap(l.y, l.h, py) * 3.0 + gap(l.x, l.w, px), l))
            .min_by(|a, b| a.0.total_cmp(&b.0))?
            .1;
        (line.first..=line.last)
            .map(|i| (gap(self.words[i].x, self.words[i].w, px), i))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, i)| i)
    }

    pub fn line_span(&self, word: usize) -> Option<(usize, usize)> {
        let l = self.lines.get(self.words.get(word)?.line)?;
        Some((l.first, l.last))
    }

    pub fn unit(&self, word: usize, clicks: u32) -> Option<(usize, usize)> {
        if clicks == 3 {
            self.line_span(word)
        } else {
            self.words.get(word).map(|_| (word, word))
        }
    }

    pub fn text_of(&self, a: usize, b: usize) -> String {
        let mut out = String::new();
        let Some(end) = b.checked_add(1).map(|e| e.min(self.words.len())) else {
            return out;
        };
        for i in a..end {
            let w = &self.words[i];
            if i > a {
                let prev = self.words[i - 1].line;
                let tight = super::paddle::is_tight;
                let glued = self.words[i - 1]
                    .text
                    .chars()
                    .next_back()
                    .is_some_and(tight)
                    || w.text.chars().next().is_some_and(tight);
                if prev == w.line && glued {
                    out.push_str(&w.text);
                    continue;
                }
                out.push(match (&self.lines[prev], &self.lines[w.line]) {
                    _ if prev == w.line => ' ',
                    (p, l) if p.row != l.row => '\n',
                    (_, l) if l.tab => '\t',
                    _ => ' ',
                });
            }
            out.push_str(&w.text);
        }
        out
    }

    pub fn all_text(&self) -> String {
        match self.words.len() {
            0 => String::new(),
            n => self.text_of(0, n - 1),
        }
    }
}

pub fn extend(anchor: (usize, usize), unit: (usize, usize)) -> (usize, usize) {
    (anchor.0.min(unit.0), anchor.1.max(unit.1))
}

pub fn click_cycle(clicks: i32) -> u32 {
    (clicks.max(1) as u32 - 1) % 3 + 1
}

pub fn stats(text: &str) -> (usize, usize) {
    (text.split('\n').count(), text.chars().count())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext";

    #[allow(clippy::too_many_arguments)]
    fn row(b: i64, p: i64, l: i64, x: i64, y: i64, w: i64, h: i64, t: &str) -> String {
        format!("5\t1\t{b}\t{p}\t{l}\t1\t{x}\t{y}\t{w}\t{h}\t95.0\t{t}")
    }

    fn tsv(rows: &[String]) -> String {
        let mut s = String::from(HEAD);
        s.push_str("\n1\t1\t0\t0\t0\t0\t0\t0\t500\t300\t-1\t\n");
        for r in rows {
            s.push_str(r);
            s.push('\n');
        }
        s
    }

    #[test]
    fn cjk_words_join_without_spaces() {
        let t = tsv(&[
            row(1, 1, 1, 10, 10, 20, 20, "日"),
            row(1, 1, 1, 32, 10, 20, 20, "本"),
            row(1, 1, 1, 54, 10, 40, 20, "2026"),
            row(1, 1, 1, 96, 10, 20, 20, "年"),
            row(1, 1, 2, 10, 40, 40, 20, "한국어"),
            row(1, 1, 2, 54, 40, 40, 20, "문자"),
        ]);
        assert_eq!(Doc::from_tsv(&t, 1.0).all_text(), "日本2026年\n한국어 문자");
    }

    #[test]
    fn parses_words_and_scales() {
        let t = tsv(&[
            row(1, 1, 1, 30, 60, 90, 30, "Hello"),
            row(1, 1, 1, 150, 60, 60, 30, "  "),
            "4\t1\t1\t1\t1\t0\t30\t60\t300\t30\t-1\t".into(),
            row(1, 1, 1, 150, 60, 120, 30, " world "),
        ]);
        let ws = parse_tsv(&t, 3.0);
        assert_eq!(ws.len(), 2);
        assert_eq!(ws[0].text, "Hello");
        assert_eq!(ws[0].x, 10.0);
        assert_eq!(ws[0].h, 10.0);
        assert_eq!(ws[1].text, "world");
        assert_eq!(ws[1].w, 40.0);
    }

    #[test]
    fn keeps_tabs_inside_text_and_skips_short_rows() {
        let t = format!(
            "{}\n5\t1\t1\t1\t1\t1\t0\t0\t5\n",
            row(1, 1, 1, 0, 0, 10, 10, "a\tb")
        );
        let ws = parse_tsv(&t, 1.0);
        assert_eq!(ws.len(), 1);
        assert_eq!(ws[0].text, "a\tb");
    }

    #[test]
    fn groups_in_reading_order() {
        let t = tsv(&[
            row(2, 1, 1, 0, 100, 40, 10, "second"),
            row(1, 1, 2, 0, 20, 40, 10, "b"),
            row(1, 1, 1, 0, 0, 40, 10, "a1"),
            row(1, 1, 1, 50, 0, 40, 10, "a2"),
        ]);
        let d = Doc::from_tsv(&t, 1.0);
        assert_eq!(d.lines.len(), 3);
        assert_eq!(d.all_text(), "a1 a2\nb\nsecond");
        assert_eq!(d.lines[0].first, 0);
        assert_eq!(d.lines[0].last, 1);
        assert_eq!(d.lines[0].w, 90.0);
        assert_eq!(d.words[3].line, 2);
        assert_eq!(d.lines[2].block, 2);
    }

    #[test]
    fn splits_columns_on_wide_gaps() {
        let t = tsv(&[
            row(1, 1, 1, 0, 0, 40, 10, "left"),
            row(1, 1, 1, 45, 0, 40, 10, "col"),
            row(1, 1, 1, 110, 0, 40, 12, "near"),
            row(1, 1, 1, 300, 0, 40, 10, "right"),
        ]);
        let d = Doc::from_tsv(&t, 1.0);
        assert_eq!(d.lines.len(), 2);
        assert_eq!(d.all_text(), "left col near\tright");
        assert_eq!(d.lines[1].x, 300.0);
        assert_eq!(d.lines[1].first, 3);
    }

    #[test]
    fn merges_column_blocks_into_visual_rows() {
        let t = tsv(&[
            row(1, 1, 1, 0, 0, 40, 10, "Entry"),
            row(1, 1, 2, 0, 20, 40, 10, "Entry"),
            row(2, 1, 1, 45, 1, 30, 10, "150:"),
            row(2, 1, 2, 45, 21, 30, 10, "151:"),
            row(3, 1, 1, 200, 0, 40, 10, "light"),
            row(3, 1, 2, 200, 19, 40, 10, "dark"),
        ]);
        let d = Doc::from_tsv(&t, 1.0);
        assert_eq!(d.all_text(), "Entry 150:\tlight\nEntry 151:\tdark");
        assert_eq!(d.lines.len(), 6);
        assert_eq!(d.lines[2].row, 0);
        assert_eq!(d.lines[3].row, 1);
        assert_eq!(d.text_of(1, 3), "150:\tlight\nEntry");
        assert_eq!(stats(&d.all_text()).0, 2);
    }

    #[test]
    fn tall_noise_does_not_swallow_rows() {
        let t = tsv(&[
            row(1, 1, 1, 0, 0, 40, 10, "a"),
            row(1, 1, 2, 0, 20, 40, 10, "b"),
            row(2, 1, 1, 100, 0, 40, 10, "c"),
            row(2, 1, 2, 100, 20, 40, 10, "d"),
            row(3, 1, 1, 60, 2, 7, 30, "noise"),
        ]);
        let d = Doc::from_tsv(&t, 1.0);
        assert_eq!(d.all_text(), "a\tc\nnoise\nb\td");
    }
    #[test]
    fn median_uses_upper_middle() {
        let ws = parse_tsv(
            &tsv(&[
                row(1, 1, 1, 0, 0, 10, 4, "a"),
                row(1, 1, 1, 0, 0, 10, 20, "b"),
            ]),
            1.0,
        );
        assert_eq!(median_height(&ws), 20.0);
    }

    #[test]
    fn hit_prefers_vertical_match() {
        let d = Doc::from_tsv(
            &tsv(&[
                row(1, 1, 1, 0, 0, 40, 10, "a"),
                row(1, 1, 1, 50, 0, 40, 10, "b"),
                row(1, 1, 2, 0, 20, 40, 10, "c"),
            ]),
            1.0,
        );
        assert_eq!(d.hit(70.0, 5.0), Some(1));
        assert_eq!(d.hit(60.0, 25.0), Some(2));
        assert_eq!(d.hit(-10.0, -10.0), Some(0));
        assert_eq!(d.hit(44.0, 4.0), Some(0));
        assert_eq!(Doc::default().hit(0.0, 0.0), None);
    }

    #[test]
    fn selection_units_and_text() {
        let d = Doc::from_tsv(
            &tsv(&[
                row(1, 1, 1, 0, 0, 40, 10, "one"),
                row(1, 1, 1, 50, 0, 40, 10, "two"),
                row(1, 1, 2, 0, 20, 40, 10, "three"),
            ]),
            1.0,
        );
        assert_eq!(d.unit(1, 1), Some((1, 1)));
        assert_eq!(d.unit(1, 3), Some((0, 1)));
        assert_eq!(d.unit(9, 1), None);
        assert_eq!(d.text_of(1, 2), "two\nthree");
        assert_eq!(d.text_of(0, 99), "one two\nthree");
        assert_eq!(extend((2, 2), (0, 1)), (0, 2));
        assert_eq!(stats("two\nthree"), (2, 9));
    }

    #[test]
    fn click_counts_cycle() {
        assert_eq!(click_cycle(1), 1);
        assert_eq!(click_cycle(3), 3);
        assert_eq!(click_cycle(4), 1);
        assert_eq!(click_cycle(0), 1);
    }
}
