//! Localization with Project Fluent. Locale files live in `locales/<lang>/`
//! at the repository root and are embedded at build time. Only English
//! ships today; adding a language means adding a folder and a line in
//! [`EMBEDDED`].
//!
//! The settings UI fetches the same `.ftl` sources through the API, so
//! there is one set of strings for CLI, API and UI.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use fluent_bundle::concurrent::FluentBundle;
use fluent_bundle::{FluentArgs, FluentResource, FluentValue};
use unic_langid::LanguageIdentifier;

/// `(locale, file name, source)` for every embedded file.
const EMBEDDED: &[(&str, &str, &str)] = &[
    ("en", "cli.ftl", include_str!("../../../locales/en/cli.ftl")),
    (
        "en",
        "engine.ftl",
        include_str!("../../../locales/en/engine.ftl"),
    ),
    ("en", "ui.ftl", include_str!("../../../locales/en/ui.ftl")),
];

pub const FALLBACK: &str = "en";

pub struct I18n {
    bundles: BTreeMap<String, FluentBundle<FluentResource>>,
    default: String,
}

impl I18n {
    pub fn new(default_locale: &str) -> Self {
        let mut bundles: BTreeMap<String, FluentBundle<FluentResource>> = BTreeMap::new();
        for (locale, name, src) in EMBEDDED {
            let lang: LanguageIdentifier = match locale.parse() {
                Ok(l) => l,
                Err(_) => continue,
            };
            let bundle = bundles.entry(locale.to_string()).or_insert_with(|| {
                let mut b = FluentBundle::new_concurrent(vec![lang]);
                // Unicode isolation marks break terminal output.
                b.set_use_isolating(false);
                b
            });
            let res = match FluentResource::try_new(src.to_string()) {
                Ok(r) => r,
                Err((r, errs)) => {
                    eprintln!("i18n: {} errors in {locale}/{name}", errs.len());
                    r
                }
            };
            if let Err(errs) = bundle.add_resource(res) {
                eprintln!("i18n: {} duplicate keys in {locale}/{name}", errs.len());
            }
        }
        let default = if bundles.contains_key(default_locale) {
            default_locale.to_string()
        } else {
            FALLBACK.to_string()
        };
        Self { bundles, default }
    }

    pub fn default_locale(&self) -> &str {
        &self.default
    }

    pub fn locales(&self) -> Vec<String> {
        self.bundles.keys().cloned().collect()
    }

    /// Picks the best supported locale for a tag like `en-GB`.
    pub fn negotiate(&self, wanted: Option<&str>) -> &str {
        if let Some(w) = wanted {
            let w = w.trim().to_ascii_lowercase();
            if let Some((k, _)) = self.bundles.get_key_value(&w) {
                return k;
            }
            let base = w.split(['-', '_']).next().unwrap_or_default();
            if let Some((k, _)) = self.bundles.get_key_value(base) {
                return k;
            }
        }
        &self.default
    }

    /// Translates `key`. Falls back to English, then to the key itself.
    pub fn t(&self, locale: Option<&str>, key: &str) -> String {
        self.format(locale, key, None)
    }

    pub fn t_args(&self, locale: Option<&str>, key: &str, args: &[(&str, &str)]) -> String {
        let mut fa = FluentArgs::new();
        for (k, v) in args {
            fa.set(*k, FluentValue::from(v.to_string()));
        }
        self.format(locale, key, Some(&fa))
    }

    fn format(&self, locale: Option<&str>, key: &str, args: Option<&FluentArgs<'_>>) -> String {
        let loc = self.negotiate(locale).to_string();
        for l in [loc.as_str(), FALLBACK] {
            let Some(bundle) = self.bundles.get(l) else {
                continue;
            };
            let Some(msg) = bundle.get_message(key) else {
                continue;
            };
            let Some(pattern) = msg.value() else {
                continue;
            };
            let mut errors = Vec::new();
            return bundle
                .format_pattern(pattern, args, &mut errors)
                .into_owned();
        }
        key.to_string()
    }

    /// Raw `.ftl` sources for a locale, concatenated. Served to the UI.
    pub fn source(&self, locale: &str) -> Option<String> {
        let loc = self.negotiate(Some(locale));
        let parts: Vec<&str> = EMBEDDED
            .iter()
            .filter(|(l, _, _)| *l == loc)
            .map(|(_, _, s)| *s)
            .collect();
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("\n"))
        }
    }
}

static GLOBAL: OnceLock<I18n> = OnceLock::new();

/// Sets the process-wide default locale. Only the first call has an effect.
pub fn init(default_locale: &str) -> &'static I18n {
    GLOBAL.get_or_init(|| I18n::new(default_locale))
}

pub fn global() -> &'static I18n {
    GLOBAL.get_or_init(|| I18n::new(FALLBACK))
}

/// Translates with the global default locale.
pub fn t(key: &str) -> String {
    global().t(None, key)
}

/// Translates with arguments, e.g. `ta("cli-user-added", &[("name", "Ana")])`.
pub fn ta(key: &str, args: &[(&str, &str)]) -> String {
    global().t_args(None, key, args)
}
