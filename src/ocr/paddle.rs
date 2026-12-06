use std::path::Path;

use anyhow::{Context, Result};
use image::RgbImage;
use image::imageops::{self, FilterType};
use rten::Model;
use rten_tensor::prelude::*;
use rten_tensor::{NdTensor, Tensor};

use super::models::{self, Script};

pub const DET_MAX_SIDE: u32 = 2000;
pub const DET_THRESHOLD: f32 = 0.3;
pub const BOX_THRESHOLD: f32 = 0.6;
pub const UNCLIP: f32 = 1.5;
pub const MIN_CONFIDENCE: f32 = 0.5;
pub const REC_HEIGHT: u32 = 48;
pub const VERTICAL: f32 = 1.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Glyph {
    pub text: String,
    pub step: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub glyphs: Vec<Glyph>,
    pub steps: usize,
    pub confidence: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub text: String,
}

// ---- tensors

fn planes(img: &RgbImage, mean: [f32; 3], std: [f32; 3]) -> Vec<f32> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let plane = w * h;
    let mut out = vec![0f32; 3 * plane];
    for (x, y, p) in img.enumerate_pixels() {
        let i = y as usize * w + x as usize;
        for c in 0..3 {
            out[c * plane + i] = (f32::from(p[2 - c]) / 255.0 - mean[c]) / std[c];
        }
    }
    out
}

fn infer(model: &Model, img: &RgbImage, mean: [f32; 3], std: [f32; 3]) -> Result<Tensor<f32>> {
    let shape = [1, 3, img.height() as usize, img.width() as usize];
    let input = NdTensor::from_data(shape, planes(img, mean, std));
    let out = model.run_one(input.view().into(), None)?;
    Ok(out.try_into()?)
}

// ---- detection

pub fn det_size(w: u32, h: u32) -> (u32, u32) {
    let long = w.max(h).max(1) as f32;
    let r = (DET_MAX_SIDE as f32 / long).min(1.0);
    let side = |v: u32| (((v as f32 * r) / 32.0).round() as u32).max(1) * 32;
    (side(w), side(h))
}

pub fn boxes(map: &[f32], mw: usize, mh: usize, w: u32, h: u32) -> Vec<Bounds> {
    let on = |i: usize| map[i] > DET_THRESHOLD;
    let mut seen = vec![false; mw * mh];
    let mut out = Vec::new();
    let mut stack = Vec::new();
    for start in 0..mw * mh {
        if seen[start] || !on(start) {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let (mut x0, mut y0, mut x1, mut y1) = (mw, mh, 0, 0);
        let (mut n, mut sum) = (0usize, 0f32);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % mw, i / mw);
            n += 1;
            sum += map[i];
            x0 = x0.min(x);
            x1 = x1.max(x);
            y0 = y0.min(y);
            y1 = y1.max(y);
            let mut visit = |j: usize| {
                if !seen[j] && on(j) {
                    seen[j] = true;
                    stack.push(j);
                }
            };
            if x > 0 {
                visit(i - 1);
            }
            if x + 1 < mw {
                visit(i + 1);
            }
            if y > 0 {
                visit(i - mw);
            }
            if y + 1 < mh {
                visit(i + mw);
            }
        }
        if n < 6 || sum / (n as f32) < BOX_THRESHOLD {
            continue;
        }
        let (bw, bh) = ((x1 - x0 + 1) as f32, (y1 - y0 + 1) as f32);
        let d = bw * bh * UNCLIP / (2.0 * (bw + bh));
        let (sx, sy) = (w as f32 / mw as f32, h as f32 / mh as f32);
        let left = ((x0 as f32 - d) * sx).max(0.0) as u32;
        let top = ((y0 as f32 - d) * sy).max(0.0) as u32;
        let right = (((x1 as f32 + 1.0 + d) * sx).ceil() as u32).min(w);
        let bottom = (((y1 as f32 + 1.0 + d) * sy).ceil() as u32).min(h);
        if right > left + 1 && bottom > top + 1 {
            out.push(Bounds {
                x: left,
                y: top,
                w: right - left,
                h: bottom - top,
            });
        }
    }
    out.sort_by_key(|b| (b.y + b.h / 2, b.x));
    out
}

fn detect(model: &Model, img: &RgbImage) -> Result<Vec<Bounds>> {
    let (nw, nh) = det_size(img.width(), img.height());
    let small = imageops::resize(img, nw, nh, FilterType::Triangle);
    let map = infer(model, &small, [0.485, 0.456, 0.406], [0.229, 0.224, 0.225])?;
    let shape = map.shape();
    let (mh, mw) = (shape[shape.len() - 2], shape[shape.len() - 1]);
    Ok(boxes(&map.to_vec(), mw, mh, img.width(), img.height()))
}

// ---- recognition

pub fn decode(probs: &[f32], steps: usize, classes: usize, dict: &[String]) -> Reading {
    let mut glyphs = Vec::new();
    let (mut last, mut sum) = (0usize, 0f32);
    for t in 0..steps {
        let row = &probs[t * classes..(t + 1) * classes];
        let (best, p) = row
            .iter()
            .enumerate()
            .fold((0, f32::MIN), |a, (i, &v)| if v > a.1 { (i, v) } else { a });
        if best != 0 && best != last {
            let text = dict.get(best - 1).map_or(" ", String::as_str);
            glyphs.push(Glyph {
                text: text.to_owned(),
                step: t,
            });
            sum += p;
        }
        last = best;
    }
    let confidence = if glyphs.is_empty() {
        0.0
    } else {
        sum / glyphs.len() as f32
    };
    Reading {
        glyphs,
        steps,
        confidence,
    }
}

fn recognize(model: &Model, dict: &[String], crop: &RgbImage) -> Result<Reading> {
    let nw = ((crop.width() * REC_HEIGHT).div_ceil(crop.height().max(1))).max(8);
    let small = imageops::resize(crop, nw, REC_HEIGHT, FilterType::Triangle);
    let probs = infer(model, &small, [0.5; 3], [0.5; 3])?;
    let shape = probs.shape();
    let (steps, classes) = (shape[1], shape[2]);
    Ok(decode(&probs.to_vec(), steps, classes, dict))
}

// ---- words

pub fn is_tight(c: char) -> bool {
    matches!(c as u32,
        0x2E80..=0x2FDF
        | 0x3000..=0x30FF
        | 0x3190..=0x31FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFFEF
        | 0x20000..=0x3134F)
}

pub fn tokens(reading: &Reading, b: Bounds, vertical: bool) -> Vec<Token> {
    if reading.glyphs.is_empty() {
        return Vec::new();
    }
    if vertical {
        let text: String = reading.glyphs.iter().map(|g| g.text.as_str()).collect();
        let text = text.trim().to_owned();
        return (!text.is_empty())
            .then(|| Token {
                x: f64::from(b.x),
                y: f64::from(b.y),
                w: f64::from(b.w),
                h: f64::from(b.h),
                text,
            })
            .into_iter()
            .collect();
    }
    let steps = reading.steps.max(1) as f64;
    let at = |s: f64| f64::from(b.x) + s / steps * f64::from(b.w);
    let n = reading.glyphs.len();
    let edge = |i: usize| -> (f64, f64) {
        let s = reading.glyphs[i].step as f64;
        let lo = if i == 0 {
            (s - 1.0).max(0.0)
        } else {
            (reading.glyphs[i - 1].step as f64 + s) / 2.0 + 0.5
        };
        let hi = if i + 1 == n {
            (s + 2.0).min(steps)
        } else {
            (s + reading.glyphs[i + 1].step as f64) / 2.0 + 0.5
        };
        (at(lo), at(hi))
    };
    let mut out: Vec<Token> = Vec::new();
    let mut open = false;
    for (i, g) in reading.glyphs.iter().enumerate() {
        let Some(c) = g.text.chars().next() else {
            continue;
        };
        if g.text.trim().is_empty() {
            open = false;
            continue;
        }
        let (lo, hi) = edge(i);
        let tight = is_tight(c);
        match out.last_mut() {
            Some(t) if open && !tight => {
                t.text.push_str(&g.text);
                t.w = hi - t.x;
            }
            _ => out.push(Token {
                x: lo,
                y: f64::from(b.y),
                w: hi - lo,
                h: f64::from(b.h),
                text: g.text.clone(),
            }),
        }
        open = !tight;
    }
    out
}

pub fn tsv(lines: &[(Bounds, Reading, bool)]) -> String {
    let mut out = String::from(
        "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n",
    );
    for (i, (b, reading, vertical)) in lines.iter().enumerate() {
        if reading.confidence < MIN_CONFIDENCE {
            continue;
        }
        let conf = reading.confidence * 100.0;
        for (j, t) in tokens(reading, *b, *vertical).iter().enumerate() {
            out.push_str(&format!(
                "5\t1\t1\t{}\t1\t{}\t{:.0}\t{:.0}\t{:.0}\t{:.0}\t{conf:.1}\t{}\n",
                i + 1,
                j + 1,
                t.x,
                t.y,
                t.w.max(1.0),
                t.h,
                t.text.replace(['\t', '\n'], " ")
            ));
        }
    }
    out
}

// ---- worker

pub fn run(dir: &Path, script: Script, image: &Path) -> Result<String> {
    let load = |name: &str| {
        let path = dir.join(name);
        Model::load_file(&path).with_context(|| format!("cannot load {}", path.display()))
    };
    let det = load(models::DET)?;
    let rec = load(script.rec())?;
    let dict_path = dir.join(script.dict());
    let mut dict: Vec<String> = std::fs::read_to_string(&dict_path)
        .with_context(|| format!("cannot read {}", dict_path.display()))?
        .lines()
        .map(String::from)
        .collect();
    dict.push(" ".into());
    let img = image::open(image)
        .with_context(|| format!("cannot read {}", image.display()))?
        .to_rgb8();
    let mut lines = Vec::new();
    for b in detect(&det, &img)? {
        let mut crop = imageops::crop_imm(&img, b.x, b.y, b.w, b.h).to_image();
        let vertical = b.h as f32 >= b.w as f32 * VERTICAL;
        if vertical {
            crop = imageops::rotate270(&crop);
        }
        lines.push((b, recognize(&rec, &dict, &crop)?, vertical));
    }
    Ok(tsv(&lines))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(chars: &[(&str, usize)], steps: usize) -> Reading {
        Reading {
            glyphs: chars
                .iter()
                .map(|(t, s)| Glyph {
                    text: (*t).into(),
                    step: *s,
                })
                .collect(),
            steps,
            confidence: 0.99,
        }
    }

    const LINE: Bounds = Bounds {
        x: 100,
        y: 50,
        w: 200,
        h: 20,
    };

    #[test]
    fn detection_sizes_are_multiples_of_32() {
        assert_eq!(det_size(1920, 1080), (1920, 1088));
        assert_eq!(det_size(3840, 1440), (1984, 736));
        assert_eq!(det_size(400, 40), (416, 32));
        assert_eq!(det_size(10, 10), (32, 32));
    }

    #[test]
    fn ctc_collapses_repeats_and_blanks() {
        let dict: Vec<String> = ["a", "b"].iter().map(|s| s.to_string()).collect();
        let p = |c: usize| {
            let mut row = [0.0f32; 3];
            row[c] = 0.9;
            row
        };
        let probs: Vec<f32> = [p(1), p(1), p(0), p(1), p(2), p(0)].concat();
        let r = decode(&probs, 6, 3, &dict);
        let text: Vec<&str> = r.glyphs.iter().map(|g| g.text.as_str()).collect();
        assert_eq!(text, ["a", "a", "b"]);
        assert_eq!(r.glyphs[2].step, 4);
        assert!((r.confidence - 0.9).abs() < 1e-6);
    }

    #[test]
    fn cjk_glyphs_become_single_words() {
        let r = reading(&[("日", 2), ("本", 6), ("語", 10)], 20);
        let t = tokens(&r, LINE, false);
        let text: Vec<&str> = t.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(text, ["日", "本", "語"]);
        assert!(t[0].x < t[1].x && t[1].x < t[2].x);
        assert!(t[2].x + t[2].w <= 300.0);
    }

    #[test]
    fn spaces_split_latin_and_hangul_words() {
        let r = reading(
            &[
                ("한", 1),
                ("국", 3),
                (" ", 5),
                ("a", 7),
                ("b", 8),
                ("年", 10),
            ],
            20,
        );
        let text: Vec<String> = tokens(&r, LINE, false)
            .into_iter()
            .map(|t| t.text)
            .collect();
        assert_eq!(text, ["한국", "ab", "年"]);
    }

    #[test]
    fn vertical_lines_stay_whole() {
        let r = reading(&[("縦", 1), ("書", 3)], 10);
        let b = Bounds {
            x: 5,
            y: 5,
            w: 20,
            h: 80,
        };
        let t = tokens(&r, b, true);
        assert_eq!(t.len(), 1);
        assert_eq!((t[0].text.as_str(), t[0].h), ("縦書", 80.0));
    }

    #[test]
    fn components_become_padded_boxes() {
        let (mw, mh) = (40, 20);
        let mut map = vec![0.0f32; mw * mh];
        for y in 5..9 {
            for x in 4..30 {
                map[y * mw + x] = 0.9;
            }
        }
        map[15 * mw + 2] = 0.9;
        let b = boxes(&map, mw, mh, 80, 40);
        assert_eq!(b.len(), 1);
        assert!(b[0].x < 8 && b[0].x + b[0].w > 60);
        assert!(b[0].y < 10 && b[0].y + b[0].h > 18);
    }

    #[test]
    fn low_confidence_lines_are_dropped() {
        let mut r = reading(&[("a", 1)], 4);
        r.confidence = 0.2;
        let out = tsv(&[(LINE, r, false)]);
        assert_eq!(out.lines().count(), 1);
    }

    #[test]
    fn tsv_matches_the_tesseract_layout() {
        let out = tsv(&[(LINE, reading(&[("日", 2), ("本", 6)], 20), false)]);
        let words = super::super::model::parse_tsv(&out, 1.0);
        assert_eq!(words.len(), 2);
        assert_eq!((words[0].par, words[0].text.as_str()), (1, "日"));
    }
}
