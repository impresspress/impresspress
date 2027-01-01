//! The example site a sandbox of pages starts with
//! (`examples/pages-sandbox/seeds/bakery/`) is a site of pages itself.
//!
//! A sandbox imports its own seed under the workspace's general limits, so
//! nothing at run time holds the example to what the sandbox keeps. This does,
//! with the rules themselves (`pages_site`).

use std::{fs, path::Path};

use impresspress_core::pages_site::{self, Limits};

fn seed_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/pages-sandbox/seeds/bakery")
}

/// Every file of the example, as its path in the workspace and its bytes.
fn site() -> Vec<(String, Vec<u8>)> {
    fn walk(dir: &Path, prefix: &str, found: &mut Vec<(String, Vec<u8>)>) {
        for entry in fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
            let path = entry.expect("an entry").path();
            let name = path.file_name().expect("a name").to_string_lossy();
            let name = format!("{prefix}/{name}");
            if path.is_dir() {
                walk(&path, &name, found);
            } else {
                found.push((name, fs::read(&path).expect("a file")));
            }
        }
    }
    let mut found = Vec::new();
    walk(&seed_dir().join("site"), "site", &mut found);
    assert!(!found.is_empty());
    found
}

/// The pages of the example, as text.
fn pages() -> Vec<(String, String)> {
    let pages: Vec<_> = site()
        .into_iter()
        .filter(|(path, _)| path.ends_with(".html"))
        .map(|(path, bytes)| (path, String::from_utf8(bytes).expect("UTF-8")))
        .collect();
    assert_eq!(pages.len(), 3);
    pages
}

#[test]
fn the_example_is_a_site_of_pages() {
    let site = site();
    let files = site.iter().map(|(path, bytes)| {
        let path = path.strip_prefix("site/").expect("a file of the site");
        (path, bytes.len() as u64)
    });
    assert_eq!(
        pages_site::refusals(&Limits::STANDARD, files),
        Vec::<String>::new()
    );
    let total: usize = site.iter().map(|(_, bytes)| bytes.len()).sum();
    // Every new visitor waits for it.
    assert!(total < 100 * 1024, "{total} bytes");
}

#[test]
fn the_example_carries_the_form_and_no_script_of_its_own() {
    let mut forms = Vec::new();
    for (path, html) in pages() {
        for script in html.split("<script").skip(1) {
            let tag = script.split('>').next().expect("the tag").trim();
            let ours = format!("src=\"{}\" defer", pages_site::CONTACT_FORM_SCRIPT);
            assert!(
                tag == ours || tag == "type=\"application/ld+json\"",
                "{path}: <script {tag}>"
            );
            if tag == ours {
                forms.push(path.clone());
            }
        }
    }
    assert_eq!(forms, ["site/contact.html"]);
    // The two lines, as the guide for writing pages has them.
    let two_lines = include_str!("../src/blocks/dev/templates/pages-reference.md")
        .lines()
        .filter(|line| {
            line.starts_with("<impresspress-contact-form>") || line.starts_with("<script src=")
        })
        .collect::<Vec<_>>();
    assert_eq!(two_lines.len(), 2);
    let contact = fs::read_to_string(seed_dir().join("site/contact.html")).expect("the page");
    for line in two_lines {
        assert!(contact.contains(line), "{line}");
    }
}

/// The downloaded folder opens from a disk, where only an address relative to
/// the page leads anywhere. The form's two are the exception: they need the
/// program, on a disk or not.
#[test]
fn the_pages_point_to_files_of_the_example_by_relative_addresses() {
    for (path, html) in pages() {
        for address in html
            .split("href=\"")
            .skip(1)
            .chain(html.split("src=\"").skip(1))
            .map(|rest| rest.split('"').next().expect("an address"))
        {
            if ["tel:", "mailto:", "/b/contact/form"]
                .iter()
                .any(|start| address.starts_with(start))
            {
                continue;
            }
            assert!(
                seed_dir().join("site").join(address).is_file() && !address.starts_with('/'),
                "{path}: {address}"
            );
        }
    }
}

/// The guide and the file itself say that a change at the top of the styles
/// changes every colour. One further down would stay behind.
#[test]
fn every_colour_of_the_pages_is_at_the_top_of_the_styles() {
    let styles = fs::read_to_string(seed_dir().join("site/styles.css")).expect("the styles");
    let (top, rest) = styles.split_once("\n}\n").expect("a first rule");
    assert!(top.contains(":root {") && top.contains("--background: #"));
    for colour in ["#", "rgb", "hsl", "white", "black"] {
        for line in rest.lines().filter(|line| line.contains(colour)) {
            // `nowrap` is said as `white-space`, which is no colour.
            assert!(line.contains("white-space"), "{line}");
        }
    }
    for (path, html) in pages() {
        assert!(
            !html.contains("<style") && !html.contains("style=\""),
            "{path}"
        );
    }
}

/// What an assistant reads before it is in: the beginning of `/llms.txt`.
fn preamble() -> String {
    fs::read_to_string(seed_dir().join("../llms-preamble.md")).expect("the preamble")
}

/// The limits stand in the instructions in words. The guide after them is also
/// in the answer that has the rules, limits and all, and does not repeat them.
#[test]
fn the_instructions_name_the_limits_once() {
    let words = |text: String| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let instructions = words(preamble());
    let limits = format!(
        "up to {} files, {} KB each, {} MB in all",
        Limits::STANDARD.max_files,
        Limits::STANDARD.max_file_bytes / 1024,
        Limits::STANDARD.max_site_bytes / (1024 * 1024)
    );
    assert_eq!(instructions.matches(&limits).count(), 1, "{limits}");
    let guide = words(fs::read_to_string(seed_dir().join("guide.md")).expect("the guide"));
    assert!(!guide.contains(" KB"), "{guide}");
}

/// Somebody who has nowhere to put a site hears it before it is built. So the
/// question comes before the steps, with what is left to the person.
#[test]
fn the_instructions_begin_with_where_the_site_can_go() {
    let preamble = preamble().split_whitespace().collect::<Vec<_>>().join(" ");
    let at = |part: &str| {
        preamble
            .find(part)
            .unwrap_or_else(|| panic!("{part}: {preamble}"))
    };
    let start = at("## How to start");
    for part in [
        "Ask your user what they have",
        "Say so before you begin",
        "call `site_places`",
        "Never ask for the key",
        "A shop or backend blocks made in the browser cannot go online yet",
        // One that is needed all the same has a way, and it is not this one.
        "The whole ImpressPress program on a server can run a shop, but one made in the browser \
         does not move there.",
        "ask whether they want one all the same, before you open",
    ] {
        assert!(at(part) < start, "{part}");
    }
}

/// The table promises what there is: every place that [`PlaceId`] has, no
/// other, and "Not yet" for whoever has none.
///
/// [`PlaceId`]: impresspress_core::blocks::dev::contracts::PlaceId
#[cfg(feature = "block-dev")]
#[test]
fn the_table_names_only_places_that_exist() {
    use std::collections::BTreeSet;

    use impresspress_core::blocks::dev::{
        contracts::{PlaceId, SiteFacts},
        places::judge,
    };

    // How the cell of a place begins. A new place needs a row.
    let begins = |place: PlaceId| match place {
        PlaceId::OwnServer => "`impresspress site`",
        PlaceId::Download => "Download",
    };
    let facts = SiteFacts {
        files: 1,
        bytes: 1,
        largest_file: 1,
        has_contact_form: true,
        leads_to_contact_form: vec![],
        near_a_limit: vec![],
    };
    let expected: BTreeSet<&str> = judge(facts, None)
        .places
        .into_iter()
        .map(|place| begins(place.place))
        .chain(["Not yet"])
        .collect();

    let preamble = preamble();
    let rows: Vec<Vec<&str>> = preamble
        .lines()
        .filter(|line| line.starts_with('|'))
        .map(|line| line.trim_matches('|').split('|').map(str::trim).collect())
        .collect();
    assert_eq!(rows[0], ["What they want", "Begin", "Goes online"]);
    let rows = &rows[2..];
    assert_eq!(rows.len(), expected.len(), "{rows:?}");
    for begin in &expected {
        assert!(rows.iter().any(|row| row[2].starts_with(begin)), "{begin}");
    }
    for row in rows {
        assert_eq!(row[1], "impresspress.org/build");
    }
}

/// What an agent reads before it is in names the tools it will find there:
/// each of them, and no other.
#[cfg(feature = "block-dev")]
#[test]
fn the_instructions_for_an_agent_name_the_tools_of_a_sandbox_of_pages() {
    use std::collections::BTreeSet;

    use impresspress_core::blocks::dev::{tools::SELECTIONS, Offer};

    let offered: BTreeSet<&str> = SELECTIONS
        .iter()
        .map(|(_, _, _, name, _)| *name)
        .filter(|name| Offer::Pages.offers_tool(name))
        .chain(Offer::Pages.page_tools().iter().copied())
        .collect();
    let preamble = preamble();
    let named: BTreeSet<&str> = preamble
        .split(|c: char| !(c.is_ascii_lowercase() || c == '_'))
        .filter(|word| {
            ["dev_", "shop_", "site_"]
                .iter()
                .any(|kind| word.starts_with(kind))
        })
        // A field of an answer, not a tool.
        .filter(|word| *word != "site_markdown")
        .collect();
    assert_eq!(named, offered);
}
