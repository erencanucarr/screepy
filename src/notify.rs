use std::process::{Command, Stdio};

pub fn send(app: &str, summary: &str, body: &str) {
    let mut cmd = Command::new("notify-send");
    cmd.args(["-a", app, summary]);
    if !body.is_empty() {
        cmd.arg(body);
    }
    let spawned = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Ok(mut child) = spawned {
        std::thread::spawn(move || child.wait());
    }
}

const DETAIL_CHARS: usize = 240;

pub fn detail(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut cut: String = flat.chars().take(DETAIL_CHARS).collect();
    if flat.chars().count() > DETAIL_CHARS {
        cut.push('…');
    }
    cut.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn with_hint(detail: &str, hint: &str) -> String {
    if detail.is_empty() {
        hint.to_owned()
    } else {
        format!("{detail}\n{hint}")
    }
}

pub fn failure(app: &str, summary: &str, error: &anyhow::Error) {
    let text = format!("{error:#}");
    crate::log_error!("{text}");
    send(
        app,
        summary,
        &with_hint(&detail(&text), crate::i18n::t().log_hint),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detail_is_one_escaped_line() {
        assert_eq!(detail("a\n  b <c> & d"), "a b &lt;c&gt; &amp; d");
        assert_eq!(detail(""), "");
    }

    #[test]
    fn hint_follows_the_detail() {
        assert_eq!(
            with_hint("grim failed", "Details: screepy log"),
            "grim failed\nDetails: screepy log"
        );
        assert_eq!(
            with_hint("", "Details: screepy log"),
            "Details: screepy log"
        );
    }

    #[test]
    fn detail_is_cut() {
        let long = "é".repeat(DETAIL_CHARS + 10);
        let cut = detail(&long);
        assert_eq!(cut.chars().count(), DETAIL_CHARS + 1);
        assert!(cut.ends_with('…'));
    }
}
