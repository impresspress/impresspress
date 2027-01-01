//! `GET /b/dev/online` — "Put it online": where the site can go, what works
//! there, what is needed, and the steps.
//!
//! For whoever has the site made, who may never have put one online. What it
//! says about the site and the places is [`places`]'s answer, which an
//! assistant reads too. The rest is how to start `impresspress site` on a
//! computer of their own (`impresspress-server`'s `site::command`) and to hand
//! the site over to it, or to open the downloaded zip there.
//!
//! `assets/online.js` knows which system this browser runs on: it puts the lines
//! for that one first, and says on a phone that a computer is needed. And it
//! hands the site over, with `assets/handover.js`, once somebody presses the
//! button. Nothing else can, and no tool takes the address of a site.
//!
//! Once the site is online from here, or came from there ([`super::project`]), the
//! page begins with that: the next press publishes what was changed since.

use maud::{html, Markup};
use wafer_core::clients::config;
use wafer_run::{context::Context, ConfigVar, InputType, Message, OutputStream, WaferError};

use super::{
    contracts::{PlaceFit, PlaceId, Project, SiteFacts},
    export::Refusal,
    open, page, places, repo, DevShared, ENTER_PATH,
};
use crate::ui::components::{Action, ActionTarget};

/// Where the page is.
pub const PATH: &str = "/b/dev/online";

/// Where its script is.
pub const SCRIPT_PATH: &str = "/b/dev/static/online.js";

/// Where the modules are that the script imports, beside it.
pub const ADDRESS_SCRIPT_PATH: &str = "/b/dev/static/address.js";
pub const HANDOVER_SCRIPT_PATH: &str = "/b/dev/static/handover.js";
pub const UNZIP_SCRIPT_PATH: &str = "/b/dev/static/unzip.js";

/// Where the packages of the released program are.
pub const PROGRAM_URL_KEY: &str = "IMPRESSPRESS__DEV__PROGRAM_URL";
const PROGRAM_URL: &str = "https://github.com/impresspress/impresspress/releases/latest/download";

/// The website with the instructions.
pub const WEBSITE_URL_KEY: &str = "IMPRESSPRESS__DEV__WEBSITE_URL";
const WEBSITE_URL: &str = "https://impresspress.org";

/// Where a site is that somebody started with the lines on this page.
const FIRST_ADDRESS: &str = "http://localhost:8090";

/// The settings of the page.
pub fn config_vars() -> Vec<ConfigVar> {
    vec![
        ConfigVar::new(
            PROGRAM_URL_KEY,
            "Where the packages of the ImpressPress program are downloaded from.",
            PROGRAM_URL,
        )
        .name("Program downloads")
        .input_type(InputType::Url)
        .optional(),
        ConfigVar::new(
            WEBSITE_URL_KEY,
            "The website with the instructions for the ImpressPress program.",
            WEBSITE_URL,
        )
        .name("Instructions")
        .input_type(InputType::Url)
        .optional(),
    ]
}

/// The setting `key`, or `default` where it is no address for a page like this
/// one; without a `/` at its end.
async fn address(ctx: &dyn Context, key: &str, default: &str) -> Result<String, WaferError> {
    let set = config::get_default(ctx, key, "").await?;
    Ok(clean(&set).unwrap_or_else(|| default.to_string()))
}

/// `value` as an address that can stand in a link, and in a line that somebody
/// pastes into a terminal: `https://`, or `http://localhost`, and then only
/// characters that mean nothing else in either.
fn clean(value: &str) -> Option<String> {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "-._~/:".contains(c);
    let url = url::Url::parse(value)
        .ok()
        .filter(|_| value.chars().all(is_plain))?;
    let is_allowed =
        url.scheme() == "https" || (url.scheme() == "http" && url.host_str() == Some("localhost"));
    is_allowed.then(|| url.as_str().trim_end_matches('/').to_string())
}

/// What the page says besides the places.
struct About {
    program: String,
    website: String,
    project: Project,
}

impl About {
    async fn read(ctx: &dyn Context) -> Result<Self, WaferError> {
        Ok(Self {
            project: repo::project::read(ctx).await?,
            program: address(ctx, PROGRAM_URL_KEY, PROGRAM_URL).await?,
            website: address(ctx, WEBSITE_URL_KEY, WEBSITE_URL).await?,
        })
    }
}

/// A system the program runs on, by the package for it.
struct System {
    package: &'static str,
    name: &'static str,
    /// Where the lines are typed, and what else to know.
    first: &'static str,
}

const SYSTEMS: [System; 5] = [
    System {
        package: "darwin-arm64",
        name: "Mac",
        first: "Open the app Terminal, paste these lines and press Enter. They are for a Mac with \
                an Apple chip. If \"About This Mac\" in the Apple menu says Intel, take the lines \
                for that one.",
    },
    System {
        package: "darwin-amd64",
        name: "Mac with an Intel processor",
        first: "Open the app Terminal, paste these lines and press Enter.",
    },
    System {
        package: "windows-amd64",
        name: "Windows",
        first: "Open the app PowerShell, paste these lines and press Enter.",
    },
    System {
        package: "linux-amd64",
        name: "Linux",
        first: "Open a terminal, paste these lines and press Enter. They are for an Intel or AMD \
                processor. For a Raspberry Pi, take the lines for an ARM processor.",
    },
    System {
        package: "linux-arm64",
        name: "Linux with an ARM processor",
        first: "Open a terminal, paste these lines and press Enter. The system has to be a 64-bit \
                one.",
    },
];

impl System {
    /// What starts a site in a new folder.
    fn lines(&self, program: &str) -> String {
        let package = self.package;
        let start = if package.starts_with("windows") {
            format!(
                "Invoke-WebRequest -UseBasicParsing {program}/impresspress-{package}.zip -OutFile \
                 impresspress.zip\nExpand-Archive impresspress.zip -DestinationPath \
                 .\n.\\impresspress.exe site"
            )
        } else {
            format!("curl -L {program}/impresspress-{package}.tar.gz | tar xz\n./impresspress site")
        };
        format!("mkdir my-site\ncd my-site\n{start}")
    }
}

/// Serve the page.
pub async fn handle(ctx: &dyn Context, shared: &DevShared, msg: &Message) -> OutputStream {
    let body = match places::places(ctx, shared).await {
        Ok(places) => match About::read(ctx).await {
            Ok(about) => body(&places.site, &places.places, &about),
            Err(e) => return super::no_store_db_error_internal(e, "online page: read failed"),
        },
        Err(Refusal::ContentLost(lost)) => html! {
            p { (places::cannot_be_read(&lost)) }
            p { a href=(ENTER_PATH) { "Change this site" } }
        },
        Err(refusal) => return refusal.into_response(),
    };
    let body = html! {
        div .public-page__content .dev-online { (body) }
        script type="module" src=(SCRIPT_PATH) {}
    };
    page::plain(ctx, msg, "Put it online", body).await
}

fn body(site: &SiteFacts, places: &[PlaceFit], about: &About) -> Markup {
    let is_online = site.files > 0 && about.project.online.is_some();
    html! {
        p { (in_short(site)) }
        @if site.files == 0 {
            p { a href=(ENTER_PATH) { "Change this site" } " first, then come back here." }
        }
        @if !site.near_a_limit.is_empty() {
            p {
                "It is near a limit: " (site.near_a_limit.join(", ")) ". More than that cannot \
                 be kept here."
            }
        }
        @if is_online {
            section #online-change .dev-place {
                h2 { "Your site is online" }
                (hand_over(&about.project))
            }
        }
        @for place in places {
            section .dev-place {
                h2 { (place.name) }
                @if place.place == PlaceId::OwnServer {
                    @if !is_online {
                        p {
                            "Does your site run already? "
                            a href="#online-step-3" { "Go to step 3" }
                        }
                    }
                    div #online-phone hidden {
                        p { strong { "You need a computer that runs your site." } }
                        ul {
                            li {
                                "On the computer, open " (build_page(about)) ", \
                                 press \"Put it online\" and follow steps 1 and 2. The site you \
                                 see there is an example, not yours."
                            }
                            li {
                                "Can only that computer open it? Download your site here"
                                @if site.has_contact_form {
                                    ", choose \"Keep the contact form\""
                                }
                                " and take the zip along."
                            }
                        }
                    }
                }
                p { (place.why) }
                p { "You need:" }
                ul { @for need in &place.needs { li { (need) } } }
                @match place.place {
                    PlaceId::OwnServer => (own_server(site, about)),
                    PlaceId::Download => {
                        p { "README.txt in the download says how to upload it." }
                        p {
                            (Action::primary("Download", ActionTarget::Link(&download_pane()))
                                .render())
                        }
                    }
                }
            }
        }
        p {
            "Have neither? Then your site stays in this browser for now. "
            a href=(download_pane()) { "Download it" } ", so that you have a copy."
        }
    }
}

/// What the site is made of, in a sentence.
fn in_short(site: &SiteFacts) -> String {
    let files = match site.files {
        0 => return "Your site has no files yet.".to_string(),
        1 => "1 file".to_string(),
        files => format!("{files} files"),
    };
    let size = places::size(site.bytes);
    if site.has_contact_form {
        format!("Your site has {files}, {size}, and a contact form.")
    } else {
        format!("Your site has {files}, {size}.")
    }
}

/// The pane with the download. Through the entry page, as the bar does it, so
/// that it is found also after the session has ended.
fn download_pane() -> String {
    format!("{ENTER_PATH}?to=download")
}

/// The address that opens a browser workspace on another device, to be typed.
fn build_page(About { website, .. }: &About) -> String {
    let host = website.split_once("://").map_or("", |(_, host)| host);
    format!("{host}/build")
}

/// The steps to a site on a computer of one's own.
fn own_server(site: &SiteFacts, about: &About) -> Markup {
    let About {
        program,
        website,
        project,
    } = about;
    let new_tab = |path: &str, words: &str| {
        html! { a href={ (website) (path) } target="_blank" rel="noopener" { (words) } }
    };
    html! {
        // Closed by the script on a phone, which cannot start the program.
        details #online-steps open {
            summary { "Steps 1 and 2: on the computer where your site runs" }
            p {
                "To try it out, follow these steps on this computer. For others to see it, set up \
                 your web address first, and make your key there: "
                (new_tab("/docs/cli/", "how to run it on a server")) "."
            }
            h3 { "1. Start the program" }
            // The lines for the system of this browser, once the script knows it.
            div #online-system {}
            details #online-others open {
                summary { "Choose your system" }
                @for system in &SYSTEMS { (lines(system, program)) }
            }
            p {
                "Your site runs while that window is open. To start it again later, open the \
                 window again, go to the folder with " code { "cd my-site" } " and type the last \
                 line."
            }
            p {
                "Does your computer warn you, or does the program not start? The "
                (new_tab("/docs/quickstart/", "quick start")) " says what to do."
            }
            h3 { "2. Open the link it prints, and save the key it shows you" }
            p {
                "The link starts with " code { "http://localhost:8090" } ". Only this computer can \
                 open that address. The key opens your site when you want to change it: keep it \
                 in your password manager, and give it to nobody, not to an assistant either."
            }
        }
        h3 #online-step-3 { "3. Bring your site there" }
        // Hidden by the script on a phone.
        p #online-brought {
            "Did you make your site on another device, such as your phone? Then this browser does \
             not have it. Take the zip that you brought, as it says below. Or "
            a href=(open::PATH) { "open it here" } ", to go on with it in this browser."
        }
        @if site.files > 0 {
            @if project.online.is_some() {
                p {
                    "Press \"Another address\" "
                    a href="#online-change" { "at the top of this page" }
                    ", and type the one of the new site."
                }
            } @else {
                (hand_over(project))
            }
        }
        details {
            summary { "Another way: with a zip" }
            p {
                "Take this way when the first one does not work, or when you brought a zip from \
                 another device. Without one, download your site here"
                @if site.has_contact_form {
                    ", and choose \"Keep the contact form\" when it asks"
                }
                ". Then press \"Open a zip\" at your site, choose the file, look at the pages and \
                 press \"Publish\"."
            }
            p {
                (Action::secondary("Download your site", ActionTarget::Link(&download_pane()))
                    .render())
            }
        }
    }
}

/// Where the address of the site is typed, and what became of the press. The
/// field has no name and the form no address: without the script nothing that
/// is typed here goes anywhere.
///
/// Where the site is online already the press publishes the change there, and
/// the field is for taking it somewhere else.
fn hand_over(project: &Project) -> Markup {
    let as_json = serde_json::json!(project).to_string();
    let last = project.online.as_ref();
    let field = html! {
        label .form-label for="online-address" { "The address of your site" }
        input #online-address .form-input type="text" inputmode="url"
            value=(last.map_or(FIRST_ADDRESS, |last| &last.address))
            autocomplete="off" autocapitalize="none" spellcheck="false"
            aria-describedby="online-says online-which";
        p #online-which .form-hint {
            "The program printed it, after \"Your site runs at\". Does the program run on \
             another device? Then the address has to start with https://. Without that, take \
             the zip along."
        }
    };
    let says = html! { p #online-says role="status" {} };
    let press = if last.is_some() {
        "Publish the change"
    } else {
        "Put it online"
    };
    let hidden = |label, id, target| {
        Action::secondary(label, target)
            .id(id)
            .hidden(true)
            .render()
    };
    html! {
        form #online-hand-over novalidate data-project=(as_json) {
            @if last.is_some() { (says) } @else { (field) }
            p {
                (Action::primary(press, ActionTarget::Submit { form: None })
                    .id("online-bring")
                    .render())
            }
            p {
                "A new tab opens. Type your key only there, look at the pages, and press \
                 \"Publish\"."
            }
            @if last.is_none() { (says) }
            div .dev-online__next {
                (hidden("Look at your site", "online-look", ActionTarget::NewTab("/")))
                (hidden("Use this address", "online-use", ActionTarget::Delegated("online-use")))
            }
            @if last.is_some() {
                details #online-elsewhere {
                    summary { "Another address" }
                    (field)
                }
            }
            // Shown by the script for the address where the site is online.
            details #online-refused hidden {
                summary { "Your site did not take the change?" }
                p {
                    "Then something newer is online there than what you started from. Press \
                     \"Change this site\" at your site: what is online now comes here, and you \
                     make your change again. Before it replaces your pages here you are asked, \
                     and can download them."
                }
                p {
                    "Or put your pages in the place of everything that is online. \"Undo\" at \
                     your site brings that back."
                }
                p {
                    (Action::secondary("Replace everything", ActionTarget::Delegated("online-whole"))
                        .id("online-whole")
                        .render())
                }
            }
        }
    }
}

/// The lines for one system, with a button that copies them.
fn lines(system: &System, program: &str) -> Markup {
    let id = format!("online-{}", system.package);
    html! {
        div .dev-system data-system=(system.package) {
            p { strong { (system.name) } }
            p { (system.first) }
            pre id=(id) { (system.lines(program)) }
            p {
                (Action::secondary("Copy the lines", ActionTarget::Delegated("online-copy"))
                    .data("copies", &id)
                    .spoken(&format!("for {}", system.name))
                    .render())
                span role="status" {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::dev::{assets, contracts::Publication};

    #[test]
    fn a_site_is_described_in_a_sentence() {
        let site = |files, has_contact_form| {
            in_short(&SiteFacts {
                files,
                bytes: 400 * 1024,
                largest_file: 0,
                has_contact_form,
                leads_to_contact_form: Vec::new(),
                near_a_limit: Vec::new(),
            })
        };
        assert_eq!(site(0, false), "Your site has no files yet.");
        assert_eq!(site(1, false), "Your site has 1 file, 0.4 MB.");
        assert_eq!(
            site(7, true),
            "Your site has 7 files, 0.4 MB, and a contact form."
        );
    }

    #[test]
    fn the_lines_start_a_site_in_a_folder_of_its_own() {
        let lines: Vec<String> = SYSTEMS
            .iter()
            .map(|system| system.lines("https://example.com/program"))
            .collect();
        assert_eq!(
            lines[0],
            "mkdir my-site\ncd my-site\ncurl -L \
             https://example.com/program/impresspress-darwin-arm64.tar.gz | tar \
             xz\n./impresspress site"
        );
        assert_eq!(
            lines[2],
            "mkdir my-site\ncd my-site\nInvoke-WebRequest -UseBasicParsing \
             https://example.com/program/impresspress-windows-amd64.zip -OutFile \
             impresspress.zip\nExpand-Archive impresspress.zip -DestinationPath \
             .\n.\\impresspress.exe site"
        );
    }

    /// The page of a site that is `online` or not yet.
    fn page_of(online: Option<Publication>) -> String {
        let site = SiteFacts {
            files: 1,
            bytes: 1,
            largest_file: 1,
            has_contact_form: false,
            leads_to_contact_form: Vec::new(),
            near_a_limit: Vec::new(),
        };
        let places = places::judge(site, online.clone());
        let about = About {
            program: PROGRAM_URL.into(),
            website: WEBSITE_URL.into(),
            project: Project {
                started_at: "2026-12-28T10:00:00Z".into(),
                online,
            },
        };
        body(&places.site, &places.places, &about).into_string()
    }

    /// The script names systems and elements that only this module writes.
    #[test]
    fn what_the_script_looks_for_is_in_the_page() {
        let script = assets::ONLINE_JS;
        let html = page_of(None);
        let later = page_of(Some(Publication {
            address: "https://bakery.example".into(),
            version: 1,
            published_at: "2026-12-29T10:00:00Z".into(),
        }));
        assert!(script.contains("'online-elsewhere'"));
        assert!(later.contains("id=\"online-elsewhere\""), "{later}");
        for id in [
            "online-phone",
            "online-brought",
            "online-steps",
            "online-system",
            "online-others",
            "online-hand-over",
            "online-address",
            "online-bring",
            "online-says",
            "online-look",
            "online-use",
            "online-refused",
            "online-whole",
        ] {
            assert!(script.contains(&format!("'{id}'")), "{id}");
            for html in [&html, &later] {
                assert_eq!(html.matches(&format!("id=\"{id}\"")).count(), 1, "{id}");
            }
        }
        for system in [
            "darwin-arm64",
            "windows-amd64",
            "linux-amd64",
            "linux-arm64",
        ] {
            assert!(script.contains(&format!("'{system}'")), "{system}");
            assert!(html.contains(&format!("data-system=\"{system}\"")));
        }
        assert!(html.contains("data-action=\"online-copy\""), "{html}");
    }

    #[test]
    fn only_a_clean_address_gets_into_the_page() {
        for (value, address) in [
            ("https://example.com", "https://example.com"),
            (
                "https://example.com/a/b-1.2/",
                "https://example.com/a/b-1.2",
            ),
            ("http://localhost:8080/x", "http://localhost:8080/x"),
        ] {
            assert_eq!(clean(value).as_deref(), Some(address));
        }
        for value in [
            "",
            "example.com",
            "/program",
            "http://example.com",
            "http://localhost.example.com",
            "ftp://example.com",
            "javascript:alert(1)",
            "https://user@example.com",
            "https://example.com/a?b",
            "https://example.com/a#b",
            "https://example.com/a b",
            "https://example.com/a\nb",
            "https://example.com/$(id)",
            "https://example.com/a;id",
            "https://example.com/a|id",
            "https://example.com/a&id",
            "https://example.com/`id`",
            "https://example.com/'",
            "https://example.com/\"",
            "https://example.com\\a",
            "https://user:word",
        ] {
            assert_eq!(clean(value), None, "{value}");
        }
    }
}
