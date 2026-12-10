use std::fmt;

use toml::Spanned;
use toml::de::{DeString, DeTable, DeValue};

use super::settings::{self, Kind, Setting, THEME, THEME_VARIANTS};
use super::{Config, Delay, Folder, Ocr, dir_ok, folder_note, language_ok, name_note, option_ok};
use crate::theme::{self, Slot, Theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Warning,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topic {
    Syntax,
    Type,
    Unknown,
    Range,
    Rejected,
    Theme,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub line: usize,
    pub column: usize,
    pub severity: Severity,
    pub topic: Topic,
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

pub fn has_errors(found: &[Diagnostic]) -> bool {
    found.iter().any(|d| d.severity == Severity::Error)
}

pub fn position(text: &str, offset: usize) -> (usize, usize) {
    let mut end = offset.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let before = &text[..end];
    let line = before.matches('\n').count() + 1;
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    (line, before[start..].chars().count() + 1)
}

// ---- suggestions

fn fold(word: &str) -> Vec<char> {
    word.chars()
        .filter(|c| !matches!(c, '_' | '-'))
        .flat_map(char::to_lowercase)
        .collect()
}

fn distance(a: &[char], b: &[char]) -> usize {
    let mut rows = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in rows.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in rows[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (rows[i - 1][j] + 1)
                .min(rows[i][j - 1] + 1)
                .min(rows[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(rows[i - 2][j - 2] + 1);
            }
            rows[i][j] = best;
        }
    }
    rows[a.len()][b.len()]
}

pub fn suggest<'a>(word: &str, candidates: &[&'a str]) -> Option<&'a str> {
    let folded = fold(word);
    let limit = match folded.len() {
        0..=2 => 0,
        3..=4 => 1,
        5..=8 => 2,
        _ => 3,
    };
    candidates
        .iter()
        .map(|c| (distance(&folded, &fold(c)), *c))
        .filter(|(d, _)| *d <= limit)
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c)
}

// ---- wording

fn shown(value: &DeValue<'_>) -> String {
    match value {
        DeValue::String(s) => format!("{:?}", s.as_ref()),
        DeValue::Integer(i) => i.to_string(),
        DeValue::Float(f) => f.as_str().to_owned(),
        DeValue::Boolean(b) => b.to_string(),
        DeValue::Datetime(d) => d.to_string(),
        DeValue::Array(_) => "a list".to_owned(),
        DeValue::Table(_) => "a table".to_owned(),
    }
}

fn choices(list: &[&str]) -> String {
    let quoted: Vec<String> = list.iter().map(|c| format!("\"{c}\"")).collect();
    match quoted.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        _ => quoted.join(""),
    }
}

pub fn expects(kind: Kind) -> String {
    match kind {
        Kind::Bool => "true or false".to_owned(),
        Kind::Int { .. } => "a whole number".to_owned(),
        Kind::Ints { .. } => "a list of whole numbers like [0, 3, 10]".to_owned(),
        Kind::Enum(list) => choices(list),
        Kind::Folder | Kind::Name | Kind::Dir => "a string in quotes".to_owned(),
        Kind::List => "a list like [\"eng\", \"tur\"]".to_owned(),
        Kind::Map => "a table of name = \"value\" lines".to_owned(),
    }
}

fn hint(found: Option<&str>, prefix: &str, brackets: bool) -> String {
    match (found, brackets) {
        (Some(name), true) => format!(" (did you mean [{prefix}{name}]?)"),
        (Some(name), false) => format!(" (did you mean {prefix}{name}?)"),
        (None, _) => String::new(),
    }
}

// ---- walking the file

type Key<'i> = Spanned<DeString<'i>>;
type Value<'i> = Spanned<DeValue<'i>>;

struct Checker<'t> {
    text: &'t str,
    plain: toml::Table,
    out: Vec<Diagnostic>,
}

impl Checker<'_> {
    fn push(&mut self, offset: usize, severity: Severity, topic: Topic, message: String) {
        let (line, column) = position(self.text, offset);
        self.out.push(Diagnostic {
            line,
            column,
            severity,
            topic,
            message,
        });
    }

    fn error(&mut self, offset: usize, message: String) {
        self.push(offset, Severity::Error, Topic::Type, message);
    }

    fn warn(&mut self, offset: usize, topic: Topic, message: String) {
        self.push(offset, Severity::Warning, topic, message);
    }

    fn unknown(&mut self, key: &Key<'_>, value: &Value<'_>, prefix: &str, known: &[&str]) {
        let name = key.get_ref().as_ref();
        let table = matches!(value.get_ref(), DeValue::Table(_));
        let near = hint(suggest(name, known), prefix, table);
        let mut message = if table {
            format!("unknown section [{prefix}{name}]{near}")
        } else {
            format!("unknown key {prefix}{name}{near}")
        };
        if !prefix.is_empty() && !table && settings::names_in("").contains(&name) {
            message.push_str(&format!(
                "; {name} belongs at the top of the file, above the first [section]"
            ));
        }
        self.warn(key.span().start, Topic::Unknown, message);
    }

    fn root(&mut self, table: &DeTable<'_>) {
        let sections = settings::sections();
        for (key, value) in table {
            let name = key.get_ref().as_ref();
            if name == THEME {
                self.theme(key, value);
            } else if sections.contains(&name) {
                match value.get_ref() {
                    DeValue::Table(inner) => self.section(name, inner),
                    other => self.error(
                        key.span().start,
                        format!(
                            "{name} must be a table, written as [{name}], found {}",
                            shown(other)
                        ),
                    ),
                }
            } else if let Some(setting) = settings::find(name) {
                self.value(setting, key, value);
            } else {
                self.unknown(key, value, "", &settings::top_level());
            }
        }
    }

    fn section(&mut self, section: &str, table: &DeTable<'_>) {
        let known = settings::names_in(section);
        for (key, value) in table {
            let path = format!("{section}.{}", key.get_ref());
            match settings::find(&path) {
                Some(setting) => self.value(setting, key, value),
                None => self.unknown(key, value, &format!("{section}."), &known),
            }
        }
    }

    fn value(&mut self, setting: &Setting, key: &Key<'_>, value: &Value<'_>) {
        let at = key.span().start;
        let name = setting.key;
        match (setting.kind, value.get_ref()) {
            (Kind::Bool, DeValue::Boolean(_)) => {}
            (Kind::Int { range }, DeValue::Integer(i)) => {
                let (lo, hi) = range;
                let number = i128::from_str_radix(i.as_str(), i.radix())
                    .ok()
                    .and_then(|n| u32::try_from(n).ok());
                let default = Ocr::default().psm;
                match number {
                    None => self.error(
                        at,
                        format!(
                            "{name} must be a whole number from {lo} to {hi}, found {}",
                            shown(value.get_ref())
                        ),
                    ),
                    Some(n) if n < lo || n > hi => self.warn(
                        at,
                        Topic::Range,
                        format!(
                            "{name} = {n} is out of range {}; {} will be used",
                            settings::range_text(range),
                            n.clamp(lo, hi)
                        ),
                    ),
                    Some(2) if name == "ocr.psm" => self.warn(
                        at,
                        Topic::Rejected,
                        format!("{name} = 2 is not supported; {default} will be used"),
                    ),
                    Some(_) => {}
                }
            }
            (Kind::Enum(list), DeValue::String(s)) => {
                if !list.contains(&s.as_ref()) {
                    self.error(
                        at,
                        format!(
                            "{name} must be {}, found {}",
                            choices(list),
                            shown(value.get_ref())
                        ),
                    );
                }
            }
            (Kind::Folder, DeValue::String(s)) => {
                if let Err(why) = Folder::parse(s) {
                    self.warn(at, Topic::Rejected, folder_note(setting.name(), s, why));
                }
            }
            (Kind::Name, DeValue::String(s)) => {
                if let Err(why) = crate::files::check_name(s) {
                    self.warn(at, Topic::Rejected, name_note(s, why));
                }
            }
            (Kind::Dir, DeValue::String(s)) => {
                if !dir_ok(s) {
                    self.warn(
                        at,
                        Topic::Rejected,
                        format!(
                            "ignoring {name} = {:?}: it is not an absolute or ~/ path; using the default",
                            s.as_ref()
                        ),
                    );
                }
            }
            (Kind::Ints { range, most }, DeValue::Array(items)) => {
                let (lo, hi) = range;
                let mut kept: Vec<u32> = Vec::new();
                for item in items {
                    let spot = item.span().start;
                    let DeValue::Integer(i) = item.get_ref() else {
                        self.error(
                            spot,
                            format!(
                                "{name} must be a list of whole numbers, found {} in it",
                                shown(item.get_ref())
                            ),
                        );
                        continue;
                    };
                    let Some(n) = i128::from_str_radix(i.as_str(), i.radix())
                        .ok()
                        .and_then(|n| u32::try_from(n).ok())
                    else {
                        self.error(
                            spot,
                            format!("{name} must hold whole numbers from {lo} to {hi}, found {i}"),
                        );
                        continue;
                    };
                    let used = n.clamp(lo, hi);
                    if used != n {
                        self.warn(
                            spot,
                            Topic::Range,
                            format!(
                                "{n} in {name} is out of range {}; {used} will be used",
                                settings::range_text(range)
                            ),
                        );
                    }
                    if kept.contains(&used) {
                        self.warn(
                            spot,
                            Topic::Rejected,
                            format!("ignoring {used} in {name}: it is already in the list"),
                        );
                    } else if kept.len() == most {
                        self.warn(
                            spot,
                            Topic::Rejected,
                            format!("ignoring {used} in {name}: it holds at most {most} values"),
                        );
                    } else {
                        kept.push(used);
                    }
                }
                if items.is_empty() {
                    let default = toml::Value::try_from(Delay::default().choices)
                        .map(|v| v.to_string())
                        .unwrap_or_default();
                    self.warn(
                        at,
                        Topic::Rejected,
                        format!("{name} is empty; {default} will be used"),
                    );
                }
            }
            (Kind::List, DeValue::Array(items)) => {
                let mut usable = 0;
                for item in items {
                    match item.get_ref() {
                        DeValue::String(code) if language_ok(code) => usable += 1,
                        DeValue::String(code) => self.warn(
                            item.span().start,
                            Topic::Rejected,
                            format!(
                                "ignoring {:?} in {name}: a language code has only letters, digits, \"_\" and \"-\"",
                                code.as_ref()
                            ),
                        ),
                        other => self.error(
                            item.span().start,
                            format!("{name} must be a list of strings, found {} in it", shown(other)),
                        ),
                    }
                }
                if usable == 0 {
                    let default = toml::Value::from(Ocr::default().languages);
                    self.warn(
                        at,
                        Topic::Rejected,
                        format!("{name} has no usable language; {default} will be used"),
                    );
                }
            }
            (Kind::Map, DeValue::Table(entries)) => {
                for (entry, item) in entries {
                    let label = format!("{name}.{}", entry.get_ref());
                    match item.get_ref() {
                        DeValue::String(s) if option_ok(entry.get_ref(), s) => {}
                        DeValue::String(_) => self.warn(
                            entry.span().start,
                            Topic::Rejected,
                            format!(
                                "ignoring {label}: a name has only letters, digits and \"_\", and a value has no control characters"
                            ),
                        ),
                        other => self.error(
                            entry.span().start,
                            format!("{label} must be a string in quotes, found {}", shown(other)),
                        ),
                    }
                }
            }
            (kind, other) => self.error(
                at,
                format!("{name} must be {}, found {}", expects(kind), shown(other)),
            ),
        }
    }

    fn theme(&mut self, key: &Key<'_>, value: &Value<'_>) {
        let DeValue::Table(table) = value.get_ref() else {
            self.error(
                key.span().start,
                format!(
                    "{THEME} must be a table, written as [{THEME}], found {}",
                    shown(value.get_ref())
                ),
            );
            return;
        };
        let mut known = theme::common_keys();
        known.extend(THEME_VARIANTS);
        for (key, value) in table {
            let name = key.get_ref().as_ref();
            let at = key.span().start;
            if THEME_VARIANTS.contains(&name) {
                match value.get_ref() {
                    DeValue::Table(inner) => self.variant(name, inner),
                    other => self.error(
                        at,
                        format!(
                            "{THEME}.{name} must be a table, written as [{THEME}.{name}], found {}",
                            shown(other)
                        ),
                    ),
                }
                continue;
            }
            let Some(slot) = Slot::of(name) else {
                let table = matches!(value.get_ref(), DeValue::Table(_));
                let near = hint(suggest(name, &known), "theme.", table);
                let message = if table {
                    format!("unknown section [{THEME}.{name}]{near}")
                } else {
                    format!("unknown key {THEME}.{name}{near}")
                };
                self.warn(at, Topic::Theme, message);
                continue;
            };
            let usable = self
                .plain
                .get(THEME)
                .and_then(|t| t.get(name))
                .is_none_or(|v| Theme::accepts(name, v));
            if !usable {
                let what = match value.get_ref() {
                    DeValue::Array(_) | DeValue::Table(_) => format!("{THEME}.{name}"),
                    other => format!("{THEME}.{name} = {}", shown(other)),
                };
                self.warn(
                    at,
                    Topic::Theme,
                    format!("ignoring {what}: expected {}", slot.expects(name)),
                );
            }
        }
    }

    fn variant(&mut self, variant: &str, table: &DeTable<'_>) {
        let colours: Vec<&str> = theme::colours().collect();
        for (key, value) in table {
            let name = key.get_ref().as_ref();
            let at = key.span().start;
            let label = format!("{THEME}.{variant}.{name}");
            let DeValue::String(colour) = value.get_ref() else {
                self.error(
                    at,
                    format!(
                        "{label} must be a string in quotes, found {}",
                        shown(value.get_ref())
                    ),
                );
                continue;
            };
            match Slot::of(name) {
                Some(Slot::Colour) => {
                    if !Theme::accepts_colour(name, colour) {
                        self.warn(
                            at,
                            Topic::Theme,
                            format!(
                                "ignoring {label} = {:?}: expected {}",
                                colour.as_ref(),
                                Slot::Colour.expects(name)
                            ),
                        );
                    }
                }
                Some(_) => self.warn(
                    at,
                    Topic::Theme,
                    format!(
                        "ignoring {label}: [{THEME}.{variant}] takes colours only; set {name} under [{THEME}]"
                    ),
                ),
                None => {
                    let near = hint(
                        suggest(name, &colours),
                        &format!("{THEME}.{variant}."),
                        false,
                    );
                    self.warn(at, Topic::Theme, format!("unknown key {label}{near}"));
                }
            }
        }
    }
}

fn failure(text: &str, error: &toml::de::Error, topic: Topic) -> Diagnostic {
    let offset = error.span().map_or(0, |s| s.start);
    let (line, column) = position(text, offset);
    Diagnostic {
        line,
        column,
        severity: Severity::Error,
        topic,
        message: error
            .message()
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned(),
    }
}

pub fn check(text: &str) -> Vec<Diagnostic> {
    let root = match DeTable::parse(text) {
        Ok(root) => root,
        Err(e) => return vec![failure(text, &e, Topic::Syntax)],
    };
    let mut checker = Checker {
        text,
        plain: text.parse::<toml::Table>().unwrap_or_default(),
        out: Vec::new(),
    };
    checker.root(root.get_ref());
    let mut out = checker.out;
    if !has_errors(&out)
        && let Err(e) = toml::from_str::<Config>(text)
    {
        out.push(failure(text, &e, Topic::Type));
    }
    out.sort_by_key(|d| (d.line, d.column));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(text: &str) -> Diagnostic {
        let found = check(text);
        assert_eq!(found.len(), 1, "{found:?}");
        found.into_iter().next().unwrap()
    }

    fn lines(text: &str) -> Vec<String> {
        check(text).iter().map(ToString::to_string).collect()
    }

    #[test]
    fn syntax_errors_block_with_their_line() {
        let d = one("appearance = \"dark\"\n\n[video]\nfps 30\n");
        assert_eq!(
            (d.line, d.severity, d.topic),
            (4, Severity::Error, Topic::Syntax)
        );
        assert!(!d.message.is_empty() && !d.message.contains('\n'));
        let d = one("[video]\nfps = 30\n[gif]\nfps = \"unclosed\n");
        assert_eq!((d.line, d.severity), (4, Severity::Error));
        let d = one("[video]\nfps = 30\nfps = 31\n");
        assert_eq!((d.line, d.severity), (3, Severity::Error));
        assert!(Config::parse("[video]\nfps = 30\nfps = 31\n").is_err());
    }

    #[test]
    fn wrong_types_block() {
        assert_eq!(
            lines("# top\n\n[video]\nenable = true\nfps = \"fast\"\n"),
            ["line 5: video.fps must be a whole number, found \"fast\""]
        );
        assert_eq!(
            lines("[video]\nenable = 1\n"),
            ["line 2: video.enable must be true or false, found 1"]
        );
        assert_eq!(
            lines("[video]\nfps = 30.0\n"),
            ["line 2: video.fps must be a whole number, found 30.0"]
        );
        assert_eq!(
            lines("[gif]\nfps = -1\n"),
            ["line 2: gif.fps must be a whole number from 1 to 50, found -1"]
        );
        assert_eq!(
            lines("[ocr]\nlanguages = \"eng\"\n"),
            ["line 2: ocr.languages must be a list like [\"eng\", \"tur\"], found \"eng\""]
        );
        assert_eq!(
            lines("[ocr]\nlanguages = [\n  \"eng\",\n  3,\n]\n"),
            ["line 4: ocr.languages must be a list of strings, found 3 in it"]
        );
        assert_eq!(
            lines("[folders]\npictures = 3\n"),
            ["line 2: folders.pictures must be a string in quotes, found 3"]
        );
        assert_eq!(
            lines("video = 3\n"),
            ["line 1: video must be a table, written as [video], found 3"]
        );
        assert_eq!(
            lines("[ocr.options]\nuser_defined_dpi = 300\n"),
            ["line 2: ocr.options.user_defined_dpi must be a string in quotes, found 300"]
        );
        assert_eq!(
            lines("[theme.dark]\nbar = 3\n"),
            ["line 2: theme.dark.bar must be a string in quotes, found 3"]
        );
        for text in [
            "[video]\nfps = \"fast\"\n",
            "[video]\nenable = 1\n",
            "[video]\nfps = 30.0\n",
            "[gif]\nfps = -1\n",
            "[gif]\nfps = 4294967296\n",
            "[ocr]\nlanguages = \"eng\"\n",
            "[ocr]\nlanguages = [\"eng\", 3]\n",
            "[folders]\npictures = 3\n",
            "video = 3\n",
            "[ocr.options]\nuser_defined_dpi = 300\n",
            "[theme.dark]\nbar = 3\n",
            "theme = 3\n",
            "[theme]\nlight = 3\n",
        ] {
            assert!(Config::parse(text).is_err(), "{text}");
            let found = check(text);
            assert_eq!(found.len(), 1, "{text}: {found:?}");
            assert_eq!(found[0].severity, Severity::Error, "{text}");
            assert_eq!(found[0].topic, Topic::Type, "{text}");
        }
    }

    #[test]
    fn unknown_enum_values_block() {
        assert_eq!(
            lines("# a\n# b\nappearance = \"dim\"\n"),
            ["line 3: appearance must be \"auto\", \"light\" or \"dark\", found \"dim\""]
        );
        assert_eq!(
            lines("[ocr]\ninvert = \"maybe\"\n"),
            ["line 2: ocr.invert must be \"auto\", \"always\" or \"never\", found \"maybe\""]
        );
        assert_eq!(one("appearance = \"dim\"").severity, Severity::Error);
        assert!(Config::parse("appearance = \"dim\"").is_err());
    }

    #[test]
    fn unknown_keys_warn_with_a_suggestion() {
        let text = "appearance = \"dark\"\n\n[folders]\npictures = \"Shots\"\n\n[video]\nenable = true\nquality = 20\n\n\n\nfsp = 30\n";
        let d = one(text);
        assert_eq!(
            d.to_string(),
            "line 12: unknown key video.fsp (did you mean video.fps?)"
        );
        assert_eq!(
            (d.severity, d.topic, d.column),
            (Severity::Warning, Topic::Unknown, 1)
        );
        assert!(Config::parse(text).is_ok());
        assert_eq!(
            lines("[gif]\nmaxWidht = 640\n"),
            ["line 2: unknown key gif.maxWidht (did you mean gif.maxWidth?)"]
        );
        assert_eq!(
            lines("[gif]\nmax_width = 640\n"),
            ["line 2: unknown key gif.max_width (did you mean gif.maxWidth?)"]
        );
        assert_eq!(
            lines("[vidoe]\nfps = 30\n"),
            ["line 1: unknown section [vidoe] (did you mean [video]?)"]
        );
        assert_eq!(lines("colour = 3\n"), ["line 1: unknown key colour"]);
        assert_eq!(
            lines("[video]\nbitrate = 3\n"),
            ["line 2: unknown key video.bitrate"]
        );
        assert_eq!(
            lines("[plugins]\nname = \"x\"\n"),
            ["line 1: unknown section [plugins]"]
        );
        assert_eq!(
            lines("[video]\nfps = 30\nappearance = \"dark\"\n"),
            [
                "line 3: unknown key video.appearance; appearance belongs at the top of the file, above the first [section]"
            ]
        );
        assert_eq!(
            lines("video.fsp = 30\n"),
            ["line 1: unknown key video.fsp (did you mean video.fps?)"]
        );
    }

    #[test]
    fn suggestions_need_a_near_match() {
        let fps = ["enable", "fps", "quality"];
        assert_eq!(suggest("fsp", &fps), Some("fps"));
        assert_eq!(suggest("FPS", &fps), Some("fps"));
        assert_eq!(suggest("enabled", &fps), Some("enable"));
        assert_eq!(suggest("bitrate", &fps), None);
        assert_eq!(suggest("x", &fps), None);
        assert_eq!(suggest("", &fps), None);
        let gif = ["enable", "fps", "maxWidth"];
        assert_eq!(suggest("max_widht", &gif), Some("maxWidth"));
        assert_eq!(suggest("max_width", &gif), Some("maxWidth"));
        assert_eq!(suggest("maxwidth", &gif), Some("maxWidth"));
        let top = settings::top_level();
        assert_eq!(suggest("vidoe", &top), Some("video"));
        assert_eq!(suggest("apearance", &top), Some("appearance"));
        assert_eq!(suggest("themes", &top), Some("theme"));
        assert_eq!(suggest("colour", &top), None);
        assert_eq!(suggest("keys", &top), None);
        assert_eq!(suggest("qt", &top), None);
        assert_eq!(distance(&fold("fsp"), &fold("fps")), 1);
        assert_eq!(distance(&fold("kitten"), &fold("sitting")), 3);
        assert_eq!(distance(&fold(""), &fold("abc")), 3);
    }

    #[test]
    fn out_of_range_values_warn_with_the_clamped_value() {
        let mut text = String::from("[video]\nfps = 30\n");
        text.push_str(&"\n".repeat(14));
        text.push_str("[gif]\nfps = 99\n");
        let d = one(&text);
        assert_eq!(
            d.to_string(),
            "line 18: gif.fps = 99 is out of range 1..=50; 50 will be used"
        );
        assert_eq!((d.severity, d.topic), (Severity::Warning, Topic::Range));
        assert_eq!(Config::parse(&text).unwrap().gif.fps, 50);
        assert_eq!(
            lines("[video]\nfps = 0\nquality = 99\n[scroll]\ninterval = 5\nmaxHeight = 9999999\n"),
            [
                "line 2: video.fps = 0 is out of range 1..=240; 1 will be used",
                "line 3: video.quality = 99 is out of range 0..=51; 51 will be used",
                "line 5: scroll.interval = 5 is out of range 30..=2000; 30 will be used",
                "line 6: scroll.maxHeight = 9999999 is out of range 500..=200000; 200000 will be used",
            ]
        );
        assert_eq!(
            lines("[ocr]\npsm = 0x10\n"),
            ["line 2: ocr.psm = 16 is out of range 1..=13; 13 will be used"]
        );
        assert_eq!(
            lines("[ocr]\npsm = 2\n"),
            ["line 2: ocr.psm = 2 is not supported; 3 will be used"]
        );
        assert_eq!(Config::parse("[ocr]\npsm = 2\n").unwrap().ocr.psm, 3);
    }

    #[test]
    fn delay_choices_are_checked_one_by_one() {
        assert!(check("[delay]\nchoices = [3, 10, 0]\n").is_empty());
        assert_eq!(
            lines("[delay]\nchoices = [5, 90, 5]\n"),
            [
                "line 2: 90 in delay.choices is out of range 0..=60; 60 will be used",
                "line 2: ignoring 5 in delay.choices: it is already in the list"
            ]
        );
        assert_eq!(
            lines("[delay]\nchoices = [1, 2, 3, 4, 5, 6, 7]\n"),
            ["line 2: ignoring 7 in delay.choices: it holds at most 6 values"]
        );
        assert_eq!(
            lines("[delay]\nchoices = []\n"),
            ["line 2: delay.choices is empty; [0, 3, 10] will be used"]
        );
        for text in [
            "[delay]\nchoices = [-1]\n",
            "[delay]\nchoices = [\"3\"]\n",
            "[delay]\nchoices = 3\n",
        ] {
            let d = one(text);
            assert_eq!((d.line, d.severity), (2, Severity::Error), "{text}");
            assert!(Config::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn sanitising_notes_become_warnings() {
        let text = "[folders]\npictures = \"../shots\"\nvideos = \"/data/clips\"\n";
        let d = one(text);
        assert_eq!(
            (d.line, d.severity, d.topic),
            (2, Severity::Warning, Topic::Rejected)
        );
        assert_eq!(d.message, Config::parse_noting(text).unwrap().1[0]);
        assert_eq!(
            lines("[ocr]\nlanguages = [\"eng\", \"-l x;\"]\n"),
            [
                "line 2: ignoring \"-l x;\" in ocr.languages: a language code has only letters, digits, \"_\" and \"-\""
            ]
        );
        assert_eq!(
            lines("[ocr]\nlanguages = []\n"),
            ["line 2: ocr.languages has no usable language; [\"eng\"] will be used"]
        );
        assert_eq!(
            lines("[ocr]\ntessdata = \"rel/dir\"\nmodels = \"~/models\"\n"),
            [
                "line 2: ignoring ocr.tessdata = \"rel/dir\": it is not an absolute or ~/ path; using the default"
            ]
        );
        assert_eq!(
            lines("[ocr.options]\npreserve_interword_spaces = \"1\"\n\"bad key\" = \"1\"\n"),
            [
                "line 3: ignoring ocr.options.bad key: a name has only letters, digits and \"_\", and a value has no control characters"
            ]
        );
        for d in
            check("[ocr]\nlanguages = [\"\"]\ntessdata = \"x\"\n[ocr.options]\n\"a b\" = \"1\"\n")
        {
            assert_eq!((d.severity, d.topic), (Severity::Warning, Topic::Rejected));
        }
    }

    #[test]
    fn theme_keys_warn_when_the_daemon_would_skip_them() {
        assert_eq!(
            lines("[theme]\naccent = \"#112233\"\nacent = \"#112233\"\n"),
            ["line 3: unknown key theme.acent (did you mean theme.accent?)"]
        );
        assert_eq!(
            lines("[theme]\nsize = \"big\"\nhandleSize = -2\nradius = 4\n"),
            [
                "line 2: ignoring theme.size = \"big\": expected a number from 0 to 10000",
                "line 3: ignoring theme.handleSize = -2: expected a number from 0 to 10000",
            ]
        );
        assert_eq!(
            lines(
                "[theme]\naccent = \"teal\"\ninks = [\"#FF0000\", \"red\"]\nstrokes = [1, 3.5]\n"
            ),
            [
                "line 2: ignoring theme.accent = \"teal\": expected a colour like \"#RRGGBB\" or \"#AARRGGBB\"",
                "line 3: ignoring theme.inks: expected a list of colours",
            ]
        );
        assert_eq!(
            lines(
                "[theme.light]\nnope = \"#000000\"\nframe = \"#445566\"\nbarEgde = \"#000000\"\nradius = \"4\"\naccent = \"x\"\n"
            ),
            [
                "line 2: unknown key theme.light.nope",
                "line 4: unknown key theme.light.barEgde (did you mean theme.light.barEdge?)",
                "line 5: ignoring theme.light.radius: [theme.light] takes colours only; set radius under [theme]",
                "line 6: ignoring theme.light.accent = \"x\": expected a colour like \"#RRGGBB\" or \"#AARRGGBB\"",
            ]
        );
        assert_eq!(
            lines("[theme.drak]\naccent = \"#000000\"\n"),
            ["line 1: unknown section [theme.drak] (did you mean [theme.dark]?)"]
        );
        for d in check("[theme]\nbogus = 1\nsize = \"big\"\n[theme.dark]\nnope = \"#000000\"\n") {
            assert_eq!((d.severity, d.topic), (Severity::Warning, Topic::Theme));
        }
        let text = "[theme]\nbogus = 1\nsize = \"big\"\nhandleSize = -2\n[theme.light]\nnope = \"#000000\"\n";
        let cfg = Config::parse(text).unwrap();
        let skipped = Theme::resolve_with(&cfg, false, None).ignored.len();
        assert_eq!(check(text).len(), skipped);
    }

    #[test]
    fn valid_files_are_silent() {
        assert!(check("").is_empty());
        assert!(check(&Config::default_toml()).is_empty());
        let full = r##"
appearance = "light"

[folders]
pictures = "~/shots"
videos = "/data/clips"

[video]
enable = false
fps = 240
quality = 0

[gif]
enable = true
fps = 50
maxWidth = 7680

[ocr]
enable = true
languages = ["eng", "tur", "chi_sim"]
engine = "paddle"
psm = 6
oem = 3
dpi = 150
invert = "never"
upscale = false
tessdata = "/data/tess"
models = "~/models"

[ocr.options]
preserve_interword_spaces = "1"

[qr]
enable = false

[scroll]
interval = 30
maxHeight = 200_000

[theme]
accent = "#112233"
radius = 4
disabled = 0.5
family = "Iosevka"
inks = ["#FF0000", "#00FF00"]
strokes = [1, 3.5]

[theme.light]
frame = "#445566"

[theme.dark]
bar = "#F2151C25"
"##;
        assert_eq!(check(full), []);
        assert!(Config::parse(full).is_ok());
    }

    #[test]
    fn everyday_files_are_silent() {
        let text = r##"# my screepy settings
# changed after the 0.1.10 update

[theme]   # colours first, I change these most
accent = "#C678DD"   # purple

[ocr]
# Turkish first
languages = [
    "tur",   # main
    "eng",
]
dpi=200

appearance = "dark"
"##;
        assert_eq!(
            lines(text),
            [
                "line 15: unknown key ocr.appearance; appearance belongs at the top of the file, above the first [section]"
            ]
        );
        let text = r##"# my screepy settings
appearance = "dark"   # always

scroll.interval = 200
gif = { fps = 20, maxWidth = 800 }

[theme.dark]
'accent' = '#C678DD'

[video]
# 30 is enough for tutorials
fps = 30

[folders]
videos = "~/clips"
"##;
        assert_eq!(check(text), []);
    }

    #[test]
    fn every_blocking_diagnostic_matches_a_file_the_daemon_rejects() {
        for text in [
            "",
            "[video]\nfsp = 3\n",
            "[gif]\nfps = 99\n",
            "[theme]\nbogus = 1\n",
            "[folders]\npictures = \"..\"\n",
            "[ocr]\nlanguages = [\"eng\"]\npsm = 2\n",
            "[theme]\nlight = { accent = \"#000000\" }\n",
            "[qr]\nenable = false\n[qr.extra]\na = 1\n",
        ] {
            assert!(Config::parse(text).is_ok(), "{text}");
            assert!(!has_errors(&check(text)), "{text}");
        }
        for text in [
            "x",
            "[video",
            "[video]\nfps = 1e3\n",
            "[ocr]\noptions = 3\n",
            "[ocr]\nengine = 3\n",
            "[scroll]\ninterval = [1]\n",
            "appearance = true\n",
            "[theme]\ndark = \"x\"\n",
            "[theme.light]\naccent = [\"#000000\"]\n",
            "[video]\nfps = 1979-05-27\n",
        ] {
            assert!(Config::parse(text).is_err(), "{text}");
            assert!(has_errors(&check(text)), "{text}");
        }
    }

    #[test]
    fn positions_count_lines_and_columns() {
        assert_eq!(position("", 0), (1, 1));
        assert_eq!(position("ab\ncd", 0), (1, 1));
        assert_eq!(position("ab\ncd", 4), (2, 2));
        assert_eq!(position("ab\ncd", 99), (2, 3));
        assert_eq!(position("ğü = 1\nx", 5), (1, 4));
        assert_eq!(position("ğ", 1), (1, 1));
    }
}
