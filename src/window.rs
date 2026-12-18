use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use image::RgbImage;

use crate::capture::{self, Toplevel};
use crate::config::{Config, Format};
use crate::{clipboard, files, i18n};

// ---- request

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    pub app_id: Option<String>,
    pub title: Option<String>,
    pub id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    Folder,
    Stdout,
    File(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    List,
    Capture {
        query: Query,
        output: Output,
        copy: bool,
    },
}

impl Query {
    pub fn is_empty(&self) -> bool {
        self.app_id.is_none() && self.title.is_none() && self.id.is_none()
    }

    pub fn matches(&self, w: &Toplevel) -> bool {
        let app = self
            .app_id
            .as_ref()
            .is_none_or(|a| a.to_lowercase() == w.app_id.to_lowercase());
        let title = self
            .title
            .as_ref()
            .is_none_or(|t| w.title.to_lowercase().contains(&t.to_lowercase()));
        let id = self.id.as_ref().is_none_or(|i| *i == w.id);
        app && title && id
    }

    fn describe(&self) -> String {
        let parts = [
            ("--app-id", &self.app_id),
            ("--title", &self.title),
            ("--id", &self.id),
        ];
        let said: Vec<String> = parts
            .iter()
            .filter_map(|(flag, v)| v.as_ref().map(|v| format!("{flag} {v}")))
            .collect();
        said.join(" ")
    }
}

impl Output {
    pub fn from_arg(arg: Option<&Path>) -> Self {
        match arg {
            None => Output::Folder,
            Some(p) if p == Path::new("-") => Output::Stdout,
            Some(p) => Output::File(p.to_owned()),
        }
    }
}

// ---- selection

fn field(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

pub fn line(w: &Toplevel) -> String {
    format!(
        "{}\t{}\t{}",
        field(&w.id),
        field(&w.app_id),
        field(&w.title)
    )
}

pub fn listing(list: &[Toplevel]) -> String {
    list.iter().map(|w| line(w) + "\n").collect()
}

pub fn select<'a>(list: &'a [Toplevel], query: &Query) -> Result<&'a Toplevel> {
    let found: Vec<&Toplevel> = list.iter().filter(|w| query.matches(w)).collect();
    match found.as_slice() {
        [] => bail!(
            "no window matches {}; `screepy window --list` shows the open windows",
            query.describe()
        ),
        [one] => Ok(one),
        many => {
            let lines: Vec<String> = many.iter().map(|w| format!("  {}", line(w))).collect();
            bail!(
                "{} windows match {}; narrow it down with --id or --title:\n{}",
                many.len(),
                query.describe(),
                lines.join("\n")
            )
        }
    }
}

// ---- output

fn save_in_folder(rgb: &RgbImage, config: &Config) -> Result<PathBuf> {
    let dir = files::pictures(config, i18n::t())?;
    let name = files::name(config, crate::shot::Kind::Photo);
    let encoded = files::encode_shot(rgb, &config.screenshot)?;
    let path = files::reserve(&dir, &name, encoded.format.ext())?;
    files::write_atomic(&path, &encoded.bytes).inspect_err(|_| {
        let _ = std::fs::remove_file(&path);
    })?;
    Ok(path)
}

pub fn file_format(path: &Path) -> Format {
    path.extension()
        .and_then(|e| e.to_str())
        .and_then(Format::from_ext)
        .unwrap_or(Format::Png)
}

fn save_as(rgb: &RgbImage, path: &Path, config: &Config) -> Result<()> {
    let format = file_format(path);
    if files::usable_format(format, rgb.width(), rgb.height()) != format {
        bail!(
            "{} is {}x{}, too large for {}; save it as .png instead",
            path.display(),
            rgb.width(),
            rgb.height(),
            format.name()
        );
    }
    let bytes = files::encode_for_save(rgb, format, &config.screenshot)?;
    files::write_atomic(path, &bytes)
}

pub fn deliver(rgb: &RgbImage, output: &Output, copy: bool) -> Result<()> {
    let config = Config::load();
    let mut out = std::io::stdout().lock();
    match output {
        Output::Folder => writeln!(out, "{}", save_in_folder(rgb, &config)?.display())?,
        Output::Stdout => out.write_all(&files::encode(rgb, Format::Png, 100)?)?,
        Output::File(path) => save_as(rgb, path, &config)?,
    }
    out.flush().context("cannot write to standard output")?;
    if copy {
        clipboard::copy_png_detached(files::encode(rgb, Format::Png, 100)?)?;
    }
    Ok(())
}

fn capture(query: &Query, output: &Output, copy: bool) -> Result<()> {
    let logged = |e: &anyhow::Error| {
        crate::log::record(crate::log::Level::Error, &format!("window: {e:#}"));
    };
    let list = capture::toplevels(true).inspect_err(logged)?;
    let target = select(&list, query)?;
    let img = capture::grab_toplevel(&target.id)
        .with_context(|| format!("cannot capture window {}", target.id))
        .inspect_err(logged)?;
    let rgb = files::opaque(&img);
    deliver(&rgb, output, copy)
}

pub fn run(request: &Request) -> Result<()> {
    match request {
        Request::List => {
            print!("{}", listing(&capture::toplevels(false)?));
            Ok(())
        }
        Request::Capture {
            query,
            output,
            copy,
        } => capture(query, output, *copy),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(id: &str, app_id: &str, title: &str) -> Toplevel {
        Toplevel {
            id: id.into(),
            app_id: app_id.into(),
            title: title.into(),
        }
    }

    fn windows() -> Vec<Toplevel> {
        vec![
            win("a1", "foot", "build log"),
            win("b2", "foot", "Editor — main.rs"),
            win("c3", "org.mozilla.Firefox", "Docs"),
        ]
    }

    fn query(app_id: Option<&str>, title: Option<&str>, id: Option<&str>) -> Query {
        Query {
            app_id: app_id.map(str::to_owned),
            title: title.map(str::to_owned),
            id: id.map(str::to_owned),
        }
    }

    #[test]
    fn app_id_is_exact_and_ignores_case() {
        let list = windows();
        let q = query(Some("ORG.mozilla.firefox"), None, None);
        assert_eq!(select(&list, &q).unwrap().id, "c3");
        assert!(select(&list, &query(Some("firefox"), None, None)).is_err());
    }

    #[test]
    fn title_is_a_substring_and_ignores_case() {
        let list = windows();
        let q = query(None, Some("EDITOR"), None);
        assert_eq!(select(&list, &q).unwrap().id, "b2");
        assert_eq!(
            select(&list, &query(None, Some("— MAIN"), None))
                .unwrap()
                .id,
            "b2"
        );
    }

    #[test]
    fn id_is_exact() {
        let list = windows();
        assert_eq!(
            select(&list, &query(None, None, Some("a1"))).unwrap().title,
            "build log"
        );
        assert!(select(&list, &query(None, None, Some("A1"))).is_err());
        assert!(select(&list, &query(None, None, Some("a"))).is_err());
    }

    #[test]
    fn filters_combine() {
        let list = windows();
        let q = query(Some("foot"), Some("log"), None);
        assert_eq!(select(&list, &q).unwrap().id, "a1");
        assert!(select(&list, &query(Some("foot"), Some("docs"), None)).is_err());
    }

    #[test]
    fn no_match_names_the_filters() {
        let err = select(&windows(), &query(Some("kitty"), Some("x"), None)).unwrap_err();
        let text = err.to_string();
        assert!(text.contains("no window matches --app-id kitty --title x"));
        assert!(text.contains("--list"));
    }

    #[test]
    fn several_matches_are_listed() {
        let err = select(&windows(), &query(Some("foot"), None, None)).unwrap_err();
        let text = err.to_string();
        assert!(text.starts_with("2 windows match --app-id foot"));
        assert!(text.contains("  a1\tfoot\tbuild log"));
        assert!(text.contains("  b2\tfoot\tEditor — main.rs"));
        assert!(!text.contains("c3"));
    }

    #[test]
    fn lines_keep_three_columns() {
        let w = win("a1", "foot", "one\ttwo\nthree");
        assert_eq!(line(&w), "a1\tfoot\tone two three");
        assert_eq!(listing(&[w, win("b2", "", "")]).lines().count(), 2);
        assert_eq!(listing(&[win("b2", "", "")]), "b2\t\t\n");
        assert_eq!(listing(&[]), "");
    }

    #[test]
    fn output_argument() {
        assert_eq!(Output::from_arg(None), Output::Folder);
        assert_eq!(Output::from_arg(Some(Path::new("-"))), Output::Stdout);
        assert_eq!(
            Output::from_arg(Some(Path::new("shots/app.png"))),
            Output::File(PathBuf::from("shots/app.png"))
        );
        assert_eq!(
            Output::from_arg(Some(Path::new("./-"))),
            Output::File(PathBuf::from("./-"))
        );
    }

    #[test]
    fn empty_query() {
        assert!(Query::default().is_empty());
        assert!(!query(None, None, Some("a1")).is_empty());
    }
}
