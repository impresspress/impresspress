//! The field of a public form that nobody sees, so only a program that fills in
//! everything fills it in.
//!
//! It counts in the post of the plain form only. No field of a JSON body is
//! hidden, so what was sent there is taken.

use maud::{html, Markup};

/// The field's name. It is not `website`, which password managers fill in and
/// a form of somebody's own may ask for: a person would be thanked for
/// something that is not stored.
pub const HIDDEN_FIELD: &str = "leave_empty";

/// The field, for a form that a browser shows as a page.
pub fn hidden_field() -> Markup {
    html! {
        div .honeypot aria-hidden="true" {
            label for="leave-empty" { "Leave this field empty" }
            input #leave-empty type="text" name=(HIDDEN_FIELD) tabindex="-1" autocomplete="off";
        }
    }
}

/// Whether a post of the plain form with `value` in the field comes from such
/// a program.
pub fn is_filled_in(value: &str) -> bool {
    !value.trim().is_empty()
}
