use std::fmt::Write;

use super::check::expects;
use super::settings::{self, Kind, Setting, THEME, THEME_ANCHOR, THEME_VARIANTS};
use crate::theme;

pub const GUIDE: &str = "https://erencanucarr.github.io/screepy/";

const HEADER: &str = "# screepy configuration
# Every setting is listed, commented out. The value shown is the default, unless the line above
# it says \"example\": those settings are not set by default. Remove the leading \"#\" to change one.
# Saving this file is enough; the running daemon reloads it.
";

const LOCALISED: &str = "The default name follows the system language.";

const EXAMPLE: &str = "Not set by default; example:";

const OPTION_EXAMPLE: &str = "preserve_interword_spaces = \"1\"";

pub fn unset_example(key: &str) -> Option<&'static str> {
    match key {
        "ocr.tessdata" => Some("/usr/share/tessdata"),
        "ocr.models" => Some("~/.local/share/screepy/models"),
        "screenshot.quality" => Some("90"),
        _ => None,
    }
}

fn allowed(kind: Kind) -> Option<String> {
    match kind {
        Kind::Int { range: (lo, hi) } => Some(format!("{lo} to {hi}.")),
        Kind::Ints {
            range: (lo, hi),
            most,
        } => Some(format!("Up to {most} values, {lo} to {hi} each.")),
        Kind::Enum(_) => Some(format!("One of {}.", expects(kind))),
        _ => None,
    }
}

fn entry(out: &mut String, setting: &Setting, defaults: &toml::Table, folders: (&str, &str)) {
    let name = setting.name();
    match allowed(setting.kind) {
        Some(extra) => {
            let _ = writeln!(out, "# {} {extra}", setting.summary);
        }
        None => {
            let _ = writeln!(out, "# {}", setting.summary);
        }
    }
    if setting.kind == Kind::Map {
        let _ = writeln!(out, "# More: {GUIDE}#{}", setting.site_anchor);
        let _ = writeln!(out, "# {EXAMPLE}");
        let _ = writeln!(out, "# {OPTION_EXAMPLE}");
        return;
    }
    let value = match settings::lookup(defaults, setting.key) {
        Some(value) => value.to_string(),
        None if matches!(setting.kind, Kind::Int { .. }) => {
            let _ = writeln!(out, "# {EXAMPLE}");
            unset_example(setting.key).unwrap_or_default().to_owned()
        }
        None => {
            let text = match setting.key {
                "folders.pictures" => {
                    let _ = writeln!(out, "# {LOCALISED}");
                    folders.0
                }
                "folders.videos" => {
                    let _ = writeln!(out, "# {LOCALISED}");
                    folders.1
                }
                key => {
                    let _ = writeln!(out, "# {EXAMPLE}");
                    unset_example(key).unwrap_or_default()
                }
            };
            toml::Value::String(text.to_owned()).to_string()
        }
    };
    let _ = writeln!(out, "# {name} = {value}");
}

fn theme_part(out: &mut String) {
    let _ = writeln!(out, "\n[{THEME}]");
    let _ = writeln!(
        out,
        "# Fonts, sizes and editor colours, for the light and the dark appearance alike."
    );
    let _ = writeln!(
        out,
        "# A colour from the two tables below can be set here too, for both at once."
    );
    let _ = writeln!(out, "# What each key does: {GUIDE}#{THEME_ANCHOR}");
    for (key, value) in theme::common_defaults() {
        let _ = writeln!(out, "# {key} = {value}");
    }
    for variant in THEME_VARIANTS {
        let _ = writeln!(out, "\n[{THEME}.{variant}]");
        let _ = writeln!(
            out,
            "# Colours of the {variant} appearance, as \"#RRGGBB\" or \"#AARRGGBB\"."
        );
        for (key, value) in theme::palette(variant == "dark") {
            if theme::UNUSED.contains(key) {
                continue;
            }
            let _ = writeln!(out, "# {key} = \"{value}\"");
        }
    }
}

pub fn template(pictures: &str, videos: &str) -> String {
    let defaults = settings::defaults();
    let mut out = String::from(HEADER);
    let _ = writeln!(out, "# Full guide: {GUIDE}#config");
    let _ = writeln!(out, "# Check it any time with: screepy config check");
    let mut section = "";
    for setting in settings::all() {
        let header = match setting.kind {
            Kind::Map => setting.key,
            _ => setting.section(),
        };
        if header != section {
            section = header;
            let _ = writeln!(out, "\n[{section}]");
        } else {
            out.push('\n');
        }
        entry(&mut out, setting, &defaults, (pictures, videos));
    }
    theme_part(&mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::config::check::check;
    use crate::theme::Theme;

    fn text() -> String {
        template("Screenshots", "Screen Recordings")
    }

    fn block<'a>(text: &'a str, header: &str) -> &'a str {
        let start = text
            .find(&format!("\n[{header}]\n"))
            .map_or(0, |i| i + header.len() + 4);
        let rest = &text[start..];
        &rest[..rest.find("\n[").unwrap_or(rest.len())]
    }

    fn assignment(line: &str) -> Option<&str> {
        let rest = line.strip_prefix("# ")?;
        let (name, value) = rest.split_once(" = ")?;
        (!name.is_empty()
            && !value.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then_some(rest)
    }

    fn uncommented(text: &str) -> String {
        text.lines()
            .map(|line| assignment(line).unwrap_or(line))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn parses_to_the_defaults() {
        let text = text();
        assert_eq!(Config::parse(&text).unwrap(), Config::default());
        assert_eq!(check(&text), []);
        let turkish = template("Ekran Görüntüleri", "Ekran Kayıtları");
        assert_eq!(Config::parse(&turkish).unwrap(), Config::default());
        assert!(turkish.contains("# pictures = \"Ekran Görüntüleri\"\n"));
        assert!(turkish.contains("# videos = \"Ekran Kayıtları\"\n"));
    }

    #[test]
    fn body_is_comments_blank_lines_and_headers() {
        let text = text();
        assert!(text.ends_with('\n'));
        let mut headers = Vec::new();
        for line in text.lines() {
            if line.starts_with('[') {
                assert!(line.ends_with(']'), "{line}");
                headers.push(line);
            } else {
                assert!(line.is_empty() || line.starts_with("# "), "{line}");
            }
            assert!(line.chars().count() <= 100, "{line}");
        }
        assert_eq!(
            headers,
            [
                "[overlay]",
                "[card]",
                "[folders]",
                "[delay]",
                "[screenshot]",
                "[video]",
                "[gif]",
                "[ocr]",
                "[ocr.options]",
                "[qr]",
                "[scroll]",
                "[theme]",
                "[theme.light]",
                "[theme.dark]"
            ]
        );
        assert!(text.contains("# Full guide: https://erencanucarr.github.io/screepy/#config\n"));
        assert!(text.contains("screepy config check"));
    }

    #[test]
    fn every_key_is_listed_once_with_its_default() {
        let text = text();
        let defaults = settings::defaults();
        for setting in settings::all() {
            if setting.kind == Kind::Map {
                assert_eq!(text.matches(&format!("\n[{}]\n", setting.key)).count(), 1);
                let example = format!("# {EXAMPLE}\n# {OPTION_EXAMPLE}");
                assert!(block(&text, setting.key).contains(&example));
                continue;
            }
            let body = block(&text, setting.section());
            let start = format!("# {} = ", setting.name());
            let found: Vec<&str> = body.lines().filter(|l| l.starts_with(&start)).collect();
            assert_eq!(found.len(), 1, "{}", setting.key);
            assert!(text.contains(setting.summary), "{}", setting.key);
            let value: toml::Table = found[0][2..].parse().unwrap();
            match settings::lookup(&defaults, setting.key) {
                Some(default) => assert_eq!(&value[setting.name()], default, "{}", setting.key),
                None => {
                    let int = matches!(setting.kind, Kind::Int { .. });
                    assert_eq!(value[setting.name()].is_str(), !int, "{}", setting.key);
                    assert_eq!(value[setting.name()].is_integer(), int, "{}", setting.key);
                    let marked = body.contains(&format!("# {EXAMPLE}\n{}", found[0]));
                    assert_eq!(
                        marked,
                        unset_example(setting.key).is_some(),
                        "{}",
                        setting.key
                    );
                }
            }
        }
        let common = block(&text, "theme");
        for (key, value) in theme::common_defaults() {
            assert_eq!(
                common.matches(&format!("# {key} = {value}\n")).count(),
                1,
                "{key}"
            );
        }
        for variant in THEME_VARIANTS {
            let body = format!("{}\n", block(&text, &format!("theme.{variant}")));
            for (key, value) in theme::palette(variant == "dark") {
                if theme::UNUSED.contains(key) {
                    assert!(!body.contains(&format!("# {key} = ")));
                    continue;
                }
                assert_eq!(
                    body.matches(&format!("# {key} = \"{value}\"\n")).count(),
                    1,
                    "{key}"
                );
            }
        }
        for key in theme::UNUSED {
            assert!(!common.contains(&format!("# {key} = ")));
        }
    }

    #[test]
    fn uncommenting_everything_is_valid_and_still_the_defaults() {
        let text = uncommented(&text());
        assert!(text.contains("\nfps = 60\n") && text.contains("\naccent = \"#5FB3C8\"\n"));
        assert!(!text.lines().any(|l| assignment(l).is_some()));
        assert_eq!(check(&text), []);
        let mut config = Config::parse(&text).unwrap();
        assert_eq!(config.folders.pictures.as_deref(), Some("Screenshots"));
        assert_eq!(config.folders.videos.as_deref(), Some("Screen Recordings"));
        assert_eq!(
            config.ocr.tessdata.as_deref(),
            unset_example("ocr.tessdata")
        );
        assert!(config.ocr.models.is_some());
        assert_eq!(config.screenshot.quality, Some(90));
        assert_eq!(config.ocr.options.len(), 1);
        for dark in [true, false] {
            let themed = Theme::resolve_with(&config, dark, None);
            let plain = Theme::resolve_with(&Config::default(), dark, None);
            assert!(themed.ignored.is_empty());
            assert_eq!(themed.css(), plain.css());
        }
        config.folders = Default::default();
        config.ocr.tessdata = None;
        config.ocr.models = None;
        config.ocr.options.clear();
        config.screenshot.quality = None;
        config.theme = Default::default();
        assert_eq!(config, Config::default());
    }

    #[test]
    fn site_shows_the_template() {
        let site = include_str!("../../site/index.html");
        let start = site.find("id=\"config-edit-default\"").expect("section");
        let rest = &site[start..];
        let open = rest.find("<pre>").expect("pre") + "<pre>".len();
        let close = rest.find("</pre>").expect("end");
        let shown = format!("{}\n", &rest[open..close]);
        assert_eq!(shown, template("Screenshots", "Screen Recordings"));
    }
}
