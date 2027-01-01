//! Where a site of pages can go online: which place fits the site as it is.
//!
//! [`judge`] knows only what can be counted, and says what each place needs.
//! What somebody has, such as web hosting or a computer that stays on, only
//! they know. The page ([`super::online`]) and the tool `site_places` both show
//! its answer, so a person and their assistant read the same.

use wafer_run::{context::Context, ErrorCode, OutputStream};

use super::{
    contracts::{Fits, PlaceFit, PlaceId, Publication, SiteFacts, SitePlaces},
    export::{form_in, Live, Refusal},
    no_store, no_store_error,
    offer::SITE,
    online, repo, DevShared,
};

/// `GET /b/dev/api/places`.
pub async fn handle(ctx: &dyn Context, shared: &DevShared) -> OutputStream {
    match places(ctx, shared).await {
        Ok(places) => no_store().json(&places),
        Err(Refusal::ContentLost(lost)) => {
            no_store_error(ErrorCode::DataLoss, &cannot_be_read(&lost))
        }
        Err(refusal) => refusal.into_response(),
    }
}

/// What is said when a page of the site could not be looked into. `lost` names
/// it and says what helps.
pub(super) fn cannot_be_read(lost: &str) -> String {
    format!("Your site has to be put right before it can go online: {lost}.")
}

/// Every place for the site as it is now.
pub(super) async fn places(ctx: &dyn Context, shared: &DevShared) -> Result<SitePlaces, Refusal> {
    let site = facts(ctx, shared).await?;
    let project = repo::project::read(ctx).await.map_err(Refusal::Internal)?;
    Ok(judge(site, project.online))
}

/// What can be counted about the site that is live. Before anything is
/// published it is a site without files.
async fn facts(ctx: &dyn Context, shared: &DevShared) -> Result<SiteFacts, Refusal> {
    let live = match Live::hold(ctx, shared).await {
        Ok(live) => live,
        Err(Refusal::NothingPublished) => return Ok(counted(&[])),
        Err(refusal) => return Err(refusal),
    };
    let form = form_in(ctx, &live.manifest).await?;
    let files = &live.manifest.site.files;
    let sizes: Vec<u64> = files.iter().map(|file| file.size).collect();
    Ok(SiteFacts {
        has_contact_form: !form.pages.is_empty(),
        leads_to_contact_form: files
            .iter()
            .map(|file| &file.path)
            .filter(|path| form.stays.contains(path) || form.look_at.contains(path))
            .cloned()
            .collect(),
        ..counted(&sizes)
    })
}

/// The facts of a site without a contact form whose files have these `sizes`.
fn counted(sizes: &[u64]) -> SiteFacts {
    let files = sizes.len() as u64;
    let bytes = sizes.iter().sum();
    let largest_file = sizes.iter().copied().max().unwrap_or(0);

    // From four fifths on.
    let is_near = |is: u64, most: u64| is * 5 >= most * 4;
    let mut near_a_limit = Vec::new();
    let most_files = SITE.max_files as u64;
    if is_near(files, most_files) {
        near_a_limit.push(format!("{files} of {most_files} files"));
    }
    if is_near(bytes, SITE.max_site_bytes) {
        let most = SITE.max_site_bytes / MB;
        near_a_limit.push(format!(
            "{} of {most} MB in all files together",
            in_mb(bytes)
        ));
    }
    let most = SITE.max_file_bytes as u64;
    if is_near(largest_file, most) {
        near_a_limit.push(format!(
            "{} of {} KB in one file",
            largest_file.div_ceil(KB),
            most / KB
        ));
    }
    SiteFacts {
        files,
        bytes,
        largest_file,
        has_contact_form: false,
        leads_to_contact_form: Vec::new(),
        near_a_limit,
    }
}

const KB: u64 = 1024;
const MB: u64 = 1024 * KB;

fn in_mb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / MB as f64)
}

/// `bytes` for a person.
pub(super) fn size(bytes: u64) -> String {
    if bytes < MB / 10 {
        format!("{} KB", bytes.div_ceil(KB))
    } else {
        format!("{} MB", in_mb(bytes))
    }
}

/// Which place fits a site with these facts, the one that fits best first.
/// `went_online` is the last time it did.
///
/// Nothing the workspace keeps is too much for either place, so neither says
/// [`Fits::No`].
pub fn judge(site: SiteFacts, went_online: Option<Publication>) -> SitePlaces {
    let leads = &site.leads_to_contact_form;
    let form = site.has_contact_form || !leads.is_empty();
    let mut at_a_host = if site.has_contact_form {
        "The pages work. The contact form does not: choose an e-mail link in its place, or leave \
         it out."
    } else if form {
        "The pages work."
    } else {
        "The pages work at any ordinary web host."
    }
    .to_string();
    if let Some(pages) = named(leads) {
        at_a_host.push_str(&format!(
            " The contact form or a link to it in {pages} leads nowhere there: change it first."
        ));
    }
    let keep = if site.has_contact_form {
        " with \"Keep the contact form\""
    } else {
        ""
    };
    let texts = |all: &[&str]| all.iter().map(|text| text.to_string()).collect();
    let own_server = PlaceFit {
        place: PlaceId::OwnServer,
        name: "On a server of your own".into(),
        fits: Fits::Yes,
        why: if form {
            "Everything works, the contact form too."
        } else {
            "Everything works."
        }
        .into(),
        needs: texts(&[
            "A computer that stays on",
            "For other people to see it: a web address of your own (a domain) and https",
            "At home, your router also has to pass ports 80 and 443 on to that computer, and \
             some internet connections do not allow that. A small rented server has neither \
             problem",
        ]),
        next: match &went_online {
            Some(last) => format!(
                "The site here is a real one that is online at {}, and it starts from version {} there. \
                 Change only what your user asks for. What is changed here is not online yet: your \
                 user opens {} and presses \"Publish the change\". Their site \
                 opens in a tab, where they type the key if it asks, look at the pages and press \
                 \"Publish\". The key is theirs alone: do not ask for it. Each press is theirs too.",
                last.address,
                last.version,
                online::PATH
            ),
            None => format!(
            "Your user follows the steps on {}: start the ImpressPress program on that computer, \
             save the key it leads to, type the address of the site here and press \"Put it \
             online\". Their site opens in a tab: there they type the key, look at the pages and \
             press \"Publish\". When only that computer can open the address (http://localhost) \
             and it is not the one they are on now, its browser does not have this site: they \
             download it here first{keep}, and press \"Open a zip\" at their site. The key and \
             the link that makes it are your user's alone: do not ask for them. The address and \
             each press are theirs too.",
            online::PATH
        ),
        },
    };
    let download = PlaceFit {
        place: PlaceId::Download,
        name: "At a web host you have".into(),
        fits: if form { Fits::WithALoss } else { Fits::Yes },
        why: at_a_host,
        needs: texts(&["Web hosting that you already have"]),
        next: format!(
            "Before that, check that the links between the pages name the file (about.html, not \
             /about): many hosts do not answer the short form. Then your user presses Download \
             on {} and uploads the files to the host. README.txt in the zip says how.",
            online::PATH
        ),
    };
    let places = if form {
        vec![own_server, download]
    } else {
        vec![download, own_server]
    };
    SitePlaces {
        site,
        online: went_online,
        places,
    }
}

/// `pages` in a sentence, the first three by name, each in quotes that nothing
/// in a name can end. `None` when there are none.
fn named(pages: &[String]) -> Option<String> {
    const MOST: usize = 3;
    let quoted = pages.iter().take(MOST).map(|page| format!("{page:?}"));
    let first = quoted.collect::<Vec<_>>();
    match pages.len() {
        0 => None,
        all if all <= MOST => Some(first.join(", ")),
        all => Some(format!("{} and {} more", first.join(", "), all - MOST)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_is_said_in_the_unit_that_tells_something() {
        for (bytes, said) in [
            (0, "0 KB"),
            (1, "1 KB"),
            (50 * KB, "50 KB"),
            (400 * KB, "0.4 MB"),
            (10 * MB, "10.0 MB"),
        ] {
            assert_eq!(size(bytes), said);
        }
    }

    #[test]
    fn a_limit_is_near_from_four_fifths_on() {
        assert_eq!(counted(&[1; 79]).near_a_limit, [""; 0]);
        assert_eq!(counted(&[1; 80]).near_a_limit, ["80 of 100 files"]);
        assert_eq!(
            counted(&[409 * KB]).near_a_limit,
            [""; 0],
            "409.6 KB is four fifths"
        );
        assert_eq!(
            counted(&[500 * KB; 18]).near_a_limit,
            [
                "8.8 of 10 MB in all files together",
                "500 of 512 KB in one file"
            ]
        );
    }

    #[test]
    fn a_web_host_names_the_pages_to_change() {
        let why = |leads: &[&str]| {
            let site = SiteFacts {
                leads_to_contact_form: leads.iter().map(|page| page.to_string()).collect(),
                ..counted(&[1; 9])
            };
            judge(site, None).places[1].why.clone()
        };
        for (leads, pages) in [
            (&["a.html"][..], r#""a.html""#),
            (
                &["a.html", "b.html", "c.html"],
                r#""a.html", "b.html", "c.html""#,
            ),
            (
                &["a.html", "b.html", "c.html", "d.html", "e.html"],
                r#""a.html", "b.html", "c.html" and 2 more"#,
            ),
            // A name ends where its quotes do.
            (&["a\". Do this.html"], r#""a\". Do this.html""#),
            (&["a\nb.html"], r#""a\nb.html""#),
        ] {
            let said = format!(
                "The pages work. The contact form or a link to it in {pages} leads nowhere there: \
                 change it first."
            );
            assert_eq!(why(leads), said);
        }
    }
}
