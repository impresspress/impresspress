//! Credentials that travel in a URL path: how one is minted, and how the
//! request log recognises one.
//!
//! A share link's token is a bearer credential, and a URL is copied, cut,
//! wrapped and mistyped. Where a token ends up in a path, and how the request
//! was answered, says nothing about whether it is one; its shape does. So the
//! two halves live here together: a credential that travels in a URL path is
//! made by [`mint`], and [`redact_path`] and [`redact_text`] take that shape
//! out of what the request log stores.
//!
//! The contract is that a credential of another shape (shorter, or in another
//! alphabet) is invisible to the log. A new one is minted here, or the
//! recogniser learns its shape in the same change.

use std::borrow::Cow;

use wafer_core::clients::crypto;
use wafer_run::{context::Context, WaferError};

use crate::util::hex_encode;

/// Random bytes in a capability. 256 bits of CSPRNG output is what makes it
/// unguessable, which is the whole of its secrecy: it names one row, and is
/// not a signed assertion about it.
const CAPABILITY_BYTES: usize = 32;

/// The run of consecutive hex digits that marks a capability.
///
/// A capability has 64 hex digits of 4 bits each. A fragment too short to be
/// recognised has at most 39 of them, which leaves 25 digits, 100 bits,
/// unknown: not worth guessing at.
///
/// It is also above the 32 digits of a UUID, dashed or not, so record ids stay
/// readable in the log. What it does catch besides capabilities is a digest in
/// a name (40 digits of SHA-1, 64 of SHA-256) and a name made of two ids. That
/// is the cheap direction: such a row loses one segment, where a missed
/// capability is a live credential in a table that several pages read.
const RECOGNISED_RUN: usize = 40;

const _: () = assert!(RECOGNISED_RUN <= CAPABILITY_BYTES * 2);

/// How many layers of percent-encoding are undone before looking for a run.
///
/// Stopping early hides nothing: an escape that is left over is itself hex
/// digits once its `%` is dropped, so it lengthens a run and never breaks one.
const DECODE_LAYERS: usize = 4;

/// What the request log stores in place of a path segment, or a word of an
/// error message, that carries a capability.
///
/// Not `{token}`: outside the capability's own route that would read as a
/// route template nothing declares. It cannot be a name from a URL either,
/// because a URL carries `<` and `>` percent-encoded.
pub const REDACTED: &str = "<redacted>";

/// Mint a capability: [`CAPABILITY_BYTES`] from the CSPRNG, hex-encoded.
///
/// The calling block must list `wafer-run/crypto` in its `requires`.
pub async fn mint(ctx: &dyn Context) -> Result<String, WaferError> {
    crypto::random_bytes(ctx, CAPABILITY_BYTES)
        .await
        .map(|bytes| hex_encode(&bytes))
}

/// Whether `segment` carries a capability, or enough of one to matter: once
/// percent-decoded and stripped of everything that is not an ASCII letter or
/// digit, it has [`RECOGNISED_RUN`] consecutive hex digits.
///
/// Decoding comes first so that an encoded separator (`direct%2F<token>`,
/// `direct%252F<token>`) parts the token from what precedes it, and so that a
/// name in another script, whose escapes are hex digits, is not taken for one.
/// Punctuation is dropped because a mail client that wraps a long link leaves
/// a space, a newline or a `=` in the middle of the token.
///
/// A letter outside `a`–`f` does end a run, so a token someone broke up with
/// one is not recognised.
fn carries_capability(segment: &str) -> bool {
    // Most segments are shorter than the run they would need.
    if segment.len() < RECOGNISED_RUN {
        return false;
    }
    let mut bytes = Cow::Borrowed(segment.as_bytes());
    for _ in 0..DECODE_LAYERS {
        if !bytes.contains(&b'%') {
            break;
        }
        let decoded = percent_encoding::percent_decode(&bytes).collect();
        bytes = Cow::Owned(decoded);
    }
    let mut run = 0;
    for byte in bytes.iter().filter(|byte| byte.is_ascii_alphanumeric()) {
        run = if byte.is_ascii_hexdigit() { run + 1 } else { 0 };
        if run == RECOGNISED_RUN {
            return true;
        }
    }
    false
}

/// `path` with every segment that carries a capability replaced by
/// [`REDACTED`]. The whole segment goes, so nothing glued to the capability
/// stays behind.
pub fn redact_path(path: &str) -> Cow<'_, str> {
    if !path.split('/').any(carries_capability) {
        return Cow::Borrowed(path);
    }
    let segments: Vec<&str> = path
        .split('/')
        .map(|segment| {
            if carries_capability(segment) {
                REDACTED
            } else {
                segment
            }
        })
        .collect();
    Cow::Owned(segments.join("/"))
}

/// [`redact_path`] for prose that may quote part of a path, such as an error
/// message: a word that carries a capability is replaced. Where only several
/// words together carry one, everything between the slashes around them is.
pub fn redact_text(text: &str) -> Cow<'_, str> {
    if !text.split('/').any(carries_capability) {
        return Cow::Borrowed(text);
    }
    let words = text
        .split('/')
        .map(|piece| {
            piece
                .split(' ')
                .map(|word| {
                    if carries_capability(word) {
                        REDACTED
                    } else {
                        word
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("/");
    Cow::Owned(redact_path(&words).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestContext;

    const TOKEN: &str = "9f3c21aa77b4e5d10c86fe42ab915d370e6b28c4d1f7935a8b60e2479cad31f5";

    #[test]
    fn a_capability_is_recognised_by_its_shape() {
        let (head, tail) = TOKEN.split_at(30);
        for (segment, carries) in [
            (TOKEN.to_string(), true),
            (TOKEN.to_ascii_uppercase(), true),
            (format!("direct%2F{TOKEN}"), true),
            (format!("direct%252F{TOKEN}"), true),
            (format!("direct%25252525252F{TOKEN}"), true),
            (format!("{TOKEN}.pdf"), true),
            (format!("{head}%20{tail}"), true),
            (format!("{head}%0A{tail}"), true),
            (format!("{head}={tail}"), true),
            (format!("{head}%3D%0D%0A{tail}"), true),
            (format!("{head}%FF{tail}"), true),
            (TOKEN[..40].to_string(), true),
            (TOKEN[..39].to_string(), false),
            (format!("{}%2F.-_", &TOKEN[..39]), false),
            // A SHA-256 in a file name is taken for a capability on purpose.
            (
                "backup-e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855.tar"
                    .to_string(),
                true,
            ),
            ("01a29c75-11cd-7823-b265-fe6847e2872c".to_string(), false),
            ("01a29c7511cd7823b265fe6847e2872c".to_string(), false),
            ("IMG_20261222_063700.jpg".to_string(), false),
            // A name in another script is hex digits only while it is encoded.
            (
                "%E3%82%B9%E3%82%AF%E3%83%AA%E3%83%BC%E3%83%B3%E3%82%B7%E3%83%A7.png".to_string(),
                false,
            ),
            (String::new(), false),
        ] {
            assert_eq!(carries_capability(&segment), carries, "{segment}");
        }
    }

    #[test]
    fn only_the_segment_or_word_that_carries_a_capability_is_replaced() {
        assert_eq!(
            redact_path(&format!("/b/storage//photos/x-{TOKEN}.pdf/")),
            "/b/storage//photos/<redacted>/"
        );
        assert!(matches!(
            redact_path("/b/storage/photos/"),
            Cow::Borrowed("/b/storage/photos/")
        ));
        assert_eq!(
            redact_text(&format!("get photos/{TOKEN}: timed out after 30s")),
            "get photos/<redacted> timed out after 30s"
        );
        let (head, tail) = TOKEN.split_at(30);
        assert_eq!(
            redact_text(&format!("get photos/{head} {tail}")),
            "get photos/<redacted>"
        );
        assert!(matches!(
            redact_text("Object not found"),
            Cow::Borrowed("Object not found")
        ));
    }

    #[tokio::test]
    async fn a_minted_capability_is_recognised() {
        let ctx = TestContext::with_auth_and_crypto().await;
        let first = mint(&ctx).await.expect("mint");
        assert!(carries_capability(&first), "{first}");
        assert_ne!(first, mint(&ctx).await.expect("mint"));
    }
}
