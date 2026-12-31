//! The key of the site's owner, `impresspress__site__keys`.
//!
//! The row with the highest number is the site's key. A one-time code makes
//! the first one, and a fresh code makes the next one when it is lost: the
//! setting [`config::CODE_FINGERPRINT_KEY`] says which code that is, and a
//! code is used once a row names it. The row holds what [`sha256_hex`] makes
//! of the two, so nothing that is stored opens the site. That is no password
//! hash: a key and a code are 160 random bits, which nobody guesses.

use serde_json::json;
use wafer_block::{
    db::{Filter, FilterOp, ListOptions, SortField},
    wire::database::OnConflict,
};
use wafer_block_crypto::primitives::constant_time_eq;
use wafer_core::clients::{
    config as settings,
    database::{self as db, Record},
};
use wafer_run::{context::Context, ErrorCode, WaferError};

use super::{config::CODE_FINGERPRINT_KEY, store::timestamp};
use crate::{
    blocks::errors::db_failed,
    util::{sha256_hex, RecordExt},
};

pub const TABLE: &str = "impresspress__site__keys";

/// What a key starts with. `assets/secrets.js` makes them.
const KEY: &str = "site_";
/// What a one-time code starts with.
const CODE: &str = "code_";
/// What follows: this many digits of Crockford's base32, in lower case.
const DIGITS: usize = 32;
const BASE32: &[u8] = b"0123456789abcdefghjkmnpqrstvwxyz";

/// A fresh one-time code. No `Debug`: it holds the secret itself.
pub struct NewCode {
    pub code: String,
    /// What [`CODE_FINGERPRINT_KEY`] has to hold for the code to be good.
    pub fingerprint: String,
}

/// Make a one-time code from the system's random source, for a program that
/// starts a site and shows its owner the link.
pub fn new_code() -> Result<NewCode, getrandom::Error> {
    let mut random = [0u8; DIGITS];
    getrandom::getrandom(&mut random)?;
    // 32 digits, so each is as likely as any other.
    let digits = random.map(|byte| char::from(BASE32[usize::from(byte) % BASE32.len()]));
    let code: String = CODE.chars().chain(digits).collect();
    let fingerprint = sha256_hex(code.as_bytes());
    Ok(NewCode { code, fingerprint })
}

/// What lets somebody set a new key. No `Debug`: it holds the secret itself.
pub enum Authority {
    /// The one-time code of the setting.
    Code(String),
    /// The key the site has now.
    Current(String),
}

/// Why no key was set. The site has the one it had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRefusal {
    /// The code is not the setting's, or the key is not the site's.
    Wrong,
    /// Another key was made with this code.
    CodeUsed,
    /// The new key has not the shape of one.
    Shape,
}

/// The fingerprint of `text`, `None` when it has not the shape of a secret
/// that starts with `prefix`.
fn fingerprint(text: &str, prefix: &str) -> Option<String> {
    let text = text.trim().to_ascii_lowercase();
    let digits = text.strip_prefix(prefix)?;
    let has_shape = digits.len() == DIGITS && digits.bytes().all(|b| BASE32.contains(&b));
    has_shape.then(|| sha256_hex(text.as_bytes()))
}

fn is_same(one: &str, other: &str) -> bool {
    constant_time_eq(one.as_bytes(), other.as_bytes())
}

/// The newest key that `filters` leave.
async fn newest(ctx: &dyn Context, filters: Vec<Filter>) -> Result<Option<Record>, WaferError> {
    let newest = ListOptions {
        filters,
        sort: vec![SortField {
            field: "number".into(),
            desc: true,
        }],
        limit: Some(1),
        skip_count: true,
        ..Default::default()
    };
    let rows = db::list(ctx, TABLE, &newest)
        .await
        .map_err(|e| db_failed("site: read the key", e))?;
    Ok(rows.records.into_iter().next())
}

/// The number of the site's key, `None` before the first.
pub async fn current(ctx: &dyn Context) -> Result<Option<i64>, WaferError> {
    let key = newest(ctx, Vec::new()).await?;
    Ok(key.map(|key| key.i64_field("number")))
}

/// The number of the site's key, when `key` is it.
pub async fn check_key(ctx: &dyn Context, key: &str) -> Result<Option<i64>, WaferError> {
    let Some(key) = fingerprint(key, KEY) else {
        return Ok(None);
    };
    let current = newest(ctx, Vec::new()).await?;
    Ok(current
        .filter(|current| is_same(current.str_field("key_hash"), &key))
        .map(|current| current.i64_field("number")))
}

/// Why no key can be made with this one-time `code`, `None` when one can. It
/// writes nothing, and the code is as good as before.
pub async fn check_code(ctx: &dyn Context, code: &str) -> Result<Option<KeyRefusal>, WaferError> {
    let Some(code) = fingerprint(code, CODE) else {
        return Ok(Some(KeyRefusal::Wrong));
    };
    Ok(match judge_code(ctx, &code).await? {
        JudgedCode::Good => None,
        JudgedCode::MadeKey(_) => Some(KeyRefusal::CodeUsed),
        JudgedCode::Wrong => Some(KeyRefusal::Wrong),
    })
}

/// Make `key` the site's key, and say its number. It ends every session of the
/// one before.
///
/// Whoever sends the key that the site already has gets its number as well,
/// if the code is the one it was made with: that is somebody who did not get
/// the answer the first time.
pub async fn set_key(
    ctx: &dyn Context,
    authority: Authority,
    key: &str,
) -> Result<Result<i64, KeyRefusal>, WaferError> {
    let authority = match &authority {
        Authority::Code(code) => fingerprint(code, CODE).map(Proof::Code),
        Authority::Current(current) => fingerprint(current, KEY).map(Proof::Current),
    };
    let Some(authority) = authority else {
        return Ok(Err(KeyRefusal::Wrong));
    };
    let Some(key) = fingerprint(key, KEY) else {
        return Ok(Err(KeyRefusal::Shape));
    };
    // The second time, the row of whoever was faster is there to be read, by
    // both reads.
    for _ in 0..2 {
        let number = match judge(ctx, &authority, &key).await? {
            Judged::Overtaken => continue,
            Judged::IsTheKey(number) => return Ok(Ok(number)),
            Judged::Refused(why) => return Ok(Err(why)),
            Judged::Next(number) => number,
        };
        if insert(ctx, number, &key, &authority).await? {
            return Ok(Ok(number));
        }
    }
    Err(WaferError::new(
        ErrorCode::Unavailable,
        "the key of the site was changed at the same moment",
    ))
}

/// An [`Authority`] by its fingerprint.
enum Proof {
    Code(String),
    Current(String),
}

enum Judged {
    /// The site has this key already.
    IsTheKey(i64),
    Refused(KeyRefusal),
    /// The key can be set, with this number.
    Next(i64),
    /// A key was made between the two reads, so they do not fit together.
    Overtaken,
}

enum JudgedCode {
    /// It is the setting's, and no key was made with it.
    Good,
    /// The key with this number was made with it.
    MadeKey(i64),
    Wrong,
}

/// What the one-time code with this fingerprint is good for.
async fn judge_code(ctx: &dyn Context, code: &str) -> Result<JudgedCode, WaferError> {
    let names_it = Filter {
        field: "code_hash".into(),
        operator: FilterOp::Equal,
        value: json!(code),
    };
    if let Some(used) = newest(ctx, vec![names_it]).await? {
        return Ok(JudgedCode::MadeKey(used.i64_field("number")));
    }
    let wanted = settings::get_default(ctx, CODE_FINGERPRINT_KEY, "").await?;
    Ok(if is_same(&wanted, code) {
        JudgedCode::Good
    } else {
        JudgedCode::Wrong
    })
}

/// The site's key is read before the row that names the code. A key made in
/// between has the number that this one then wants, so it is not made twice.
async fn judge(ctx: &dyn Context, proof: &Proof, key: &str) -> Result<Judged, WaferError> {
    let current = newest(ctx, Vec::new()).await?;
    let number = current.as_ref().map_or(0, |row| row.i64_field("number"));
    let has = |fingerprint: &str| {
        current
            .as_ref()
            .is_some_and(|row| is_same(row.str_field("key_hash"), fingerprint))
    };
    Ok(match proof {
        Proof::Current(_) if has(key) => Judged::IsTheKey(number),
        Proof::Current(current) if has(current) => Judged::Next(number + 1),
        Proof::Current(_) => Judged::Refused(KeyRefusal::Wrong),
        Proof::Code(code) => match judge_code(ctx, code).await? {
            JudgedCode::Good => Judged::Next(number + 1),
            JudgedCode::MadeKey(made) if made > number => Judged::Overtaken,
            JudgedCode::MadeKey(made) if made == number && has(key) => Judged::IsTheKey(number),
            JudgedCode::MadeKey(_) => Judged::Refused(KeyRefusal::CodeUsed),
            JudgedCode::Wrong => Judged::Refused(KeyRefusal::Wrong),
        },
    })
}

/// Whether the row was inserted, which it is not when its number is taken.
async fn insert(
    ctx: &dyn Context,
    number: i64,
    key: &str,
    proof: &Proof,
) -> Result<bool, WaferError> {
    let code = match proof {
        Proof::Code(code) => Some(code),
        Proof::Current(_) => None,
    };
    let now = timestamp(chrono::Utc::now());
    let row = [
        ("id", json!(uuid::Uuid::now_v7().to_string())),
        ("number", json!(number)),
        ("key_hash", json!(key)),
        ("code_hash", json!(code)),
        ("created_at", json!(now)),
        ("updated_at", json!(now)),
    ];
    let inserted = db::upsert_returning(
        ctx,
        TABLE,
        row.map(|(name, value)| (name.to_string(), value)).into(),
        vec!["number".into()],
        // No columns to set: `DO NOTHING` on a conflict.
        OnConflict::SetColumns(Vec::new()),
    )
    .await
    .map_err(|e| db_failed("site: set the key", e))?;
    Ok(inserted.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{
        AfterDbOpContext, CountingDbContext, RendezvousDbOpContext, TestContext,
    };

    const NEW: &str = "code_00000000000000000000000000000001";

    fn key(n: u8) -> String {
        format!("{KEY}{n:032}")
    }

    fn code() -> Authority {
        Authority::Code(NEW.into())
    }

    async fn waiting_for_its_key() -> TestContext {
        let mut ctx = TestContext::with_site().await;
        ctx.set_config(CODE_FINGERPRINT_KEY, &sha256_hex(NEW.as_bytes()));
        ctx
    }

    async fn keys(ctx: &TestContext) -> i64 {
        db::count(ctx, TABLE, &[]).await.expect("count the keys")
    }

    /// Both have read that there is no key and that the code is not used,
    /// before either sets one.
    #[tokio::test]
    async fn two_browsers_with_one_code_make_one_key() {
        let ctx = waiting_for_its_key().await;
        let at_once = RendezvousDbOpContext::new(ctx.clone(), "database.list", TABLE, 2);
        let (one, other) = (at_once.passing_first(1), at_once.passing_first(1));
        let (key_1, key_2) = (key(1), key(2));
        let (a, b) = tokio::join!(
            set_key(&one, code(), &key_1),
            set_key(&other, code(), &key_2),
        );
        let answers = [
            a.expect("the database works"),
            b.expect("the database works"),
        ];
        assert!(answers.contains(&Ok(1)), "{answers:?}");
        assert!(answers.contains(&Err(KeyRefusal::CodeUsed)), "{answers:?}");
        assert_eq!(keys(&ctx).await, 1);
    }

    /// One browser makes its key between the two reads of the other.
    #[tokio::test]
    async fn a_code_used_between_two_reads_makes_no_second_key() {
        let ctx = waiting_for_its_key().await;
        let faster = ctx.clone();
        let between = AfterDbOpContext::new(ctx.clone(), "database.list", TABLE, async move {
            let set = set_key(&faster, code(), &key(1)).await;
            assert_eq!(set.expect("the database works"), Ok(1));
        });
        let slower = set_key(&between, code(), &key(2)).await;
        assert_eq!(
            slower.expect("the database works"),
            Err(KeyRefusal::CodeUsed)
        );
        assert_eq!(keys(&ctx).await, 1);
    }

    /// The same browser asks again while its first request is still on the way,
    /// and that one makes the key between the two reads of the second.
    #[tokio::test]
    async fn the_same_key_set_between_two_reads_is_a_sign_in() {
        let ctx = waiting_for_its_key().await;
        let first = ctx.clone();
        let between = AfterDbOpContext::new(ctx.clone(), "database.list", TABLE, async move {
            let set = set_key(&first, code(), &key(1)).await;
            assert_eq!(set.expect("the database works"), Ok(1));
        });
        let again = set_key(&between, code(), &key(1)).await;
        assert_eq!(again.expect("the database works"), Ok(1));
        assert_eq!(keys(&ctx).await, 1);
    }

    #[tokio::test]
    async fn what_has_not_the_shape_is_refused_before_any_read() {
        let ctx = CountingDbContext::new(waiting_for_its_key().await);
        let good = key(1);
        let bad = [
            String::new(),
            good[5..].to_string(),
            good[..36].to_string(),
            format!("{good}0"),
            format!("{}u", &good[..36]),
            format!("{}é", &good[..35]),
            NEW.to_string(),
            sha256_hex(good.as_bytes()),
        ];
        for bad in &bad {
            assert_eq!(check_key(&ctx, bad).await.expect("no read"), None);
            let set = set_key(&ctx, code(), bad).await;
            assert_eq!(set.expect("no read"), Err(KeyRefusal::Shape));
            let set = set_key(&ctx, Authority::Current(bad.clone()), &good).await;
            assert_eq!(set.expect("no read"), Err(KeyRefusal::Wrong));
        }
        let set = set_key(&ctx, Authority::Code(good.clone()), &good).await;
        assert_eq!(set.expect("no read"), Err(KeyRefusal::Wrong));
        assert_eq!(ctx.calls(), 0);
    }

    #[tokio::test]
    async fn a_wrong_key_costs_one_read_and_writes_nothing() {
        let ctx = waiting_for_its_key().await;
        let set = set_key(&ctx, code(), &key(1)).await;
        assert_eq!(set.expect("the database works"), Ok(1));
        let counted = CountingDbContext::new(ctx.clone());
        for _ in 0..50 {
            let wrong = check_key(&counted, &key(2)).await;
            assert_eq!(wrong.expect("the database works"), None);
        }
        assert_eq!(counted.calls(), 50);
        let right = check_key(&counted, &key(1)).await;
        assert_eq!(right.expect("the database works"), Some(1));
        assert_eq!(keys(&ctx).await, 1);
    }

    #[tokio::test]
    async fn a_new_code_makes_a_key_with_its_fingerprint_in_the_setting() {
        let mut ctx = waiting_for_its_key().await;
        let one = new_code().expect("random bytes");
        let other = new_code().expect("random bytes");
        assert_ne!(one.code, other.code);
        ctx.set_config(CODE_FINGERPRINT_KEY, &one.fingerprint);
        let set = set_key(&ctx, Authority::Code(other.code), &key(1)).await;
        assert_eq!(set.expect("the database works"), Err(KeyRefusal::Wrong));
        let set = set_key(&ctx, Authority::Code(one.code), &key(1)).await;
        assert_eq!(set.expect("the database works"), Ok(1));
    }

    /// As somebody may type or paste it.
    #[tokio::test]
    async fn spaces_around_it_and_capitals_are_the_same_key() {
        let ctx = waiting_for_its_key().await;
        let set = set_key(&ctx, code(), &format!("{KEY}{:0>32}", "ab")).await;
        assert_eq!(set.expect("the database works"), Ok(1));
        let typed = format!(" SITE_{:0>32}\n", "AB");
        let right = check_key(&ctx, &typed).await;
        assert_eq!(right.expect("the database works"), Some(1));
    }
}
