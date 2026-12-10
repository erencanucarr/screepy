use std::sync::OnceLock;

use crate::shot::Kind;

pub struct Menu {
    pub copy: &'static str,
    pub save_as: &'static str,
    pub open: &'static str,
    pub folder: &'static str,
    pub opacity: &'static str,
    pub through: &'static str,
    pub close: &'static str,
    pub close_all: &'static str,
}

pub struct Strings {
    pub lang: &'static str,
    pub app: &'static str,
    pub app_rec: &'static str,
    pub modes: [&'static str; 3],
    pub kinds: [(Kind, &'static str); 6],
    pub tips: &'static [(&'static str, &'static str)],
    pub colours: [&'static str; 7],
    pub pick_colour: &'static str,
    pub copy_only: &'static str,
    pub save_copy: &'static str,
    pub ocr_off: &'static str,
    pub qr_off: &'static str,
    pub video_off: &'static str,
    pub gif_off: &'static str,
    pub text_failed: &'static str,
    pub qr_failed: &'static str,
    pub no_text: &'static str,
    pub no_qr: &'static str,
    pub qr_code: &'static str,
    pub lines: fn(usize, usize) -> String,
    pub seconds: fn(u32) -> String,
    pub audio_on: &'static str,
    pub audio_off: &'static str,
    pub mic_on: &'static str,
    pub mic_off: &'static str,
    pub mic_live: &'static str,
    pub mic_idle: &'static str,
    pub mic_no_track: &'static str,
    pub mic_fixed: &'static str,
    pub mic_gone: &'static str,
    pub read_text: &'static str,
    pub read_qr: &'static str,
    pub scan_hint: fn(&str) -> String,
    pub rec_hint: fn(bool) -> String,
    pub window_key: &'static str,
    pub shot_hint: &'static str,
    pub scroll_hint: &'static str,
    pub scroll_down: &'static str,
    pub scroll_up: &'static str,
    pub scroll_lost: &'static str,
    pub scroll_saving: &'static str,
    pub scroll_height: fn(u32) -> String,
    pub scroll_failed: &'static str,
    pub text_none: &'static str,
    pub recognising: &'static str,
    pub picked: fn(usize, usize) -> String,
    pub copy: &'static str,
    pub copy_all: &'static str,
    pub ocr_hint: &'static str,
    pub text_copied: &'static str,
    pub qr_none: &'static str,
    pub qr_copied: &'static str,
    pub gif_saved: &'static str,
    pub video_saved: &'static str,
    pub photo_saved: &'static str,
    pub photo_copied: &'static str,
    pub pick_hint: &'static str,
    pub edit_failed: &'static str,
    pub rec_failed: &'static str,
    pub rec_no_audio: &'static str,
    pub rec_no_mic: &'static str,
    pub menu: Menu,
    pub save: &'static str,
    pub cancel: &'static str,
    pub save_failed: &'static str,
    pub pin_failed: &'static str,
    pub copied: &'static str,
    pub failed: &'static str,
    pub log_hint: &'static str,
    pub pictures_dir: &'static str,
    pub videos_dir: &'static str,
    pub unavailable: &'static str,
    pub rec_stop: &'static str,
    pub rec_saving: &'static str,
    pub config_invalid: &'static str,
    pub missing: fn(&str) -> String,
}

impl Strings {
    pub fn tip(&self, name: &str) -> &'static str {
        self.tips
            .iter()
            .find(|(k, _)| *k == name)
            .map_or("", |(_, v)| v)
    }

    pub fn kind(&self, kind: Kind) -> &'static str {
        self.kinds
            .iter()
            .find(|(k, _)| *k == kind)
            .map_or("", |(_, v)| v)
    }

    pub fn kind_off(&self, kind: Kind) -> &'static str {
        match kind {
            Kind::Photo | Kind::Scroll => "",
            Kind::Video => self.video_off,
            Kind::Gif => self.gif_off,
            Kind::Text => self.ocr_off,
            Kind::Qr => self.qr_off,
        }
    }

    pub fn kind_tip(&self, kind: Kind) -> &'static str {
        self.tip(match kind {
            Kind::Photo => "photo",
            Kind::Scroll => "scroll",
            Kind::Video => "record",
            Kind::Gif => "gif",
            Kind::Text => "ocr",
            Kind::Qr => "qr",
        })
    }
}

pub fn lang_from(locale: &str) -> &'static str {
    if locale.starts_with("tr") { "tr" } else { "en" }
}

fn locale() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .find(|v| !v.is_empty())
        .unwrap_or_default()
}

pub fn for_lang(lang: &str) -> &'static Strings {
    if lang == "tr" { &TR } else { &EN }
}

pub fn t() -> &'static Strings {
    static CURRENT: OnceLock<&'static Strings> = OnceLock::new();
    CURRENT.get_or_init(|| for_lang(lang_from(&locale())))
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

// ---- english

pub static EN: Strings = Strings {
    lang: "en",
    app: "Screenshot",
    app_rec: "Screen recording",
    modes: ["area", "window", "screen"],
    kinds: [
        (Kind::Photo, "photo"),
        (Kind::Scroll, "scroll"),
        (Kind::Video, "video"),
        (Kind::Gif, "gif"),
        (Kind::Text, "text"),
        (Kind::Qr, "qr"),
    ],
    tips: &[
        ("select", "Select"),
        ("pen", "Pen"),
        ("highlighter", "Highlighter"),
        ("line", "Line"),
        ("arrow", "Arrow"),
        ("rect", "Rectangle"),
        ("ellipse", "Ellipse"),
        ("step", "Numbered step"),
        ("text", "Text"),
        ("blur", "Pixelate (not safe for secrets, use Redact)"),
        ("redact", "Redact (solid box)"),
        ("undo", "Undo"),
        ("redo", "Redo"),
        ("copy", "Copy"),
        ("save", "Save"),
        ("pin", "Pin to screen"),
        ("ocr", "Recognise text"),
        ("close", "Cancel"),
        ("check", "Done"),
        ("folder", "Show in folder"),
        ("open", "Open"),
        ("trash", "Delete"),
        ("record", "Record"),
        ("gif", "GIF"),
        ("scroll", "Scrolling capture"),
        ("timer", "Delay"),
        ("window", "Window"),
        ("region", "Region"),
        ("screen", "Screen"),
        ("colour", "Colour"),
        ("size", "Size"),
        ("thinner", "Smaller"),
        ("thicker", "Larger"),
        ("light", "Light"),
        ("dark", "Dark"),
        ("photo", "Screenshot"),
        ("qr", "Read QR code"),
        ("back", "Back to editing"),
        ("dismiss", "Dismiss"),
    ],
    colours: ["Red", "Amber", "Green", "Blue", "Violet", "White", "Black"],
    pick_colour: "Pick colour from screen",
    copy_only: "Copy only",
    save_copy: "Save and copy",
    ocr_off: "Text recognition is turned off",
    qr_off: "QR reading is turned off",
    video_off: "Video recording is turned off",
    gif_off: "GIF recording is turned off",
    text_failed: "Could not read text",
    qr_failed: "Could not read the QR code",
    no_text: "No text",
    no_qr: "No QR code",
    qr_code: "QR code",
    lines: |n, c| {
        format!(
            "{} · {}",
            plural(n, "line", "lines"),
            plural(c, "character", "characters")
        )
    },
    seconds: |n| format!("{n} s"),
    audio_on: "Audio on",
    audio_off: "Audio off",
    mic_on: "Microphone on",
    mic_off: "Microphone off",
    mic_live: "Microphone on · click to turn it off",
    mic_idle: "Microphone off · click to turn it on",
    mic_no_track: "The microphone can't be added to this recording; turn it on before you start",
    mic_fixed: "The microphone can't be switched in this recording",
    mic_gone: "The microphone was lost",
    read_text: "read text",
    read_qr: "read QR",
    scan_hint: |a| {
        format!("drag  area     space  window     tab  mode     r  kind     ↵  {a}     esc  cancel")
    },
    rec_hint: |audio| {
        format!(
            "drag  area     space  window     r  kind     t  delay{}     ↵  start recording     esc  cancel",
            if audio {
                "     a  audio     m  mic"
            } else {
                ""
            }
        )
    },
    window_key: "space  window",
    shot_hint: "drag  area     space  window     tab  mode     r  kind     t  delay     ↵  capture     esc  cancel",
    scroll_hint: "drag  area     space  window     tab  mode     r  kind     ↵  start scrolling     esc  cancel",
    scroll_down: "Scroll down…",
    scroll_up: "Scrolled up · keep going down",
    scroll_lost: "Lost track · scroll slower",
    scroll_saving: "Stitching…",
    scroll_height: |n| format!("{n} px tall"),
    scroll_failed: "Could not stitch the long screenshot",
    text_none: "No readable text found in this area",
    recognising: "Recognising…",
    picked: |n, c| {
        format!(
            "{} · {} selected",
            plural(n, "line", "lines"),
            plural(c, "character", "characters")
        )
    },
    copy: "Copy",
    copy_all: "Copy all",
    ocr_hint: "drag  select     double-click  word     triple-click  line     ctrl+a  all     ctrl+c  copy     esc  close",
    text_copied: "Text copied to clipboard",
    qr_none: "No readable QR code found in this area",
    qr_copied: "QR code copied to clipboard · content hidden for safety",
    gif_saved: "GIF saved and copied · click to open",
    video_saved: "Video saved, file copied · click to open",
    photo_saved: "Saved and copied · click to open",
    photo_copied: "Copied to clipboard · click to open",
    pick_hint: "click  pick colour     esc  back",
    edit_failed: "Could not save the edit",
    rec_failed: "Could not save the recording",
    rec_no_audio: "Recorded without audio",
    rec_no_mic: "Recorded without the microphone",
    menu: Menu {
        copy: "Copy",
        save_as: "Save as…",
        open: "Open",
        folder: "Show in folder",
        opacity: "Opacity",
        through: "Click-through",
        close: "Close",
        close_all: "Close all pins",
    },
    save: "Save",
    cancel: "Cancel",
    save_failed: "Could not save the file",
    pin_failed: "Could not pin this image",
    copied: "Copied",
    failed: "Could not take the screenshot",
    log_hint: "Details: screepy log",
    pictures_dir: "Screenshots",
    videos_dir: "Screen Recordings",
    unavailable: "This feature is not available yet",
    rec_stop: "Stop recording",
    rec_saving: "Saving…",
    config_invalid: "Settings file has errors · keeping the previous settings",
    missing: |tool| format!("{tool} is not installed"),
};

// ---- turkish

pub static TR: Strings = Strings {
    lang: "tr",
    app: "Ekran görüntüsü",
    app_rec: "Ekran kaydı",
    modes: ["alan", "pencere", "ekran"],
    kinds: [
        (Kind::Photo, "foto"),
        (Kind::Scroll, "uzun"),
        (Kind::Video, "video"),
        (Kind::Gif, "gif"),
        (Kind::Text, "yazı"),
        (Kind::Qr, "qr"),
    ],
    tips: &[
        ("select", "Seç"),
        ("pen", "Kalem"),
        ("highlighter", "Vurgulayıcı"),
        ("line", "Çizgi"),
        ("arrow", "Ok"),
        ("rect", "Dikdörtgen"),
        ("ellipse", "Elips"),
        ("step", "Numaralı adım"),
        ("text", "Yazı"),
        (
            "blur",
            "Pikselleştir (gizli bilgi için güvenli değil, Karart'ı kullan)",
        ),
        ("redact", "Karart (dolu kutu)"),
        ("undo", "Geri al"),
        ("redo", "Yinele"),
        ("copy", "Kopyala"),
        ("save", "Kaydet"),
        ("pin", "Ekrana sabitle"),
        ("ocr", "Yazıyı tanı"),
        ("close", "Vazgeç"),
        ("check", "Bitti"),
        ("folder", "Klasörde göster"),
        ("open", "Aç"),
        ("trash", "Sil"),
        ("record", "Kayıt"),
        ("gif", "GIF"),
        ("scroll", "Kaydırmalı çekim"),
        ("timer", "Gecikme"),
        ("window", "Pencere"),
        ("region", "Alan"),
        ("screen", "Ekran"),
        ("colour", "Renk"),
        ("size", "Kalınlık"),
        ("thinner", "İncelt"),
        ("thicker", "Kalınlaştır"),
        ("light", "Açık"),
        ("dark", "Koyu"),
        ("photo", "Ekran görüntüsü"),
        ("qr", "QR kodu oku"),
        ("back", "Düzenlemeye dön"),
        ("dismiss", "Kapat"),
    ],
    colours: [
        "Kırmızı",
        "Kehribar",
        "Yeşil",
        "Mavi",
        "Mor",
        "Beyaz",
        "Siyah",
    ],
    pick_colour: "Ekrandan renk al",
    copy_only: "Yalnızca kopyala",
    save_copy: "Kaydet ve kopyala",
    ocr_off: "Yazı okuma kapalı",
    qr_off: "QR okuma kapalı",
    video_off: "Video kaydı kapalı",
    gif_off: "GIF kaydı kapalı",
    text_failed: "Yazı okunamadı",
    qr_failed: "QR kod okunamadı",
    no_text: "Yazı yok",
    no_qr: "QR kod yok",
    qr_code: "QR kod",
    lines: |n, c| format!("{n} satır · {c} karakter"),
    seconds: |n| format!("{n} sn"),
    audio_on: "Ses açık",
    audio_off: "Ses kapalı",
    mic_on: "Mikrofon açık",
    mic_off: "Mikrofon kapalı",
    mic_live: "Mikrofon açık · kapatmak için tıkla",
    mic_idle: "Mikrofon kapalı · açmak için tıkla",
    mic_no_track: "Mikrofon bu kayda eklenemez; kayda başlamadan önce aç",
    mic_fixed: "Mikrofon bu kayıtta açılıp kapatılamaz",
    mic_gone: "Mikrofon bağlantısı koptu",
    read_text: "yazıyı oku",
    read_qr: "QR oku",
    scan_hint: |a| {
        format!(
            "sürükle  alan     boşluk  pencere     tab  kip     r  tür     ↵  {a}     esc  iptal"
        )
    },
    rec_hint: |audio| {
        format!(
            "sürükle  alan     boşluk  pencere     r  tür     t  gecikme{}     ↵  kaydı başlat     esc  iptal",
            if audio {
                "     a  ses     m  mikrofon"
            } else {
                ""
            }
        )
    },
    window_key: "boşluk  pencere",
    shot_hint: "sürükle  alan     boşluk  pencere     tab  kip     r  tür     t  gecikme     ↵  çek     esc  iptal",
    scroll_hint: "sürükle  alan     boşluk  pencere     tab  kip     r  tür     ↵  kaydırmaya başla     esc  iptal",
    scroll_down: "Aşağı kaydır…",
    scroll_up: "Yukarı kaydırıldı · aşağı devam et",
    scroll_lost: "İz kaybedildi · daha yavaş kaydır",
    scroll_saving: "Birleştiriliyor…",
    scroll_height: |n| format!("{n} px uzunluk"),
    scroll_failed: "Uzun ekran görüntüsü birleştirilemedi",
    text_none: "Bu alanda okunabilir bir yazı bulunamadı",
    recognising: "Okunuyor…",
    picked: |n, c| format!("{n} satır · {c} karakter seçili"),
    copy: "Kopyala",
    copy_all: "Tümünü kopyala",
    ocr_hint: "sürükle  seç     çift tık  kelime     üç tık  satır     ctrl+a  tümü     ctrl+c  kopyala     esc  kapat",
    text_copied: "Yazı panoya kopyalandı",
    qr_none: "Bu alanda okunabilir bir QR kod bulunamadı",
    qr_copied: "QR kod panoya kopyalandı · içerik güvenlik için gösterilmiyor",
    gif_saved: "GIF kaydedildi ve kopyalandı · açmak için tıkla",
    video_saved: "Video kaydedildi, dosya kopyalandı · açmak için tıkla",
    photo_saved: "Kaydedildi ve kopyalandı · açmak için tıkla",
    photo_copied: "Panoya kopyalandı · açmak için tıkla",
    pick_hint: "tıkla  renk al     esc  geri",
    edit_failed: "Düzenleme kaydedilemedi",
    rec_failed: "Kayıt kaydedilemedi",
    rec_no_audio: "Ses olmadan kaydedildi",
    rec_no_mic: "Mikrofon olmadan kaydedildi",
    menu: Menu {
        copy: "Kopyala",
        save_as: "Farklı kaydet…",
        open: "Aç",
        folder: "Klasörde göster",
        opacity: "Saydamlık",
        through: "Tıklamayı geçir",
        close: "Kapat",
        close_all: "Tüm sabitlenenleri kapat",
    },
    save: "Kaydet",
    cancel: "Vazgeç",
    save_failed: "Dosya kaydedilemedi",
    pin_failed: "Bu görüntü sabitlenemedi",
    copied: "Kopyalandı",
    failed: "Ekran görüntüsü alınamadı",
    log_hint: "Ayrıntılar: screepy log",
    pictures_dir: "Ekran Görüntüleri",
    videos_dir: "Ekran Kayıtları",
    unavailable: "Bu özellik henüz kullanılamıyor",
    rec_stop: "Kaydı durdur",
    rec_saving: "Kaydediliyor…",
    config_invalid: "Ayar dosyasında hata var · önceki ayarlar korunuyor",
    missing: |tool| format!("{tool} yüklü değil"),
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_language_from_locale() {
        assert_eq!(lang_from("tr_TR.UTF-8"), "tr");
        assert_eq!(lang_from("en_US.UTF-8"), "en");
        assert_eq!(lang_from(""), "en");
    }

    #[test]
    fn tables_have_same_tips() {
        let en: Vec<_> = EN.tips.iter().map(|t| t.0).collect();
        let tr: Vec<_> = TR.tips.iter().map(|t| t.0).collect();
        assert_eq!(en, tr);
        assert_eq!(TR.tip("pin"), "Ekrana sabitle");
        assert_eq!(EN.tip("missing"), "");
    }

    fn entries(s: &Strings) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        macro_rules! text {
            ($($f:ident),* $(,)?) => { $( out.push((stringify!($f).into(), s.$f.to_owned())); )* };
        }
        text!(
            app,
            app_rec,
            pick_colour,
            copy_only,
            save_copy,
            ocr_off,
            qr_off,
            video_off,
            gif_off,
            text_failed,
            qr_failed,
            no_text,
            no_qr,
            qr_code,
            audio_on,
            audio_off,
            mic_on,
            mic_off,
            mic_live,
            mic_idle,
            mic_no_track,
            mic_fixed,
            mic_gone,
            read_text,
            read_qr,
            window_key,
            shot_hint,
            scroll_hint,
            scroll_down,
            scroll_up,
            scroll_lost,
            scroll_saving,
            scroll_failed,
            text_none,
            recognising,
            copy,
            copy_all,
            ocr_hint,
            text_copied,
            qr_none,
            qr_copied,
            gif_saved,
            video_saved,
            photo_saved,
            photo_copied,
            pick_hint,
            edit_failed,
            rec_failed,
            rec_no_audio,
            rec_no_mic,
            save,
            cancel,
            save_failed,
            pin_failed,
            copied,
            failed,
            pictures_dir,
            videos_dir,
            unavailable,
            config_invalid,
            rec_stop,
            rec_saving,
        );
        let m = &s.menu;
        for (k, v) in [
            ("copy", m.copy),
            ("save_as", m.save_as),
            ("open", m.open),
            ("folder", m.folder),
            ("opacity", m.opacity),
            ("through", m.through),
            ("close", m.close),
            ("close_all", m.close_all),
        ] {
            out.push((format!("menu.{k}"), v.into()));
        }
        for (i, v) in s.modes.iter().enumerate() {
            out.push((format!("modes.{i}"), (*v).into()));
        }
        for (i, v) in s.colours.iter().enumerate() {
            out.push((format!("colours.{i}"), (*v).into()));
        }
        for (k, v) in &s.kinds {
            out.push((format!("kinds.{k:?}"), (*v).into()));
        }
        for (k, v) in s.tips {
            out.push((format!("tips.{k}"), (*v).into()));
        }
        out.push(("lines".into(), (s.lines)(2, 3)));
        out.push(("seconds".into(), (s.seconds)(3)));
        out.push(("missing".into(), (s.missing)("x")));
        out.push(("scan_hint".into(), (s.scan_hint)("x")));
        out.push(("rec_hint".into(), (s.rec_hint)(true)));
        out.push(("scroll_height".into(), (s.scroll_height)(1200)));
        out.push(("picked".into(), (s.picked)(2, 3)));
        out
    }

    #[test]
    fn tables_have_identical_keys() {
        let en = entries(&EN);
        let tr = entries(&TR);
        let keys = |e: &[(String, String)]| e.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>();
        assert_eq!(keys(&en), keys(&tr));
        let mut unique = keys(&en);
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), en.len(), "duplicate keys");
        for (k, v) in en.iter().chain(tr.iter()) {
            assert!(!v.trim().is_empty(), "empty string for {k}");
        }
        assert_eq!(EN.tips.len(), 39);
        assert_eq!((EN.lang, TR.lang), ("en", "tr"));
    }

    #[test]
    fn hints_keep_their_arguments() {
        for s in [&EN, &TR] {
            assert!((s.scan_hint)("@@").contains("@@"));
            assert!((s.scroll_height)(4321).contains("4321"));
            assert!((s.picked)(7, 9).contains('7') && (s.picked)(7, 9).contains('9'));
            assert!((s.rec_hint)(true).len() > (s.rec_hint)(false).len());
            assert_eq!(s.kind(Kind::Video), "video");
            assert!(!s.kind_tip(Kind::Text).is_empty());
        }
    }

    #[test]
    fn plurals() {
        assert_eq!((EN.lines)(1, 5), "1 line · 5 characters");
        assert_eq!((EN.lines)(2, 1), "2 lines · 1 character");
        assert_eq!((TR.seconds)(3), "3 sn");
        assert_eq!((TR.missing)("tesseract"), "tesseract yüklü değil");
        assert!((EN.rec_hint)(true).contains("a  audio     m  mic"));
        assert!(!(EN.rec_hint)(false).contains("mic"));
    }
}
