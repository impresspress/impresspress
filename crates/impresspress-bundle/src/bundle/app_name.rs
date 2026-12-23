//! The app's name: `[app] name` in `impresspress.toml`,
//! [`super::AppConfig::app_name`] here. A bundle that is given none takes the
//! base name of its wasm-pack pair, and [`super::run`] checks that one too.
//!
//! The name is for whoever builds the app or reads its console, not for its
//! visitors, who see [`super::AppConfig::app_title`]. `sw.js.tmpl` and
//! `loader.js.tmpl` put it, inside a JavaScript string, at the start of every
//! console line they write.
//!
//! # What a valid name is
//!
//! One or more ASCII letters, digits, `-`, `_` or `.`, as in the name of a
//! package. Every one of them stands for itself in a JavaScript string, so
//! the scripts are rendered with the name as it is written.

/// A valid app name — see the module docs. Constructed only by
/// [`AppName::parse`], so a value of this type is always one the bundler can
/// render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppName(String);

/// The characters an app name may carry besides ASCII letters and digits.
const ALLOWED_PUNCTUATION: &str = "-_.";

impl AppName {
    /// `value` as an app name, or why it is not one.
    pub fn parse(value: &str) -> Result<Self, InvalidAppName> {
        let refuse = |reason: String| {
            Err(InvalidAppName {
                value: value.to_string(),
                reason,
            })
        };
        if value.is_empty() {
            return refuse("is empty".to_string());
        }
        if let Some(c) = value
            .chars()
            .find(|c| !(c.is_ascii_alphanumeric() || ALLOWED_PUNCTUATION.contains(*c)))
        {
            return refuse(format!(
                "contains {c:?}; use ASCII letters, digits, `-`, `_` and `.`"
            ));
        }
        Ok(Self(value.to_string()))
    }

    /// The name, as `sw.js` and `loader.js` are rendered with it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for AppName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A value refused by [`AppName::parse`]: the value, and why. Displays as
/// `name "<value>" <reason>`, naming the field, so a reader of a
/// configuration error knows which setting to change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidAppName {
    value: String,
    reason: String,
}

impl std::fmt::Display for InvalidAppName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "name {:?} {}", self.value, self.reason)
    }
}

impl std::error::Error for InvalidAppName {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_kept_as_written() {
        for value in [
            "impresspress-web",
            "gizza_ai",
            "shop.example",
            "X2",
            "7",
            "-",
        ] {
            assert_eq!(AppName::parse(value).unwrap().as_str(), value);
        }
    }

    #[test]
    fn any_other_character_is_refused() {
        for value in [
            "Joe's shop",
            "my shop",
            "a/b",
            "a\\b",
            "a\"b",
            "a`b",
            "a\nb",
            "caf\u{e9}",
        ] {
            let refused = AppName::parse(value).expect_err(value).to_string();
            assert!(
                refused.starts_with(&format!("name {value:?} contains ")),
                "{refused}"
            );
        }
    }

    #[test]
    fn the_refusal_names_the_field_and_the_value() {
        assert_eq!(
            AppName::parse("Joe's").unwrap_err().to_string(),
            r#"name "Joe's" contains '\''; use ASCII letters, digits, `-`, `_` and `.`"#
        );
        assert_eq!(
            AppName::parse("").unwrap_err().to_string(),
            r#"name "" is empty"#
        );
    }
}
