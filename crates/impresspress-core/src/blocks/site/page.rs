//! The page of the site's owner. Each of its states is a `<template>` here,
//! which is not part of the page until `assets/site.js` shows it: so a field
//! for the key is on the page only where the key can be typed.

use maud::{html, Markup};
use serde_json::json;
use wafer_run::{context::Context, Message, OutputStream, WaferError};

use super::config::{self, CODE_FINGERPRINT_KEY};
use crate::{
    http::{conditional, ResponseBuilder},
    pages_site::Limits,
    ui::templates,
    util::sha256_hex,
};

pub(super) const NO_STORE: (&str, &str) = ("Cache-Control", "no-store");

/// What the page may load. `'self'` is safe for scripts, because no site can
/// hold one. Beside it there is the policy that every answer of the program
/// has, and a browser holds the page to both.
///
/// A new page in the frame of [`new_pages_to_see`] is held to it as well.
/// Firefox asks for the pictures of a `srcset` before it has read the policy
/// inside that page, so no address may have pictures here, not even the site.
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
                      img-src data:; font-src 'self'; connect-src 'self'; \
                      form-action 'none'; base-uri 'none'; frame-ancestors 'none'";

const JS: &str = "application/javascript; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";

/// The shared tokens, and the page's own rules, which name them. No rule uses
/// the fonts that the tokens' sheet declares, so no browser asks for them.
const STYLES: &str = concat!(
    include_str!("../../ui/styles/tokens.css"),
    include_str!("assets/site.css")
);

/// What a zip is called: by its ending, and as Android and Windows know it.
const ZIP_FILES: &str = ".zip,application/zip,application/x-zip-compressed";

/// What is at `/b/site/assets/{name}`.
const ASSETS: &[(&str, &str, &str)] = &[
    ("site.js", JS, include_str!("assets/site.js")),
    ("messages.js", JS, include_str!("assets/messages.js")),
    ("secrets.js", JS, include_str!("assets/secrets.js")),
    ("pages.js", JS, include_str!("assets/pages.js")),
    ("outgoing.js", JS, include_str!("assets/outgoing.js")),
    ("words.js", JS, include_str!("assets/words.js")),
    (
        "incoming.js",
        JS,
        include_str!("../../ui/assets/incoming.js"),
    ),
    ("changes.js", JS, include_str!("assets/changes.js")),
    ("markup.js", JS, include_str!("assets/markup.js")),
    ("preview.js", JS, include_str!("assets/preview.js")),
    ("leads.js", JS, include_str!("assets/leads.js")),
    ("zip.js", JS, include_str!("assets/zip.js")),
    ("unzip.js", JS, include_str!("../../ui/assets/unzip.js")),
    ("site.css", CSS, STYLES),
];

/// The address carries no version, so a browser asks each time whether it has
/// the one that goes with the page.
pub(super) async fn asset(ctx: &dyn Context, msg: &Message) -> OutputStream {
    const KEEP_AND_ASK: &str = "no-cache";
    let name = msg.var("name");
    let Some((_, content_type, content)) = ASSETS.iter().find(|(asset, ..)| *asset == name) else {
        return crate::ui::not_found_response(ctx, msg).await;
    };
    let etag = format!("\"{}\"", sha256_hex(content.as_bytes()));
    if let Some(kept) = conditional::not_modified(msg, &etag, KEEP_AND_ASK) {
        return kept;
    }
    ResponseBuilder::new()
        .set_header("Cache-Control", KEEP_AND_ASK)
        .set_header("ETag", &etag)
        .set_header("X-Content-Type-Options", "nosniff")
        .body(content.as_bytes().to_vec(), content_type)
}

/// `GET /b/site`.
///
/// It sends no `Cross-Origin-Opener-Policy`: the tab stays connected to the
/// one that opened it, which can be a sandbox that hands its pages over.
pub(super) async fn page(ctx: &dyn Context) -> Result<OutputStream, WaferError> {
    let sandboxes = config::sandbox_addresses(ctx).await?;
    Ok(ResponseBuilder::new()
        .set_header("Content-Security-Policy", POLICY)
        .set_header("X-Content-Type-Options", "nosniff")
        .set_header("X-Robots-Tag", "noindex")
        .body(
            document(&sandboxes).into_string().into_bytes(),
            "text/html; charset=utf-8",
        ))
}

/// `sandboxes` are the addresses that the script takes pages from. Those
/// that are built in need no address when they are named. The first is where the site is
/// changed, and has room for so much.
fn document(sandboxes: &str) -> Markup {
    let room = json!(Limits::STANDARD).to_string();
    let states = html! {
        template #sandboxes data-addresses=(sandboxes) data-built-in=(config::SANDBOXES) data-room=(room) {}
        (state("insecure", "This page needs a protected connection", html! {
            p {
                "The key must not travel over an unprotected connection. Open this page \
                 at an address that begins with https://, or on the computer the site \
                 runs on."
            }
        }))
        (state("waiting", "Your site is not set up yet", html! {
            p {
                "This site is waiting for its owner. Open the link that was shown when it \
                 was set up."
            }
            (says())
            (new_pages())
            button .quiet type="button" data-do="lostLink" { "I lost the link" }
        }))
        (state("make", "Save the key to your site", html! {
            p {
                "This is the key to your site. Save it in your password manager now: it \
                 is shown only once. Whoever has it can change your site and read its \
                 messages."
            }
            p {
                "If you saved a key from this page before, replace it with this one: only \
                 the key you see now will work."
            }
            form novalidate {
                (address())
                (new_key("The key"))
                (saved())
                button type="submit" disabled { "Open my site" }
                (says())
                p .small {
                    "Some browsers offer to save the key only after you press \"Open my \
                     site\". Copy it to a safe place first, and then say yes."
                }
            }
        }))
        (state("refused", "This link does not work", html! {
            p data-why {}
            (says())
            button type="button" data-do="open" { "Go to my site" }
            button .quiet type="button" data-do="lost" { "I lost the key" }
        }))
        (state("enter", "Open your site", html! {
            (says())
            (new_pages())
            form novalidate {
                (address())
                (current_key("Your key"))
                button type="submit" { "Open my site" }
            }
            p .small {
                "Your password manager fills in the key only at the right address. If it \
                 offers nothing, look at the address first."
            }
            button .quiet type="button" data-do="lost" { "I lost the key" }
        }))
        (state("lostLink", "Get a new link", html! {
            (start_again())
            p { "Open the new link. It gives you the key to your site." }
            (with_a_setting("Open the link you saved. It gives you the key to your site."))
            (says())
            button .quiet type="button" data-do="open" { "I found the link" }
        }))
        (state("lost", "Get a new key", html! {
            (start_again())
            p {
                "Open the new link. You get a new key, and the old one stops working. Until \
                 then nothing changes."
            }
            (with_a_setting(
                "Open the link you saved. You get a new key, and the old one stops working."
            ))
            (says())
            button .quiet type="button" data-do="open" { "I found the key" }
        }))
        (state("open", "Your site", html! {
            (says())
            (new_pages())
            p data-live {}
            p data-look { a href="/" { "Look at your site" } }
            button type="button" data-do="change" { "Change this site" }
            button .quiet type="button" data-do="undo" { "Undo" }
            button .quiet type="button" data-do="messages" { "Read your messages" }
            button .quiet type="button" data-do="download" { "Download the site" }
            button .quiet type="button" data-do="zip" { "Open a zip" }
            button .quiet type="button" data-do="replace" { "Replace the key" }
            button .quiet type="button" data-do="leave" { "Sign out" }
        }))
        (state("changes", "New pages for your site", html! {
            (says_all_along())
            p data-from {}
            p data-more hidden {}
            p data-lost {
                "These pages are already online, but the site has lost a part of them. \
                 Publish them again to put that right."
            }
            (list_of_files("changed", "Changed"))
            (list_of_files("added", "New"))
            (list_of_files("removed", "Removed"))
            (new_pages_to_see())
            (where_they_lead())
            form novalidate {
                p #no-start hidden {}
                div data-replaces {
                    p data-start {
                        "These pages did not start from what is online now. Publishing \
                         replaces the whole site."
                    }
                    label .tick {
                        input #replaces type="checkbox";
                        span { "Replace the whole site" }
                    }
                }
                button type="submit" aria-describedby="no-start" { "Publish" }
                progress data-progress hidden aria-label="Files that were sent" {}
            }
            button type="button" data-do="open" data-newer hidden { "Show the newer pages" }
            button .quiet type="button" data-do="drop" { "Do not publish them" }
        }))
        (state("cannot", "These pages cannot go online", html! {
            (says())
            p data-from {}
            p data-why {}
            (list_of_files("refused", "What to put right"))
            p data-next {}
            button type="button" data-do="change" { "Change this site" }
            button type="button" data-do="drop" { "Go to my site" }
        }))
        (state("download", "Download your site", html! {
            p {
                "You get a zip with the pages that are online now. Keep it as a copy, put the \
                 pages on a web host, or open the zip on another site made with ImpressPress."
            }
            form novalidate {
                label .tick {
                    input #with-messages type="checkbox" aria-describedby="about-messages";
                    span { "With its messages" }
                }
                p #about-messages .small {
                    "The zip then holds what visitors wrote, with their e-mail addresses. Do \
                     not upload it to a web host: upload the folder \"site\" from it."
                }
                button type="submit" { "Download the site" }
                (says())
                a data-zip hidden { "Save the zip" }
            }
            p .small {
                "On a phone, look for the zip in the app Files, in the folder Downloads. Keep \
                 the zip itself, also when your device makes a folder of it: that is what you \
                 open on another site."
            }
            button .quiet type="button" data-do="open" { "Back to your site" }
        }))
        (state("zip", "Open a zip", html! {
            (new_pages())
            p {
                "Choose the zip of a site: one that you downloaded, or pages that you packed \
                 yourself. You see what changes, and nothing goes online until you press \
                 \"Publish\"."
            }
            div data-choose {
                label for="zip" { "The zip" }
                input #zip type="file" accept=(ZIP_FILES) aria-describedby="says";
                p .small {
                    "Did your device make a folder of the zip? Then pack that folder again: press \
                     it for long, or with the right mouse button, and choose \"Compress\" or \
                     \"Compress to zip\". Choose the new zip here."
                }
            }
            (says())
            button .quiet type="button" data-do="open" { "Back to your site" }
        }))
        (state("bring", "Messages from the zip", html! {
            (says_all_along())
            p data-held {}
            p {
                "They are what visitors wrote with the contact form, each with its date. A \
                 message that is here already does not come in twice. One that you deleted \
                 here comes back."
            }
            form novalidate {
                button type="submit" { "Add them to this site's messages" }
                progress data-progress hidden aria-label="Messages that are done" {}
            }
            button .quiet type="button" data-do="leaveOut" { "Leave them out" }
        }))
        (state("undo", "Undo", html! {
            p data-question {}
            p {
                "What is online now is then gone: an undo cannot be undone."
            }
            form novalidate {
                button type="submit" { "Put it back online" }
                (says())
            }
            button .quiet type="button" data-do="open" { "Keep what is online" }
        }))
        (state("messages", "Your messages", html! {
            (new_pages())
            (says_all_along())
            p data-count {}
            button .quiet type="button" data-do="open" { "Back to your site" }
            ul .messages data-messages {}
            button type="button" data-older { "Show older messages" }
            button .quiet type="button" data-do="messages" { "Look for new messages" }
        }))
        (state("replace", "Replace the key", html! {
            p {
                "Do this when somebody else may have seen your key. The old key stops \
                 working, and every other browser is signed out."
            }
            form novalidate {
                (address())
                (current_key("The key you have now"))
                p {
                    "This is the new key. Save it now, beside the old one: it is shown only \
                     once. Keep the old one too. You need it once more here, and it works \
                     until the key is replaced."
                }
                (new_key("The new key"))
                (saved())
                button type="submit" disabled { "Replace the key" }
                (says())
                p .small {
                    "Some browsers offer to save the new key only after you press \"Replace \
                     the key\". Copy it to a safe place first, and then say yes."
                }
            }
            button .quiet type="button" data-do="open" { "Keep the key I have" }
        }))
        (state("failed", "The site did not answer", html! {
            (says())
            p { "Please check your connection and try again." }
            button type="button" data-do="open" { "Try again" }
        }))
    };
    templates::scripted_page(
        "Your site",
        "/b/site/assets/site.css",
        "/b/site/assets/site.js",
        states,
    )
}

/// The state `name`, under a heading that says where one is.
fn state(name: &str, heading: &str, content: Markup) -> Markup {
    html! {
        template id=(format!("state-{name}")) {
            h1 tabindex="-1" { (heading) }
            (content)
        }
    }
}

/// Where the script says what came of it. It is read out when it changes.
fn says() -> Markup {
    html! { p #says .says role="status" {} }
}

/// [`says`] at the top of a long state. It stays in sight when one scrolls, and
/// leaves the larger part of the screen to what is below it (`site.css`).
fn says_all_along() -> Markup {
    html! { p #says .says .stays role="status" data-stays="yes" {} }
}

/// Where the script says that new pages are here, or are waited for.
fn new_pages() -> Markup {
    html! { p .says role="status" data-pages hidden {} }
}

/// What the site says about new pages, with how many it is. `kind` is the name
/// of these in the answer of `POST /b/site/api/check`.
fn list_of_files(kind: &str, label: &str) -> Markup {
    html! {
        details data-list=(kind) {
            summary { (label) " (" span data-count {} ")" }
            ul {}
        }
    }
}

/// The new pages, one at a time, in a frame that can do nothing.
///
/// `sandbox` without a word in it takes scripts, forms, new windows and the
/// site's own address from what is in the frame. It has to be there before the
/// content is, and so it is written here and not by the script. Beside it
/// there is the policy of this page, which a frame with a `srcdoc` has too, and
/// a stricter one that `assets/preview.js` puts ahead of each page.
fn new_pages_to_see() -> Markup {
    html! {
        section data-seen {
            h2 { "See the pages" }
            p {
                "This is how a page will look. Links do not work here, the contact form shows \
                 as a link, and letters and small details such as icons may look different."
            }
            label for="seen" { "Page" }
            select #seen {}
            a href="#leads" { "Go on below the page" }
            p .small data-seen-note hidden {}
            iframe sandbox="" title="The page as it will look" data-frame {}
        }
    }
}

/// The addresses of others that the new pages lead to.
fn where_they_lead() -> Markup {
    html! {
        section {
            h2 #leads tabindex="-1" { "Where these pages lead" }
            p data-leads-say aria-live="polite" {}
            p data-leads-doubt hidden {}
            button .quiet type="button" data-leads-again hidden { "Look again" }
            details .leads data-list="leads" hidden {
                summary { "New addresses (" span data-count {} ")" }
                ul {}
                button .quiet type="button" data-leads-more hidden {}
            }
            p data-leads-closed hidden {}
            p .small {
                "Numbers written as text, and addresses that are already on your site, are \
                 not listed."
            }
        }
    }
}

/// The address of the site, as the name that a password manager files the key
/// under.
fn address() -> Markup {
    html! {
        label for="address" { "Address of your site" }
        input #address type="text" name="username" autocomplete="username" readonly;
    }
}

fn current_key(label: &str) -> Markup {
    html! {
        label for="current" { (label) }
        input #current type="password" name="current" autocomplete="current-password"
            autocapitalize="none" spellcheck="false" aria-describedby="says";
    }
}

/// A new key, which the script makes. It shows it as text, and as a password
/// again when the form is sent, which is when a password manager looks.
fn new_key(label: &str) -> Markup {
    html! {
        label for="new" { (label) }
        input #new type="password" name="new" autocomplete="new-password" readonly
            spellcheck="false";
        button .quiet type="button" data-copies="new" { "Copy" }
    }
}

fn saved() -> Markup {
    html! {
        label .tick {
            input #saved type="checkbox";
            span { "I have saved the key" }
        }
    }
}

/// How whoever started the site with `impresspress site` gets a fresh link.
fn start_again() -> Markup {
    html! {
        p {
            "Where your site runs, stop the program. Start it again as you did before, with "
            code .typed { "--new-key" }
            " at the end of the line. It prints a new link."
        }
        p {
            "If it runs as a service, it prints the name of a file with the link. Take "
            code .typed { "--new-key" }
            " away again afterwards."
        }
    }
}

/// The three steps to a fresh link where nobody can type that, of which the
/// last is to open the link.
fn with_a_setting(then: &str) -> Markup {
    html! {
        details {
            summary { "If you cannot do that" }
            div {
                p {
                    "You can also make a link here, if you can change the settings of the \
                     place where your site runs. It takes three steps."
                }
                (steps(then))
            }
        }
    }
}

fn steps(then: &str) -> Markup {
    html! {
        ol {
            li {
                p {
                    "Save this link. It works once, and whoever opens it first gets your \
                     site."
                }
                (to_copy("link", "The link", "Copy the link"))
            }
            li {
                p {
                    "Where your site runs, give the setting "
                    code { (CODE_FINGERPRINT_KEY) }
                    " this value. Then start the site again."
                }
                (to_copy("value", "The value", "Copy the value"))
            }
            li {
                p { (then) }
            }
        }
        p .small {
            "The link and the value belong together. If you open this page again, it shows \
             two new ones."
        }
    }
}

fn to_copy(id: &str, label: &str, button: &str) -> Markup {
    html! {
        label for=(id) { (label) }
        input id=(id) type="text" readonly autocomplete="off" spellcheck="false";
        button .quiet type="button" data-copies=(id) { (button) }
    }
}
