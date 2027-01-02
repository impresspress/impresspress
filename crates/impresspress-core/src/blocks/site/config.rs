//! The settings of the site block: how much a site holds, the code that makes
//! its key, and the sandboxes it takes pages from.

use wafer_core::clients::config;
use wafer_run::{context::Context, ConfigVar, ErrorCode, WaferError};

use crate::{config_vars::ConfigValueRule, pages_site::Limits, site_address::SiteOrigin};

pub const MAX_FILES_KEY: &str = "IMPRESSPRESS__SITE__MAX_FILES";
pub const MAX_SITE_MB_KEY: &str = "IMPRESSPRESS__SITE__MAX_SITE_MB";
pub const MAX_FILE_KB_KEY: &str = "IMPRESSPRESS__SITE__MAX_FILE_KB";
pub const CODE_FINGERPRINT_KEY: &str = "IMPRESSPRESS__SITE__CODE_FINGERPRINT";
pub const SANDBOX_ADDRESSES_KEY: &str = "IMPRESSPRESS__SITE__SANDBOX_ADDRESSES";

const MOST_FILES: u32 = 2_000;
const MOST_SITE_MB: u32 = 100;
const MOST_FILE_KB: u32 = 8_192;

/// Most bytes a stored file can have, whatever [`MAX_FILE_KB_KEY`] says now.
/// Files are read with this one: a site stays as it is when the setting is
/// lowered.
pub const MOST_FILE_BYTES: usize = MOST_FILE_KB as usize * 1024;

/// Where a site takes pages from when [`SANDBOX_ADDRESSES_KEY`] is empty: two
/// addresses of one sandbox. A browser keeps what was built under the address
/// where that was done, so both stay. A site is changed at the first.
pub(super) const SANDBOXES: &str =
    "https://build.impresspress.org https://sandbox.impresspress.org";

/// The settings the block declares.
pub fn config_vars() -> Vec<ConfigVar> {
    let standard = Limits::STANDARD;
    vec![
        ConfigVar::new(
            MAX_FILES_KEY,
            &format!("How many files the site can have. A whole number from 1 to {MOST_FILES}."),
            &standard.max_files.to_string(),
        )
        .name("Most files"),
        ConfigVar::new(
            MAX_SITE_MB_KEY,
            &format!(
                "How large the site can be, in MB. A whole number from 1 to {MOST_SITE_MB}. The \
                 {} versions before the one that is online stay for Undo, and can take that much \
                 room each.",
                super::EARLIER_VERSIONS
            ),
            &(standard.max_site_bytes / (1024 * 1024)).to_string(),
        )
        .name("Largest site (MB)"),
        ConfigVar::new(
            MAX_FILE_KB_KEY,
            &format!("How large one file can be, in KB. A whole number from 1 to {MOST_FILE_KB}."),
            &(standard.max_file_bytes / 1024).to_string(),
        )
        .name("Largest file (KB)"),
        ConfigVar::new(
            CODE_FINGERPRINT_KEY,
            "The SHA-256 of the one-time code that makes the key of the site, as 64 hex digits \
             in lower case. Set a fresh one when the key is lost.",
            "",
        )
        .name("Fingerprint of the one-time code")
        .optional(),
        ConfigVar::new(
            SANDBOX_ADDRESSES_KEY,
            "The addresses where pages for this site are built, separated by spaces. It takes \
             pages from each of them, and \"Change this site\" opens the first. Each starts \
             with https://, or with http:// on this computer, and has no path.",
            SANDBOXES,
        )
        .name("Sandbox addresses")
        .optional(),
    ]
}

/// What a value of each setting has to be. Empty is unset.
pub fn config_value_rules() -> Vec<ConfigValueRule> {
    vec![
        ConfigValueRule::new(MAX_FILES_KEY, |value| whole(value, MOST_FILES).map(drop)),
        ConfigValueRule::new(MAX_SITE_MB_KEY, |value| {
            whole(value, MOST_SITE_MB).map(drop)
        }),
        ConfigValueRule::new(MAX_FILE_KB_KEY, |value| {
            whole(value, MOST_FILE_KB).map(drop)
        }),
        ConfigValueRule::new(CODE_FINGERPRINT_KEY, check_fingerprint),
        ConfigValueRule::new(SANDBOX_ADDRESSES_KEY, check_addresses),
    ]
}

/// `value` as a whole number from 1 to `most`, `None` when it is empty.
fn whole(value: &str, most: u32) -> Result<Option<u32>, String> {
    if value.is_empty() {
        return Ok(None);
    }
    match value.parse() {
        Ok(number) if (1..=most).contains(&number) => Ok(Some(number)),
        _ => Err(format!("must be a whole number from 1 to {most}")),
    }
}

/// Whether `text` is a SHA-256 as this block writes one.
pub(super) fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn check_fingerprint(value: &str) -> Result<(), String> {
    if value.is_empty() || is_sha256(value) {
        return Ok(());
    }
    Err("must be 64 hex digits in lower case".into())
}

fn check_addresses(value: &str) -> Result<(), String> {
    for address in value.split_whitespace() {
        // As a browser writes it in `Origin`, because that is what it is
        // compared with.
        let usable = SiteOrigin::parse(address).is_ok_and(|origin| {
            origin.as_str() == address && (origin.is_https() || origin.is_loopback())
        });
        if !usable {
            return Err(
                "must be addresses such as https://build.example.com, separated by spaces: in \
                 lower case, without a path, and with http:// only on this computer"
                    .into(),
            );
        }
    }
    Ok(())
}

/// How much the site holds.
pub async fn limits(ctx: &dyn Context) -> Result<Limits, WaferError> {
    let standard = Limits::STANDARD;
    let files = number(ctx, MAX_FILES_KEY, MOST_FILES).await?;
    let site_mb = number(ctx, MAX_SITE_MB_KEY, MOST_SITE_MB).await?;
    let file_kb = number(ctx, MAX_FILE_KB_KEY, MOST_FILE_KB).await?;
    Ok(Limits {
        max_files: files.map_or(standard.max_files, |n| n as usize),
        max_site_bytes: site_mb.map_or(standard.max_site_bytes, |n| u64::from(n) * 1024 * 1024),
        max_file_bytes: file_kb.map_or(standard.max_file_bytes, |n| n as usize * 1024),
    })
}

/// The addresses of the sandboxes whose pages the site takes, separated by
/// spaces.
pub(super) async fn sandbox_addresses(ctx: &dyn Context) -> Result<String, WaferError> {
    let addresses = config::get_default(ctx, SANDBOX_ADDRESSES_KEY, "").await?;
    Ok(if addresses.trim().is_empty() {
        SANDBOXES.to_string()
    } else {
        addresses
    })
}

async fn number(ctx: &dyn Context, key: &str, most: u32) -> Result<Option<u32>, WaferError> {
    whole(&config::get_default(ctx, key, "").await?, most)
        .map_err(|why| WaferError::new(ErrorCode::FailedPrecondition, format!("{key} {why}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config_vars::{check_config_value, is_declared_key},
        test_support::TestContext,
    };

    fn takes(key: &str, values: &[&str]) {
        for value in values {
            assert_eq!(check_config_value(key, value), Ok(()), "{key}={value:?}");
        }
    }

    fn refuses(key: &str, values: &[&str]) {
        for value in values {
            assert!(check_config_value(key, value).is_err(), "{key}={value:?}");
        }
    }

    #[test]
    fn every_setting_is_declared_and_its_default_is_a_value_it_takes() {
        for var in config_vars() {
            assert!(is_declared_key(&var.key), "{}", var.key);
            takes(&var.key, &["", &var.default]);
        }
    }

    #[test]
    fn a_size_is_a_whole_number_within_its_range() {
        for (key, most, above) in [
            (MAX_FILES_KEY, "2000", "2001"),
            (MAX_SITE_MB_KEY, "100", "101"),
            (MAX_FILE_KB_KEY, "8192", "8193"),
        ] {
            takes(key, &["1", most]);
            refuses(key, &["0", above, "-1", "1.5", "many"]);
        }
    }

    #[test]
    fn a_fingerprint_is_64_hex_digits_in_lower_case() {
        takes(CODE_FINGERPRINT_KEY, &[&"0a".repeat(32)]);
        refuses(
            CODE_FINGERPRINT_KEY,
            &["0a", &"0A".repeat(32), &"0g".repeat(32), &"0a".repeat(33)],
        );
    }

    #[test]
    fn a_sandbox_address_is_an_origin_on_https_or_on_this_computer() {
        takes(
            SANDBOX_ADDRESSES_KEY,
            &[
                "https://a.example https://b.example:8443",
                "http://localhost:8788 http://127.0.0.1:8788",
            ],
        );
        refuses(
            SANDBOX_ADDRESSES_KEY,
            &[
                "https://a.example/",
                "https://a.example/sandbox",
                "https://A.example",
                "https://*.example",
                "*",
                "http://a.example",
                "http://192.168.1.20:8788",
                "https://a.example, https://b.example",
            ],
        );
    }

    #[tokio::test]
    async fn the_sizes_are_the_standard_ones_until_they_are_set() {
        let mut ctx = TestContext::with_site().await;
        assert_eq!(limits(&ctx).await.expect("limits"), Limits::STANDARD);
        ctx.set_config(MAX_FILES_KEY, "600");
        ctx.set_config(MAX_SITE_MB_KEY, "20");
        ctx.set_config(MAX_FILE_KB_KEY, "1024");
        let raised = Limits {
            max_files: 600,
            max_site_bytes: 20 * 1024 * 1024,
            max_file_bytes: 1024 * 1024,
        };
        assert_eq!(limits(&ctx).await.expect("limits"), raised);
    }
}
