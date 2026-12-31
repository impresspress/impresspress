//! The contact form (`impresspress/contact`) in the pages of a site that goes
//! where the form does not work: what a page has in its place.
//!
//! Text is taken out and put in where the form is. Every other byte of the page
//! stays as somebody wrote it, which a parser that writes the page anew would
//! not do.

use std::str::FromStr;

use icu_properties::{props::DefaultIgnorableCodePoint, CodePointSetData};

use crate::{pages_site::CONTACT_FORM_SCRIPT, util::validate_email};

/// The element of the form. Its content is the link that is there until the
/// form is.
const ELEMENT: &str = "impresspress-contact-form";

/// What every address of the form has in it, also one that begins at the page.
const ADDRESSES: &[u8] = b"b/contact/";

/// What becomes of the form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormChoice {
    Keep,
    LeaveOut,
    /// A link that begins an e-mail to this address.
    Mail(MailAddress),
}

/// An e-mail address that can stand in a page and after `mailto:`, and is only
/// an address there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MailAddress(String);

/// Why what somebody typed is no [`MailAddress`].
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum RefusedAddress {
    #[error("This is not an e-mail address.")]
    NotAnAddress,
    /// It has a character that means something else in a page or a `mailto:`.
    #[error("This address cannot be used in a link. Check it, or use another one.")]
    NotForALink,
}

impl FromStr for MailAddress {
    type Err = RefusedAddress;

    /// Spaces around it are not part of it: a phone's keyboard adds one. Nor
    /// are characters that nobody sees, which come along with a copied text.
    fn from_str(typed: &str) -> Result<Self, RefusedAddress> {
        let address = typed.trim_matches(|c: char| c.is_whitespace() || is_invisible(c));
        validate_email(address).map_err(|_| RefusedAddress::NotAnAddress)?;
        let (_, domain) = address
            .split_once('@')
            .ok_or(RefusedAddress::NotAnAddress)?;
        if address.contains(['"', '<', '>', '\\', ',', ';', ':'])
            || address.contains(is_invisible)
            || domain.split('.').any(str::is_empty)
        {
            return Err(RefusedAddress::NotAnAddress);
        }
        if address.contains(['&', '?', '#', '%']) {
            return Err(RefusedAddress::NotForALink);
        }
        Ok(Self(address.to_string()))
    }
}

/// Whether `c` is a character that shows as nothing, such as a zero-width space
/// or a mark for the direction of a text: Unicode's
/// `Default_Ignorable_Code_Point`.
fn is_invisible(c: char) -> bool {
    CodePointSetData::new::<DefaultIgnorableCodePoint>().contains(c)
}

/// A page after [`apply`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Changed {
    pub html: String,
    /// Whether the form is still there, because nothing says where it ends.
    pub still_has_form: bool,
    /// Whether something in it still names an address of the form, such as a
    /// link of the page's own.
    pub still_mentions: bool,
}

/// Whether the page `html` shows the form.
pub fn has_form(html: &str) -> bool {
    Tags::of(html).any(|tag| tag.opens(ELEMENT))
}

/// What a page has of the form when it goes where the form does not work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InPage {
    /// It shows a form that [`apply`] can replace.
    pub can_be_replaced: bool,
    /// It shows a form that [`apply`] leaves: the end of it is missing, or the
    /// page is not UTF-8.
    pub stays: bool,
    /// It names an address of the form outside of that, such as with a link of
    /// its own.
    pub leads_there: bool,
}

/// What `page` has of the form.
pub fn look(page: &[u8]) -> InPage {
    let Ok(html) = std::str::from_utf8(page) else {
        let stays = has_form(&String::from_utf8_lossy(page));
        return InPage {
            can_be_replaced: false,
            stays,
            leads_there: !stays && mentions(page),
        };
    };
    let forms = |html| Tags::of(html).filter(|tag| tag.opens(ELEMENT)).count();
    let without = apply(html, &FormChoice::LeaveOut);
    InPage {
        can_be_replaced: forms(&without.html) < forms(html),
        stays: without.still_has_form,
        leads_there: !without.still_has_form && without.still_mentions,
    }
}

/// Whether `text`, a page in any encoding, names an address of the form.
fn mentions(text: &[u8]) -> bool {
    text.windows(ADDRESSES.len())
        .enumerate()
        .any(|(at, part)| part == ADDRESSES && (at == 0 || !text[at - 1].is_ascii_alphanumeric()))
}

/// The page `html` with what `choice` says in the place of the form.
///
/// A form whose end is missing stays, also when a whole one follows it, because
/// nothing says what else would go with it.
pub fn apply(html: &str, choice: &FormChoice) -> Changed {
    let changed = match choice {
        FormChoice::Keep => html.to_string(),
        FormChoice::LeaveOut => replace_form(html, |_| String::new()),
        FormChoice::Mail(address) => replace_form(html, |inside| mail_link(inside, address)),
    };
    Changed {
        still_has_form: has_form(&changed),
        still_mentions: mentions(changed.as_bytes()),
        html: changed,
    }
}

/// `html` with each form replaced by what `instead` makes of its content, and
/// without the form's script.
fn replace_form(html: &str, instead: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(html.len());
    let mut copied = 0;
    let mut replace = |from: usize, to: usize, with: &str| {
        out.push_str(&html[copied..from]);
        out.push_str(with);
        copied = to;
    };

    let mut tags = Tags::of(html);
    let mut form: Option<Tag> = None;
    while let Some(tag) = tags.next() {
        if tag.opens(ELEMENT) {
            form = Some(tag);
        } else if let Some(opened) = &form {
            if tag.closes(ELEMENT) {
                let inside = &html[opened.end..tag.start];
                replace(opened.start, tag.end, &instead(inside));
                form = None;
            }
        } else if tag.opens("script") && tag.src.is_some_and(is_form_script) {
            // Nothing in a script is a tag but its end.
            if let Some(end) = tags.next() {
                replace(tag.start, end.end, "");
            }
        }
    }
    out.push_str(&html[copied..]);
    out
}

/// Whether `src` leads to the form's script, from any page or address.
fn is_form_script(src: &str) -> bool {
    let path = src.trim().split(['?', '#']).next().unwrap_or_default();
    path.ends_with(CONTACT_FORM_SCRIPT) || path == &CONTACT_FORM_SCRIPT[1..]
}

/// A link to `address`, with the words of the link that is `inside` the form.
/// So it is in the language of the page.
fn mail_link(inside: &str, MailAddress(address): &MailAddress) -> String {
    let words = words_of_link(inside).unwrap_or_default().trim();
    let colon = match words {
        "" => "",
        _ if words.ends_with(':') => " ",
        _ => ": ",
    };
    format!("<a href=\"mailto:{address}\">{words}{colon}{address}</a>")
}

fn words_of_link(html: &str) -> Option<&str> {
    let mut tags = Tags::of(html);
    let link = tags.find(|tag| tag.opens("a"))?;
    let end = tags.find(|tag| tag.closes("a"))?;
    Some(&html[link.end..end.start])
}

// ---------------------------------------------------------------------------
// The tags of a page
// ---------------------------------------------------------------------------

/// What holds text and no tags but its own end.
const TEXT_ONLY: [&str; 4] = ["script", "style", "textarea", "title"];

/// A tag, from its `<` to after its `>`.
struct Tag<'a> {
    start: usize,
    end: usize,
    is_end: bool,
    name: &'a str,
    src: Option<&'a str>,
}

impl Tag<'_> {
    fn opens(&self, name: &str) -> bool {
        !self.is_end && self.name.eq_ignore_ascii_case(name)
    }

    fn closes(&self, name: &str) -> bool {
        self.is_end && self.name.eq_ignore_ascii_case(name)
    }
}

/// The tags of a page in their order, as a browser finds them: none in a
/// comment, and none in a script or a style.
struct Tags<'a> {
    html: &'a str,
    at: usize,
}

impl<'a> Tags<'a> {
    fn of(html: &'a str) -> Self {
        Self { html, at: 0 }
    }

    /// The text from here to the first byte that `ends` it, which is passed.
    fn until(&mut self, ends: impl Fn(u8) -> bool) -> &'a str {
        let rest = &self.html[self.at..];
        let length = rest.bytes().position(ends).unwrap_or(rest.len());
        self.at += length;
        &rest[..length]
    }

    fn next_byte(&self) -> Option<u8> {
        self.html.as_bytes().get(self.at).copied()
    }

    /// The rest of a tag after its name: the value of its first `src`. `None`
    /// when the page ends in it.
    fn attributes(&mut self) -> Option<Option<&'a str>> {
        let is_space = |byte: u8| byte.is_ascii_whitespace();
        let mut src = None;
        loop {
            self.until(|byte| !is_space(byte) && byte != b'/');
            if self.next_byte()? == b'>' {
                self.at += 1;
                return Some(src);
            }
            let name = self.until(|byte| is_space(byte) || matches!(byte, b'/' | b'>' | b'='));
            self.until(|byte| !is_space(byte));
            if self.next_byte()? != b'=' {
                continue;
            }
            self.at += 1;
            self.until(|byte| !is_space(byte));
            let value = match self.next_byte()? {
                quote @ (b'"' | b'\'') => {
                    self.at += 1;
                    let value = self.until(|byte| byte == quote);
                    self.next_byte()?;
                    self.at += 1;
                    value
                }
                _ => self.until(|byte| is_space(byte) || byte == b'>'),
            };
            if name.eq_ignore_ascii_case("src") {
                src = src.or(Some(value));
            }
        }
    }

    /// Goes to the end tag of `name`, or to the end of the page.
    fn skip_text_of(&mut self, name: &str) {
        let rest = &self.html.as_bytes()[self.at..];
        let end = rest.windows(name.len() + 2).position(|part| {
            part.starts_with(b"</") && part[2..].eq_ignore_ascii_case(name.as_bytes())
        });
        self.at += end.unwrap_or(rest.len());
    }
}

impl<'a> Iterator for Tags<'a> {
    type Item = Tag<'a>;

    fn next(&mut self) -> Option<Tag<'a>> {
        loop {
            self.until(|byte| byte == b'<');
            let start = self.at;
            let rest = self.html.get(start + 1..)?;
            if rest.starts_with("!--") {
                // `<!-->` is a whole comment.
                self.at = start + 2 + rest[1..].find("-->")? + 3;
                continue;
            }
            let is_end = rest.starts_with('/');
            self.at = start + 1 + usize::from(is_end);
            if !self.next_byte()?.is_ascii_alphabetic() {
                continue;
            }
            let name = self.until(|byte| byte.is_ascii_whitespace() || matches!(byte, b'/' | b'>'));
            let src = self.attributes()?;
            let end = self.at;
            let holds_text = TEXT_ONLY.iter().find(|it| it.eq_ignore_ascii_case(name));
            if let (false, Some(name)) = (is_end, holds_text) {
                self.skip_text_of(name);
            }
            return Some(Tag {
                start,
                end,
                is_end,
                name,
                src,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ops::RangeInclusive;

    use super::*;

    /// The contact page of the example, with the two lines of the guide.
    const CONTACT: &str =
        include_str!("../../../examples/pages-sandbox/seeds/bakery/site/contact.html");
    const FORM: &str = "<impresspress-contact-form><a href=\"/b/contact/form\">Send us a \
                        message</a></impresspress-contact-form>";
    const SCRIPT: &str = "<script src=\"/b/contact/form.js\" defer></script>";

    fn mail(address: &str) -> FormChoice {
        FormChoice::Mail(address.parse().expect("an address"))
    }

    fn replaced(html: &str, choice: &FormChoice) -> String {
        let changed = apply(html, choice);
        assert!(!changed.still_mentions, "{}", changed.html);
        assert!(!changed.still_has_form, "{}", changed.html);
        changed.html
    }

    #[test]
    fn the_two_lines_of_the_guide_become_a_mail_link() {
        assert!(has_form(CONTACT));
        let html = replaced(CONTACT, &mail("hello@bakery.example"));
        assert!(!html.contains(ELEMENT) && !html.contains("form.js"));
        let link = "<a href=\"mailto:hello@bakery.example\">Send us a message: \
                    hello@bakery.example</a>";
        let expected = CONTACT.replace(FORM, link).replace(SCRIPT, "");
        assert_eq!(html, expected);
        assert!(!has_form(&html));
    }

    #[test]
    fn the_words_of_the_page_stay() {
        for (inside, words) in [
            (
                "<a href=\"/b/contact/form\">Schreiben Sie uns</a>",
                "Schreiben Sie uns: ",
            ),
            (
                "<a href='/b/contact/form'>\n  <b>Écrivez</b>\n</a>",
                "<b>Écrivez</b>: ",
            ),
            ("<a href=/b/contact/form>Or by mail:</a>", "Or by mail: "),
            ("<p>One moment</p>", ""),
            ("", ""),
        ] {
            let page = format!("<p>é</p><{ELEMENT}>{inside}</{ELEMENT}>ü");
            assert_eq!(
                replaced(&page, &mail(" ü@b.example\n")),
                format!("<p>é</p><a href=\"mailto:ü@b.example\">{words}ü@b.example</a>ü")
            );
        }
    }

    #[test]
    fn leaving_it_out_leaves_no_trace() {
        let html = replaced(CONTACT, &FormChoice::LeaveOut);
        assert_eq!(html, CONTACT.replace(FORM, "").replace(SCRIPT, ""));
    }

    #[test]
    fn keep_changes_nothing() {
        let kept = apply(CONTACT, &FormChoice::Keep);
        assert_eq!(kept.html, CONTACT);
        assert!(kept.still_mentions);
    }

    #[test]
    fn other_ways_to_write_it_are_found() {
        for (page, left) in [
            (
                "<IMPRESSPRESS-CONTACT-FORM CLASS='a>b'><A HREF='/b/contact/form'>x</A\
                 ></Impresspress-Contact-Form >.",
                ".",
            ),
            (
                "<impresspress-contact-form\n  id=\"form\"\n>\n<a\nhref=\"/b/contact/form\"\n>x\n\
                 </a>\n</impresspress-contact-form\n>.",
                ".",
            ),
            (
                "<head><SCRIPT defer SRC = '/b/contact/form.js'></SCRIPT ></head>\
                 <impresspress-contact-form></impresspress-contact-form>.",
                "<head></head>.",
            ),
            (
                "1<impresspress-contact-form>a</impresspress-contact-form>2\
                 <impresspress-contact-form>b</impresspress-contact-form>3",
                "123",
            ),
            // The script inside the form, from the page's own folder, by its
            // whole address, and with something after it.
            (
                "<impresspress-contact-form><script src=/b/contact/form.js></script>\
                 </impresspress-contact-form>.",
                ".",
            ),
            ("<script src=b/contact/form.js></script>.", "."),
            (
                "<script src=https://a.example/b/contact/form.js?v=2></script>.",
                ".",
            ),
        ] {
            assert_eq!(replaced(page, &FormChoice::LeaveOut), left, "{page}");
        }
    }

    #[test]
    fn what_is_no_form_stays() {
        for page in [
            "<!-- <impresspress-contact-form>x</impresspress-contact-form> -->",
            "<!--><p>a < b</p>",
            "<style>/* <impresspress-contact-form></impresspress-contact-form> */</style>",
            "<impresspress-contact-forms></impresspress-contact-forms>",
            "<p title=\"<impresspress-contact-form>\"></p></impresspress-contact-form>",
            "<script src=\"/js/form.js\"></script><script>1 < 2</script>",
            "<script type=\"application/ld+json\">{\"a\":\"/web/contact/form.js\"}</script>",
            "<p <",
            "</",
            "<!-- no end",
            "",
        ] {
            assert!(!has_form(page), "{page}");
            assert_eq!(replaced(page, &FormChoice::LeaveOut), page);
        }
    }

    /// Whoever looks at the page then sees what else speaks of the form.
    #[test]
    fn a_plain_link_to_the_form_is_reported() {
        let link = "<a href=\"/b/contact/form\">Write to us</a>";
        for choice in [FormChoice::LeaveOut, mail("a@b.example")] {
            let changed = apply(&format!("{link}{FORM}{SCRIPT}"), &choice);
            assert!(changed.still_mentions);
            assert!(changed.html.starts_with(link), "{}", changed.html);
            assert!(!has_form(&changed.html));
        }
        assert!(!has_form(link));
        assert!(mentions(b"<a href=\"b/contact/form\">\xfc</a>"));
        assert!(!mentions(b"<a href=\"/web/contact/form\">\xfc</a>"));
    }

    #[test]
    fn a_form_without_an_end_stays_and_is_reported() {
        let page = "<impresspress-contact-form><p>The rest of the page</p>";
        let changed = apply(page, &FormChoice::LeaveOut);
        assert_eq!(changed.html, page);
        assert!(changed.still_has_form);
        assert!(has_form(page));
    }

    /// What is between it and a whole one is the page's.
    #[test]
    fn a_form_without_an_end_takes_nothing_with_it() {
        for open in [
            "<impresspress-contact-form>",
            "<impresspress-contact-form />",
        ] {
            let page = format!("{open}<p>Open from 8 to 12</p>{FORM}{SCRIPT}<p>Bye</p>");
            let changed = apply(&page, &FormChoice::LeaveOut);
            assert_eq!(
                changed.html,
                format!("{open}<p>Open from 8 to 12</p><p>Bye</p>")
            );
            assert!(changed.still_has_form);
        }
    }

    #[test]
    fn an_address_cannot_add_markup_or_a_subject() {
        use RefusedAddress::{NotAnAddress, NotForALink};
        for (typed, refused) in [
            ("a@b.c\"><script>", NotAnAddress),
            ("a<b@c.d", NotAnAddress),
            ("a,b@c.d", NotAnAddress),
            ("a;b@c.d", NotAnAddress),
            ("a\\b@c.d", NotAnAddress),
            ("mailto:a@b.c", NotAnAddress),
            ("a@b.c\r\nx", NotAnAddress),
            ("a b@c.d", NotAnAddress),
            ("a@b@c.d", NotAnAddress),
            ("a@b", NotAnAddress),
            ("a@b..c", NotAnAddress),
            ("a@.b", NotAnAddress),
            ("hello@bakery.", NotAnAddress),
            ("@b.c", NotAnAddress),
            ("ab.c", NotAnAddress),
            ("", NotAnAddress),
            ("a@b.c?bcc=x", NotForALink),
            ("a&b@c.d", NotForALink),
            ("a%0a@b.c", NotForALink),
            ("a@b.c#x", NotForALink),
        ] {
            assert_eq!(typed.parse::<MailAddress>(), Err(refused), "{typed}");
        }
        assert!("o'brien+shop@b.example".parse::<MailAddress>().is_ok());
        let longest = format!("{}@b.example", "a".repeat(254 - "@b.example".len()));
        assert!(longest.parse::<MailAddress>().is_ok());
        assert!(format!("a{longest}").parse::<MailAddress>().is_err());
    }

    const INVISIBLE: [RangeInclusive<char>; 9] = [
        '\u{ad}'..='\u{ad}',
        '\u{34f}'..='\u{34f}',
        '\u{61c}'..='\u{61c}',
        '\u{180e}'..='\u{180e}',
        '\u{200b}'..='\u{200f}',
        '\u{202a}'..='\u{202e}',
        '\u{2060}'..='\u{206f}',
        '\u{fe00}'..='\u{fe0f}',
        '\u{feff}'..='\u{feff}',
    ];

    /// What people copy, and the tags, of which there are many.
    fn invisible() -> impl Iterator<Item = char> {
        let tags = '\u{e0000}'..='\u{e007f}';
        INVISIBLE.into_iter().flatten().chain(tags)
    }

    /// They come along when an address is copied from a page or a document.
    #[test]
    fn what_nobody_sees_around_an_address_is_not_part_of_it() {
        let address = MailAddress("hello@bakery.example".into());
        for invisible in invisible() {
            for typed in [
                format!("hello@bakery.example{invisible}"),
                format!("{invisible}hello@bakery.example"),
                format!(" {invisible} hello@bakery.example {invisible}\n"),
            ] {
                assert_eq!(typed.parse().as_ref(), Ok(&address), "{typed:?}");
            }
        }
    }

    /// The link would look right and lead to another address.
    #[test]
    fn what_nobody_sees_inside_an_address_is_refused() {
        for invisible in invisible() {
            for typed in [
                format!("hel{invisible}lo@bakery.example"),
                format!("hello@bak{invisible}ery.example"),
            ] {
                let refused = Err(RefusedAddress::NotAnAddress);
                assert_eq!(typed.parse::<MailAddress>(), refused, "{typed:?}");
            }
        }
    }

    /// Only a page whose form goes with a choice asks for one. The others are
    /// named, because they have to be changed.
    #[test]
    fn a_page_shows_a_form_that_can_be_replaced_or_stays_or_only_leads_there() {
        const LINK: &str = "<a href=\"/b/contact/form\">Write to us</a>";
        let replaced = InPage {
            can_be_replaced: true,
            ..InPage::default()
        };
        let stays = InPage {
            stays: true,
            ..InPage::default()
        };
        let leads_there = InPage {
            leads_there: true,
            ..InPage::default()
        };
        let not_utf8 = |html: &str| [html.as_bytes(), b"\xe9"].concat();
        let open = format!("<{ELEMENT}>{LINK}");
        for (page, found) in [
            (b"<h1>hi</h1>".to_vec(), InPage::default()),
            (not_utf8("<h1>hi</h1>"), InPage::default()),
            (CONTACT.into(), replaced),
            (LINK.into(), leads_there),
            (not_utf8(LINK), leads_there),
            (open.clone().into(), stays),
            (not_utf8(FORM), stays),
            (
                format!("{FORM}{LINK}").into(),
                InPage {
                    leads_there: true,
                    ..replaced
                },
            ),
            (
                format!("{FORM}{open}").into(),
                InPage {
                    stays: true,
                    ..replaced
                },
            ),
        ] {
            let html = String::from_utf8_lossy(&page);
            assert_eq!(look(&page), found, "{html}");
        }
    }
}
