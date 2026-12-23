//! Who tickets are about on the staff side: who one may be assigned to, and
//! the names behind the account ids a ticket and its timeline store.
//!
//! Every route that works a ticket is `Admin` (`super::ROUTES`), which the
//! router admits by the `admin` role. So the people who can work a ticket are
//! exactly the holders of that role whose account can sign in, and
//! [`assignable`] is the one place that says so: the pickers offer its answer
//! and `service::update_workflow`, which both the page form and the JSON API
//! write through, accepts nothing else.

use std::collections::HashMap;

use wafer_run::{context::Context, WaferError};

use super::repo::AssigneeFilter;
use crate::{
    blocks::auth::repo::users::{self, InitialRole, UserIdentity},
    platform_state::user_roles,
};

/// The `assignee_id` filter value for tickets with no assignee; an empty
/// filter means "any". Account ids are UUIDs, so none is this word.
pub const UNASSIGNED: &str = "unassigned";

/// The `assignee_id` filter value for tickets whose assignee is not one of
/// [`assignable`]: someone who has left, or an id no account has. These are
/// the tickets that need reassigning.
pub const NOT_ADMINISTRATOR: &str = "not-administrator";

/// The tickets the `assignee_id` filter value `value` selects. `assignable`
/// is [`assignable`]'s answer, which only [`NOT_ADMINISTRATOR`] reads.
pub fn assignee_filter<'a>(value: &'a str, assignable: &'a [UserIdentity]) -> AssigneeFilter<'a> {
    match value {
        "" => AssigneeFilter::Any,
        UNASSIGNED => AssigneeFilter::Unassigned,
        NOT_ADMINISTRATOR => {
            AssigneeFilter::NoneOf(assignable.iter().map(|person| person.id.as_str()).collect())
        }
        id => AssigneeFilter::Is(id),
    }
}

/// Accounts by id, for naming the ids a page shows.
pub type People = HashMap<String, UserIdentity>;

/// Everyone a ticket may be assigned to, by name.
pub async fn assignable(ctx: &dyn Context) -> Result<Vec<UserIdentity>, WaferError> {
    let grants = user_roles::list_by_role(ctx, InitialRole::Admin.as_str()).await?;
    let ids: Vec<&str> = grants.iter().map(|grant| grant.user_id.as_str()).collect();
    let mut people: Vec<UserIdentity> = users::identities_by_id(ctx, &ids)
        .await?
        .into_values()
        .filter(|person| person.active)
        .collect();
    people.sort_by_cached_key(|person| (short_name(person).to_lowercase(), person.id.clone()));
    Ok(people)
}

/// The accounts behind `ids`; an id with no account is absent.
pub async fn named(ctx: &dyn Context, ids: &[&str]) -> Result<People, WaferError> {
    users::identities_by_id(ctx, ids).await
}

/// `person` in a list to choose from: `Ana Lopez (ana@example.com)`, or the
/// address alone when the account has no name of its own.
pub fn full_name(person: &UserIdentity) -> String {
    if person.name.is_empty() || person.name == person.email {
        person.email.clone()
    } else {
        format!("{} ({})", person.name, person.email)
    }
}

/// `person` in running text: the name, or the address when there is none.
pub fn short_name(person: &UserIdentity) -> &str {
    if person.name.is_empty() {
        &person.email
    } else {
        &person.name
    }
}

/// A stored value no account has as its id.
pub fn unknown(stored: &str) -> String {
    format!("Unknown ({stored})")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{seed_user, TestContext};

    /// Exactly the active administrators, by name: not a plain user, not a
    /// disabled or deleted administrator. Read as the tickets block, so its
    /// grants on both tables are exercised too.
    #[tokio::test]
    async fn only_active_administrators_are_assignable() {
        let ctx = TestContext::with_tickets().await;
        let admin = |email: &'static str, name: &'static str| {
            seed_user(email).display_name(name).role(InitialRole::Admin)
        };
        let fixture = ctx.fixture();
        admin("zoe@example.com", "Zoe").insert(&fixture).await;
        admin("ana@example.com", "ana").insert(&fixture).await;
        seed_user("user@example.com").insert(&fixture).await;
        let disabled = admin("off@example.com", "Off").insert(&fixture).await;
        users::set_disabled(&fixture, &disabled.id, true)
            .await
            .expect("disable");
        let deleted = admin("gone@example.com", "Gone").insert(&fixture).await;
        users::soft_delete(&fixture, &deleted.id)
            .await
            .expect("delete");

        let offered: Vec<String> = assignable(&ctx)
            .await
            .expect("assignable")
            .iter()
            .map(full_name)
            .collect();
        assert_eq!(offered, ["ana (ana@example.com)", "Zoe (zoe@example.com)"]);
    }

    #[test]
    fn an_account_without_a_name_is_its_address() {
        let mut person = UserIdentity {
            id: "u1".into(),
            email: "ana@example.com".into(),
            name: String::new(),
            active: true,
        };
        assert_eq!(full_name(&person), "ana@example.com");
        assert_eq!(short_name(&person), "ana@example.com");
        person.name = person.email.clone();
        assert_eq!(full_name(&person), "ana@example.com");
    }
}
