use gtk4::gdk;
use gtk4::prelude::*;

use gdk::Key as K;

const ROWS: [(u32, &[K]); 4] = [
    (
        10,
        &[
            K::_1,
            K::_2,
            K::_3,
            K::_4,
            K::_5,
            K::_6,
            K::_7,
            K::_8,
            K::_9,
            K::_0,
            K::minus,
            K::equal,
        ],
    ),
    (
        24,
        &[
            K::q,
            K::w,
            K::e,
            K::r,
            K::t,
            K::y,
            K::u,
            K::i,
            K::o,
            K::p,
            K::bracketleft,
            K::bracketright,
        ],
    ),
    (
        38,
        &[
            K::a,
            K::s,
            K::d,
            K::f,
            K::g,
            K::h,
            K::j,
            K::k,
            K::l,
            K::semicolon,
            K::apostrophe,
            K::grave,
        ],
    ),
    (
        51,
        &[
            K::backslash,
            K::z,
            K::x,
            K::c,
            K::v,
            K::b,
            K::n,
            K::m,
            K::comma,
            K::period,
            K::slash,
        ],
    ),
];

fn plain(key: gdk::Key) -> bool {
    key.to_unicode().is_none_or(|c| c.is_ascii())
}

fn typed(key: gdk::Key) -> bool {
    key.to_unicode().is_some_and(|c| c.is_ascii_graphic())
}

pub fn qwerty(keycode: u32) -> Option<gdk::Key> {
    ROWS.iter().find_map(|(first, keys)| {
        let i = usize::try_from(keycode.checked_sub(*first)?).ok()?;
        keys.get(i).copied()
    })
}

pub fn pick(key: gdk::Key, same_key: &[gdk::Key], keycode: u32) -> gdk::Key {
    if plain(key) {
        return key;
    }
    same_key
        .iter()
        .copied()
        .find(|k| typed(*k))
        .or_else(|| qwerty(keycode))
        .unwrap_or(key)
}

pub fn latin(key: gdk::Key, keycode: u32) -> gdk::Key {
    if plain(key) {
        return key;
    }
    let same_key: Vec<gdk::Key> = gdk::Display::default()
        .and_then(|d| d.map_keycode(keycode))
        .map(|keys| keys.into_iter().map(|(_, k)| k).collect())
        .unwrap_or_default();
    pick(key, &same_key, keycode)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latin_and_unprintable_keys_stay() {
        for key in [
            gdk::Key::t,
            gdk::Key::T,
            gdk::Key::z,
            gdk::Key::bracketleft,
            gdk::Key::_1,
            gdk::Key::Escape,
            gdk::Key::Return,
            gdk::Key::ISO_Left_Tab,
            gdk::Key::KP_Add,
            gdk::Key::Delete,
        ] {
            assert_eq!(pick(key, &[gdk::Key::q, gdk::Key::Q], 24), key);
        }
    }

    #[test]
    fn other_layouts_fall_back_to_the_latin_group() {
        let t = [
            gdk::Key::t,
            gdk::Key::T,
            gdk::Key::Cyrillic_ie,
            gdk::Key::Cyrillic_IE,
        ];
        assert_eq!(pick(gdk::Key::Cyrillic_ie, &t, 28), gdk::Key::t);
        assert_eq!(pick(gdk::Key::Cyrillic_IE, &t, 28), gdk::Key::t);
        let z = [
            gdk::Key::Cyrillic_ya,
            gdk::Key::Cyrillic_YA,
            gdk::Key::y,
            gdk::Key::Y,
        ];
        assert_eq!(pick(gdk::Key::Cyrillic_ya, &z, 52), gdk::Key::y);
        let bracket = [gdk::Key::Cyrillic_ha, gdk::Key::bracketleft];
        assert_eq!(
            pick(gdk::Key::Cyrillic_ha, &bracket, 34),
            gdk::Key::bracketleft
        );
    }

    #[test]
    fn single_layouts_fall_back_to_the_key_position() {
        let only = [gdk::Key::Cyrillic_ie, gdk::Key::Cyrillic_IE];
        assert_eq!(pick(gdk::Key::Cyrillic_ie, &only, 28), gdk::Key::t);
        assert_eq!(pick(gdk::Key::Cyrillic_IE, &[], 28), gdk::Key::t);
        assert_eq!(pick(gdk::Key::Greek_rho, &[], 27), gdk::Key::r);
        assert_eq!(pick(gdk::Key::Arabic_sheen, &[], 38), gdk::Key::a);
        assert_eq!(pick(gdk::Key::Cyrillic_ha, &[], 34), gdk::Key::bracketleft);
        assert_eq!(pick(gdk::Key::gbreve, &[], 34), gdk::Key::bracketleft);
        assert_eq!(pick(gdk::Key::Cyrillic_ie, &[], 200), gdk::Key::Cyrillic_ie);
    }

    #[test]
    fn positions_follow_the_us_layout() {
        assert_eq!(qwerty(10).and_then(|k| k.to_unicode()), Some('1'));
        assert_eq!(qwerty(19).and_then(|k| k.to_unicode()), Some('0'));
        assert_eq!(qwerty(21).and_then(|k| k.to_unicode()), Some('='));
        assert_eq!(qwerty(24).and_then(|k| k.to_unicode()), Some('q'));
        assert_eq!(qwerty(35).and_then(|k| k.to_unicode()), Some(']'));
        assert_eq!(qwerty(38).and_then(|k| k.to_unicode()), Some('a'));
        assert_eq!(qwerty(49).and_then(|k| k.to_unicode()), Some('`'));
        assert_eq!(qwerty(51).and_then(|k| k.to_unicode()), Some('\\'));
        assert_eq!(qwerty(52).and_then(|k| k.to_unicode()), Some('z'));
        assert_eq!(qwerty(61).and_then(|k| k.to_unicode()), Some('/'));
        for none in [9, 22, 23, 36, 37, 50, 62, 65] {
            assert_eq!(qwerty(none), None);
        }
    }
}
