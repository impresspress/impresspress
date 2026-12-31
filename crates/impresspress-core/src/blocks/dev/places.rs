//! Where a site of pages can go online: which place fits the site as it is.
//!
//! [`judge`] knows only what can be counted, and says what each place needs.
//! What somebody has, such as web hosting or a computer that stays on, only
//! they know. The page ([`super::online`]) and the tool `site_places` both show
//! its answer, so a person and their assistant read the same.

use wafer_run::{context::Context, ErrorCode, OutputStream};

use super::{
    contracts::{Fits, PlaceFit, PlaceId, SiteFacts, SitePlaces},
    export::{is_page, site_content, Live, Refusal},
    no_store, no_store_error,
    offer::SITE,
    online, DevShared,
};
use crate::site_form;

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
    Ok(judge(facts(ctx, shared).await?))
}

/// What can be counted about the site that is live. Before anything is
/// published it is a site without files.
async fn facts(ctx: &dyn Context, shared: &DevShared) -> Result<SiteFacts, Refusal> {
    let live = match Live::hold(ctx, shared).await {
        Ok(live) => live,
        Err(Refusal::NothingPublished) => return Ok(counted(&[], false)),
        Err(refusal) => return Err(refusal),
    };
    let files = &live.manifest.site.files;
    let mut has_contact_form = false;
    for page in files.iter().filter(|file| is_page(&file.path)) {
        let bytes = site_content(ctx, page).await?;
        // A link to the form's own page leads nowhere without the form.
        if site_form::mentions(&bytes) || site_form::has_form(&String::from_utf8_lossy(&bytes)) {
            has_contact_form = true;
            break;
        }
    }
    let sizes: Vec<u64> = files.iter().map(|file| file.size).collect();
    Ok(counted(&sizes, has_contact_form))
}

/// The facts of a site whose files have these `sizes`.
fn counted(sizes: &[u64], has_contact_form: bool) -> SiteFacts {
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
        has_contact_form,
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
///
/// Nothing the workspace keeps is too much for either place, so neither says
/// [`Fits::No`].
pub fn judge(site: SiteFacts) -> SitePlaces {
    let form = site.has_contact_form;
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
            "At home, your router also has to pass ports 80 and 443 on to this computer, and \
             some internet connections do not allow that. A small rented server has neither \
             problem",
        ]),
        next: format!(
            "Your user opens {} on that computer and follows the steps: start the ImpressPress \
             program, save the key it leads to, and open the downloaded zip there. The key and \
             the link that makes it are your user's alone: do not ask for them.",
            online::PATH
        ),
    };
    let download = PlaceFit {
        place: PlaceId::Download,
        name: "At a web host you have".into(),
        fits: if form { Fits::WithALoss } else { Fits::Yes },
        why: if form {
            "The pages work. The contact form does not: choose an e-mail link in its place, or \
             leave it out."
        } else {
            "Everything works at any web host."
        }
        .into(),
        needs: texts(&["Web hosting that you already have"]),
        next: format!(
            "Your user presses Download on {} and uploads the files to the host. README.txt in \
             the zip says how.",
            online::PATH
        ),
    };
    let places = if form {
        vec![own_server, download]
    } else {
        vec![download, own_server]
    };
    SitePlaces { site, places }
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
        assert_eq!(counted(&[1; 79], false).near_a_limit, [""; 0]);
        assert_eq!(counted(&[1; 80], false).near_a_limit, ["80 of 100 files"]);
        assert_eq!(
            counted(&[409 * KB], false).near_a_limit,
            [""; 0],
            "409.6 KB is four fifths"
        );
        assert_eq!(
            counted(&[500 * KB; 18], false).near_a_limit,
            [
                "8.8 of 10 MB in all files together",
                "500 of 512 KB in one file"
            ]
        );
    }
}
