//! The language of the app's own words. The code says everything in English;
//! `tr` and `trf` look the sentence up in the table of the chosen language and
//! fall back to the English. A new language is one more table.
//!
//! Only for what people read. What goes to a model or a log stays English.

mod zh_hant;

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Lang {
    English,
    TraditionalChinese,
}

static LANG: AtomicU8 = AtomicU8::new(Lang::English as u8);

/// The language for a BCP-47 code or a Unix locale ("zh-Hant-TW", "zh_TW.UTF-8").
fn pick(code: &str) -> Lang {
    let c = code.to_lowercase().replace('_', "-");
    let c = c.split('.').next().unwrap_or("");
    let hant = c.starts_with("zh-hant") || ["zh-tw", "zh-hk", "zh-mo"].iter().any(|p| c.starts_with(p));
    if hant { Lang::TraditionalChinese } else { Lang::English }
}

/// Follow `VARVIS_LANG`, else the system's first language.
pub fn init() {
    let code = std::env::var("VARVIS_LANG").ok().filter(|l| !l.is_empty()).or_else(system).unwrap_or_default();
    LANG.store(pick(&code) as u8, Ordering::Relaxed);
}

#[cfg(target_os = "macos")]
fn system() -> Option<String> {
    objc2_foundation::NSLocale::preferredLanguages().firstObject().map(|l| l.to_string())
}

#[cfg(not(target_os = "macos"))]
fn system() -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|v| std::env::var(v).ok().filter(|l| !l.is_empty()))
}

pub fn lang() -> Lang {
    if LANG.load(Ordering::Relaxed) == Lang::TraditionalChinese as u8 { Lang::TraditionalChinese } else { Lang::English }
}

fn find(lang: Lang, english: &str) -> Option<&'static str> {
    static ZH: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    match lang {
        Lang::English => None,
        Lang::TraditionalChinese => ZH.get_or_init(|| zh_hant::TABLE.iter().copied().collect()).get(english).copied(),
    }
}

/// `english` in the app's language.
pub fn tr(english: &'static str) -> &'static str {
    find(lang(), english).unwrap_or(english)
}

/// `tr` with values for its placeholders.
pub fn trf(english: &'static str, values: &[&dyn Display]) -> String {
    fill(tr(english), values)
}

/// Put `values` into `{}` (in order) and `{0}`, `{1}`… (by position). What
/// a value contains is never taken as a placeholder.
fn fill(template: &str, values: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(template.len() + 32);
    let (mut rest, mut next) = (template, 0);
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let Some(len) = rest[open..].find('}') else { break };
        let name = &rest[open + 1..open + len];
        let at = if name.is_empty() {
            next += 1;
            Some(next - 1)
        } else {
            name.parse::<usize>().ok()
        };
        match at.and_then(|i| values.get(i)) {
            Some(v) => out.push_str(&v.to_string()),
            None => out.push_str(&rest[open..=open + len]),
        }
        rest = &rest[open + len + 1..];
    }
    out.push_str(rest);
    out
}

/// A page with its `[[English]]` marks replaced.
pub fn page(html: &'static str) -> String {
    page_in(lang(), html)
}

fn page_in(lang: Lang, html: &'static str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(open) = rest.find("[[") {
        let Some(len) = rest[open..].find("]]") else { break };
        out.push_str(&rest[..open]);
        let english = &rest[open + 2..open + len];
        out.push_str(find(lang, english).unwrap_or(english));
        rest = &rest[open + len + 2..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_are_told_apart() {
        for c in ["zh-Hant-TW", "zh_TW.UTF-8", "zh-HK", "ZH-tw"] {
            assert_eq!(pick(c), Lang::TraditionalChinese, "{c}");
        }
        for c in ["en-US", "zh-Hans-CN", "ja-JP", "", "C"] {
            assert_eq!(pick(c), Lang::English, "{c}");
        }
    }

    #[test]
    fn values_go_where_the_translation_puts_them() {
        assert_eq!(fill("{} of {}", &[&1, &"b"]), "1 of b");
        assert_eq!(fill("{1}的{0}", &[&"x", &"y"]), "y的x");
        assert_eq!(fill("typed {}, then {}", &[&"{0}", &"{}"]), "typed {0}, then {}");
    }

    /// Placeholders a sentence uses, as positions.
    fn places(s: &str) -> Vec<usize> {
        let mut next = 0;
        let mut v: Vec<usize> = s
            .split('{')
            .skip(1)
            .filter_map(|p| p.split_once('}'))
            .filter_map(|(n, _)| if n.is_empty() { next += 1; Some(next - 1) } else { n.parse().ok() })
            .collect();
        v.sort();
        v
    }

    #[test]
    fn the_table_is_sound() {
        let mut seen = std::collections::HashSet::new();
        for (en, zh) in zh_hant::TABLE {
            assert!(seen.insert(en), "twice: {en}");
            let (have, may) = (places(zh), places(en));
            assert!(have.iter().all(|p| may.contains(p)), "{en} -> {zh}");
        }
    }

    /// Every sentence the code or the phone page asks for is in the table.
    #[test]
    fn nothing_shown_is_left_untranslated() {
        fn files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() { files(&p, out) } else { out.push(p) }
            }
        }
        let mut all = Vec::new();
        files(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut all);
        let call = regex_lite();
        let mut missing = Vec::new();
        for p in all.iter().filter(|p| p.extension().is_some_and(|e| e == "rs") && !p.ends_with("i18n.rs")) {
            let src = std::fs::read_to_string(p).unwrap();
            let src = src.split("#[cfg(test)]\nmod tests").next().unwrap();
            for key in call(src) {
                if find(Lang::TraditionalChinese, &key).is_none() {
                    missing.push(format!("{}: {key}", p.display()));
                }
            }
        }
        let page = include_str!("phone.html");
        for part in page.split("[[").skip(1) {
            let key = part.split("]]").next().unwrap();
            match find(Lang::TraditionalChinese, key) {
                None => missing.push(format!("phone.html: {key}")),
                // It lands in HTML text, attributes and JavaScript strings.
                Some(zh) => assert!(!zh.contains(['"', '\'', '<', '>', '&', '\\']), "{zh}"),
            }
        }
        assert!(missing.is_empty(), "{missing:#?}");
        assert!(!page_in(Lang::TraditionalChinese, page).contains("[["));
    }

    /// The string literals given to `tr(` and `trf(` in a source file.
    fn regex_lite() -> impl Fn(&str) -> Vec<String> {
        |src| {
            let mut out = Vec::new();
            for name in ["tr(", "trf("] {
                for (i, _) in src.match_indices(name) {
                    let before = src[..i].chars().next_back();
                    if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') {
                        continue;
                    }
                    let Some(lit) = src[i + name.len()..].trim_start().strip_prefix('"') else { continue };
                    let mut s = String::new();
                    let mut cs = lit.chars().peekable();
                    while let Some(c) = cs.next() {
                        match c {
                            '"' => break,
                            '\\' => match cs.next().unwrap() {
                                '\n' => while cs.peek().is_some_and(|c| c.is_whitespace()) { cs.next(); },
                                'n' => s.push('\n'),
                                'u' => {
                                    let hex: String = cs.by_ref().skip(1).take_while(|c| *c != '}').collect();
                                    s.push(char::from_u32(u32::from_str_radix(&hex, 16).unwrap()).unwrap());
                                }
                                c => s.push(c),
                            },
                            c => s.push(c),
                        }
                    }
                    out.push(s);
                }
            }
            out
        }
    }
}
