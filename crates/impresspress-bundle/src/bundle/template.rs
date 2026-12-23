use std::{collections::BTreeMap, path::Path};

use anyhow::{bail, Context, Result};

/// Render a template: each `__KEY__` token in it becomes the value `vars` has
/// for `KEY`, and everything else is copied. A value is written as it is,
/// whatever it contains: only the template is searched for tokens. Fails, and
/// writes nothing, at a token `vars` has no value for, so a missed placeholder
/// never reaches the browser.
pub fn render_to_file(
    template_src: &Path,
    out: &Path,
    vars: &BTreeMap<String, String>,
) -> Result<()> {
    let template = std::fs::read_to_string(template_src)
        .with_context(|| format!("reading template {}", template_src.display()))?;
    let mut rendered = String::with_capacity(template.len());
    let mut rest = template.as_str();
    while let Some(start) = rest.find("__") {
        let (text, candidate) = rest.split_at(start);
        rendered.push_str(text);
        if let Some((key, after)) = split_token(candidate) {
            let Some(value) = vars.get(key) else {
                bail!(
                    "unresolved placeholder \"__{key}__\" in {}",
                    template_src.display()
                );
            };
            rendered.push_str(value);
            rest = after;
        } else {
            // This underscore is text. The next one may start a token.
            rendered.push('_');
            rest = &candidate[1..];
        }
    }
    rendered.push_str(rest);
    std::fs::write(out, rendered).with_context(|| format!("writing {}", out.display()))?;
    Ok(())
}

/// The key of the `__KEY__` token that `text` starts with, and what follows the
/// token. `None` if `text` does not start with one.
///
/// A key is ASCII upper-case letters, digits and single underscores, the first
/// of them a letter or a digit. So `__wbg_init__`, as minified JavaScript has
/// it, is no token, and neither is a line of underscores.
fn split_token(text: &str) -> Option<(&str, &str)> {
    let (key, after) = text.strip_prefix("__")?.split_once("__")?;
    let is_key = key.starts_with(|c: char| c != '_')
        && key
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    is_key.then_some((key, after))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &Path, body: &str) {
        std::fs::write(p, body).unwrap();
    }

    #[test]
    fn substitutes_known_placeholders() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("in.tmpl");
        let out = tmp.path().join("out");
        write(
            &src,
            "import x from '__WASM_JS__';\n// build: __BUILD_ID__\n",
        );
        let mut vars = BTreeMap::new();
        vars.insert("WASM_JS".into(), "/impresspress_web-abcd1234.js".into());
        vars.insert("BUILD_ID".into(), "abcd1234".into());
        render_to_file(&src, &out, &vars).unwrap();
        let body = std::fs::read_to_string(&out).unwrap();
        assert_eq!(
            body,
            "import x from '/impresspress_web-abcd1234.js';\n// build: abcd1234\n"
        );
    }

    #[test]
    fn fails_on_unresolved_placeholder() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("in.tmpl");
        let out = tmp.path().join("out");
        write(&src, "x = __MISSING__;");
        let err = render_to_file(&src, &out, &BTreeMap::new()).unwrap_err();
        assert!(err.to_string().contains("__MISSING__"), "got: {err}");
    }

    #[test]
    fn ignores_minified_double_underscores() {
        // Minified JS sometimes has __wbg_foo__ (mixed case) — shouldn't trigger.
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("in.tmpl");
        let out = tmp.path().join("out");
        write(&src, "function __wbg_init__() {}");
        render_to_file(&src, &out, &BTreeMap::new()).unwrap();
    }

    /// `template`, rendered with `vars`.
    fn render(template: &str, vars: &[(&str, &str)]) -> Result<String> {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("in.tmpl");
        let out = tmp.path().join("out");
        write(&src, template);
        let vars = vars
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        render_to_file(&src, &out, &vars)?;
        Ok(std::fs::read_to_string(&out).unwrap())
    }

    #[test]
    fn a_value_with_another_variables_token_is_written_as_it_is() {
        let vars = [("APP_NAME", "my__SANDBOX__app"), ("SANDBOX", "none")];
        assert_eq!(
            render("__APP_NAME__ in __SANDBOX__", &vars).unwrap(),
            "my__SANDBOX__app in none"
        );
    }

    #[test]
    fn a_value_with_an_unknown_token_is_written_as_it_is() {
        let vars = [("APP_NAME", "MY__APP__1")];
        assert_eq!(render("[__APP_NAME__]", &vars).unwrap(), "[MY__APP__1]");
    }

    #[test]
    fn a_token_right_after_another_is_rendered() {
        let vars = [("A", "a"), ("B", "b")];
        assert_eq!(render("__A____B__", &vars).unwrap(), "ab");
    }

    #[test]
    fn underscores_that_are_not_part_of_a_token_are_copied() {
        for (template, expected) in [
            ("___A___", "_a_"),
            ("__wbg_init__A__", "__wbg_inita"),
            ("// ________", "// ________"),
        ] {
            assert_eq!(render(template, &[("A", "a")]).unwrap(), expected);
        }
    }
}
