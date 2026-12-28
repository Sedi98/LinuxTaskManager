//! The language of the interface.
//!
//! Text is written in English in the code and looked up when it is shown: `tr("Processes")`, or
//! `tf!("End “{title}”?", title)` when something has to be filled in. Every other language is a file
//! in `locales/` with a translation for each of them. Names that are saved, compared or used as ids
//! stay in English; a table of them, like the columns, is looked up where it is drawn.

use gpui_kit::component;
use rust_i18n::Backend;
use std::{
    borrow::Cow,
    collections::HashMap,
    fmt::{Display, Write as _},
    sync::{LazyLock, atomic::{AtomicUsize, Ordering}},
};

type Catalog = HashMap<&'static str, &'static str>;

static CURRENT: AtomicUsize = AtomicUsize::new(0);

fn parse(text: &'static str) -> Catalog {
    let all: HashMap<String, String> = serde_json::from_str(text).expect("bundled translations are valid");
    // They are needed for as long as the program runs.
    let keep = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
    all.into_iter().map(|(english, other)| (keep(english), keep(other))).collect()
}

/// English, which the code is written in, and a file in `locales/` for each of the others:
/// its variant, its code, which names the file and the setting and so can't change, and what it calls itself.
macro_rules! languages {
    ($($variant:ident $code:literal $name:literal,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Language {
            English,
            $($variant,)*
        }

        impl Language {
            pub const ALL: [Self; [Self::English, $(Self::$variant),*].len()] = [Self::English, $(Self::$variant),*];

            /// What the language calls itself, so that everyone finds their own.
            pub fn name(self) -> &'static str {
                match self {
                    Self::English => "English",
                    $(Self::$variant => $name,)*
                }
            }

            pub fn code(self) -> &'static str {
                match self {
                    Self::English => "en",
                    $(Self::$variant => $code,)*
                }
            }

            /// The file in `locales/`. English has none, as it is what the code says.
            fn file(self) -> Option<&'static str> {
                match self {
                    Self::English => None,
                    $(Self::$variant => Some(include_str!(concat!("../locales/", $code, ".json"))),)*
                }
            }

            /// The translations, read once and kept for good: only ever ask for the language in use.
            fn catalog(self) -> Option<&'static Catalog> {
                match self {
                    Self::English => None,
                    $(Self::$variant => {
                        static CATALOG: LazyLock<Catalog> =
                            LazyLock::new(|| parse(Language::$variant.file().unwrap_or_default()));
                        Some(&CATALOG)
                    })*
                }
            }
        }
    };
}

languages! {
    Arabic "ar" "العربية",
    Azerbaijani "az" "Azərbaycanca",
    German "de" "Deutsch",
    Spanish "es" "Español",
    French "fr" "Français",
    Hindi "hi" "हिन्दी",
    Indonesian "id" "Bahasa Indonesia",
    Italian "it" "Italiano",
    Japanese "ja" "日本語",
    Korean "ko" "한국어",
    Dutch "nl" "Nederlands",
    Polish "pl" "Polski",
    Portuguese "pt" "Português",
    Russian "ru" "Русский",
    Thai "th" "ไทย",
    Turkish "tr" "Türkçe",
    Ukrainian "uk" "Українська",
    Vietnamese "vi" "Tiếng Việt",
    SimplifiedChinese "zh-CN" "简体中文",
    TraditionalChinese "zh-TW" "繁體中文",
}

impl Language {
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.code() == code)
    }

    fn get(self, english: &'static str) -> &'static str {
        let Some(catalog) = self.catalog() else { return plain(english) };
        catalog.get(english).copied().unwrap_or_else(|| {
            // A unit test finds most of these before anybody sees them.
            #[cfg(debug_assertions)]
            eprintln!("No translation: {english}");
            plain(english)
        })
    }

    /// Its translations, read for this once: `catalog` would keep them.
    fn read(self) -> Option<HashMap<String, String>> {
        Some(serde_json::from_str(self.file()?).expect("bundled translations are valid"))
    }

    /// The first language that the user's session asks for and that is here.
    fn of_system(var: impl Fn(&str) -> Option<String>) -> Self {
        let set = |name| var(name).filter(|v| !v.is_empty());
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(set).unwrap_or_default();
        // Without a language of its own the session wants none of the others either, as in gettext.
        if matches!(locale.split('.').next(), Some("" | "C" | "POSIX")) {
            return Self::English;
        }
        let wanted = set("LANGUAGE").unwrap_or(locale);
        wanted.split(':').find_map(Self::of_locale).unwrap_or(Self::English)
    }

    /// The language of a locale such as `de_AT.UTF-8`.
    fn of_locale(locale: &str) -> Option<Self> {
        let mut parts = locale.split(['.', '@']).next()?.split(['_', '-']);
        match parts.next()? {
            // Chinese is written in two ways. The script says which, and without one the country does.
            "zh" => {
                let rest: Vec<_> = parts.collect();
                let traditional = !rest.contains(&"Hans") && rest.iter().any(|p| matches!(*p, "Hant" | "TW" | "HK" | "MO"));
                Some(if traditional { Self::TraditionalChinese } else { Self::SimplifiedChinese })
            }
            // The old code of Indonesian, which some systems still use.
            "in" => Some(Self::Indonesian),
            code => Self::from_code(code),
        }
    }
}

/// English text without the note that tells two meanings apart.
fn plain(english: &'static str) -> &'static str {
    english.split_once('|').map_or(english, |(_, text)| text)
}

/// Changes the language of everything drawn from now on. `None` follows the system.
pub fn set(chosen: Option<Language>) {
    // Tests look for English text, on any computer.
    let system = || if cfg!(test) { Language::English } else { Language::of_system(|name| std::env::var(name).ok()) };
    let language = chosen.unwrap_or_else(system);
    CURRENT.store(language as usize, Ordering::Relaxed);
    component::set_locale(language.code());
}

pub fn current() -> Language {
    Language::ALL[CURRENT.load(Ordering::Relaxed)]
}

/// Teaches the component library, which has menus and buttons of its own, the languages it lacks.
/// It can be called only once.
pub fn extend_components() {
    component::_rust_i18n_extend(&Components, COMPONENTS);
}

/// `english` in the current language. A word with two meanings that other languages keep apart
/// begins with a note: `tr("engine|Copy")` is shown as "Copy" in English.
pub fn tr(english: &'static str) -> &'static str {
    current().get(english)
}

/// A text in every language.
pub fn every(english: &'static str) -> Vec<String> {
    let other = |l: Language| l.read().and_then(|mut all| all.remove(english));
    Language::ALL.into_iter().map(|l| other(l).unwrap_or_else(|| plain(english).into())).collect()
}

/// Marks an English text that is looked up later, so that the test finds it.
pub const fn mark(english: &'static str) -> &'static str {
    english
}

/// A line of a `.desktop` file, with one more for every other language.
pub fn entry_lines(english: &'static str, key: &str) -> String {
    // Desktop entries write `zh_CN`, as locales do.
    let other = |l: Language| Some(format!("{key}[{}]={}\n", l.code().replace('-', "_"), l.read()?.get(english)?));
    format!("{key}={english}\n") + &Language::ALL.into_iter().filter_map(other).collect::<String>()
}

/// Fills the `{names}` in a text. Use it through `tf!`.
pub fn fill(template: &str, values: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(template.len() + 32);
    let mut rest = template;
    // What is filled in isn't looked at again: it can be a window's title, with braces of its own.
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        let Some((name, after)) = after.split_once('}') else {
            rest = after;
            break;
        };
        if let Some((_, value)) = values.iter().find(|v| v.0 == name) {
            write!(out, "{value}").ok();
        }
        rest = after;
    }
    out + rest
}

/// Like `format!`, but translated: `tf!("{count} of {total}", count, total = all.len())`.
macro_rules! tf {
    ($english:literal $(, $name:ident $(= $value:expr)?)* $(,)?) => {
        $crate::lang::fill($crate::lang::tr($english), &[
            $((stringify!($name), &$crate::lang::tf!(@ $name $($value)?) as &dyn std::fmt::Display)),*
        ])
    };
    (@ $name:ident) => { $name };
    (@ $name:ident $value:expr) => { $value };
}
pub(crate) use tf;

/// Text as searches compare it. The two letters i of Azerbaijani count as one: people type either,
/// and the capital İ would otherwise become two characters.
pub fn fold(text: &str) -> String {
    text.to_lowercase().chars().filter(|c| *c != '\u{307}').map(|c| if c == 'ı' { 'i' } else { c }).collect()
}

const COMPONENTS: &str = "gpui_component";

struct Components;

impl Backend for Components {
    fn available_locales(&self) -> Vec<Cow<'_, str>> {
        Language::ALL.into_iter().filter(|l| l.file().is_some()).map(|l| l.code().into()).collect()
    }

    fn translate(&self, locale: &str, key: &str) -> Option<Cow<'_, str>> {
        Language::from_code(locale)?.catalog()?.get(key).map(|text| (*text).into())
    }

    fn messages_for_locale(&self, locale: &str) -> Option<Vec<(Cow<'_, str>, Cow<'_, str>)>> {
        let own = Language::from_code(locale)?.read()?.into_iter().filter(|(key, _)| key.starts_with(COMPONENTS));
        Some(own.map(|(key, text)| (key.into(), text.into())).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{rows, shell::Page};
    use std::{collections::BTreeSet, fs, path::Path};

    /// Every text that is given to `tr` and `tf!` in the code, and those in tables.
    fn used() -> BTreeSet<String> {
        let mut all = BTreeSet::new();
        for file in fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("src")).unwrap() {
            let path = file.unwrap().path();
            if path.ends_with("lang.rs") {
                continue;
            }
            let code = fs::read_to_string(path).unwrap();
            for start in ["tr(", "tf!(", "word(", "mark(", "entry_lines("] {
                for (at, _) in code.match_indices(start) {
                    // Not the end of a longer name.
                    if code[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                        continue;
                    }
                    let Some(text) = code[at + start.len()..].trim_start().strip_prefix('"') else { continue };
                    all.insert(literal(text));
                }
            }
        }
        let tables = Page::ALL.into_iter().chain(Page::RESOURCES);
        for page in tables {
            all.extend([page.title().to_string(), page.name().to_string()]);
            all.extend(rows::columns(page).iter().map(|c| c.name.to_string()));
        }
        all.extend(crate::settings::Appearance::ALL.map(|a| a.1.to_string()));
        all.extend(crate::settings::INTERVALS.map(|i| i.1.to_string()));
        all.extend(crate::settings::MINIMIZED_INTERVALS.map(|i| i.1.to_string()));
        all.extend(crate::commands::PRIORITIES.map(|p| p.1.to_string()));
        all.insert(crate::commands::REALTIME.into());
        all
    }

    /// The text up to the closing quote, as the compiler reads it.
    fn literal(code: &str) -> String {
        let (mut out, mut chars) = (String::new(), code.chars().peekable());
        while let Some(c) = chars.next() {
            match c {
                '"' => break,
                '\\' => match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('\n') => while chars.next_if(|c| c.is_whitespace()).is_some() {},
                    Some(c) => out.push(c),
                    None => break,
                },
                c => out.push(c),
            }
        }
        out
    }

    fn blanks(text: &str) -> BTreeSet<&str> {
        text.split('{').skip(1).filter_map(|t| t.split_once('}')).map(|t| t.0).collect()
    }

    #[test]
    fn every_text_is_translated() {
        let used = used();
        assert!(used.len() > 400, "the search finds the texts: {}", used.len());
        // The component library's texts are found by no search here, so all must have the same.
        let components = |catalog: &'static Catalog| {
            catalog.keys().copied().filter(|t| t.starts_with(COMPONENTS)).collect::<BTreeSet<_>>()
        };
        let expected = components(Language::Azerbaijani.catalog().unwrap());
        for language in Language::ALL {
            let Some(catalog) = language.catalog() else { continue };
            assert_eq!(components(catalog), expected, "{}", language.code());
            let missing: Vec<_> = used.iter().filter(|t| !catalog.contains_key(t.as_str())).collect();
            assert!(missing.is_empty(), "missing in {}: {missing:#?}", language.code());
            let unused: Vec<_> =
                catalog.keys().filter(|t| !t.starts_with(COMPONENTS) && !used.contains(**t)).collect();
            assert!(unused.is_empty(), "not used any more in {}: {unused:#?}", language.code());
            for (english, other) in catalog {
                assert!(!other.trim().is_empty(), "{english}");
                // What the component library has is found by a name, not by its English text.
                if !english.starts_with(COMPONENTS) {
                    assert_eq!(blanks(english), blanks(other), "{english}");
                }
            }
        }
    }

    #[test]
    fn fills_blanks_once() {
        let (title, n) = ("{n} of {title}", 3);
        assert_eq!(tf!("“{title}” · {n}!", title, n), "“{n} of {title}” · 3!");
        assert_eq!(fill("{b}, {a}", &[("a", &1), ("b", &2)]), "2, 1");
        assert_eq!(tr("engine|Copy"), "Copy");
        assert_eq!(Language::Azerbaijani.get("Processes"), "Proseslər");
    }

    #[test]
    fn a_text_in_every_language() {
        let all = every("Processes");
        assert_eq!(all.len(), Language::ALL.len());
        assert_eq!([&all[0], &all[Language::Azerbaijani as usize]], ["Processes", "Proseslər"]);
        assert!(entry_lines("Task Manager", "Name").lines().count() == Language::ALL.len());
    }

    #[test]
    fn follows_the_system() {
        let system = |vars: &[(&str, &str)]| {
            Language::of_system(|name| vars.iter().find(|v| v.0 == name).map(|v| v.1.to_string()))
        };
        assert_eq!(system(&[]), Language::English);
        assert_eq!(system(&[("LANG", "az_AZ")]), Language::Azerbaijani);
        assert_eq!(system(&[("LANG", "az_AZ"), ("LC_MESSAGES", "en_US.UTF-8")]), Language::English);
        assert_eq!(system(&[("LANG", "sv_SE.UTF-8"), ("LANGUAGE", "sv:az:en")]), Language::Azerbaijani);
        assert_eq!(system(&[("LANG", "az_AZ"), ("LC_ALL", "C.UTF-8")]), Language::English);
        assert_eq!(system(&[("LANG", "aztec")]), Language::English);
        assert_eq!(system(&[("LANG", "pt_BR.UTF-8")]), Language::Portuguese);
        assert_eq!(system(&[("LANG", "in_ID")]), Language::Indonesian);
        for locale in ["zh_CN.UTF-8", "zh_SG", "zh", "zh_Hans_HK"] {
            assert_eq!(system(&[("LANG", locale)]), Language::SimplifiedChinese, "{locale}");
        }
        for locale in ["zh_TW.UTF-8", "zh_HK", "zh-Hant", "zh_MO@stroke"] {
            assert_eq!(system(&[("LANG", locale)]), Language::TraditionalChinese, "{locale}");
        }
    }

    #[test]
    fn languages_are_found_by_place_and_code() {
        for language in Language::ALL {
            // `tr` finds the current one by its place in `ALL`.
            assert_eq!(Language::ALL[language as usize], language);
            assert_eq!(Language::from_code(language.code()), Some(language));
        }
    }

    #[test]
    fn searches_ignore_the_dots_of_i() {
        assert_eq!([fold("İşləyir"), fold("IŞIQ"), fold("işıq")], ["işləyir", "işiq", "işiq"]);
    }
}
