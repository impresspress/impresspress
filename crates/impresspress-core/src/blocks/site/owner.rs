//! What is at `/b/site`, the page of the site's owner: which addresses, who
//! may use each, and what they answer.
//!
//! No answer here holds a key, a code or a session's token, except the cookie
//! that is made for the session. That goes for what a request got wrong too: a
//! body that cannot be read is answered without a word of it.

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::json;
use wafer_run::{context::Context, HttpMethod, InputStream, Message, OutputStream, WaferError};

use super::{
    download,
    guard::{Guard, Refused},
    keys::{self, Authority, KeyRefusal},
    messages, page, publish, sessions, with_headers, SiteShared,
};
use crate::{
    blocks::crud,
    endpoint_match::{self, EndpointRoute},
    http::{is_media_type, ok_json, ResponseBuilder},
    site_address,
};

#[derive(Clone, Copy)]
pub(super) enum Route {
    Page,
    Asset,
    State,
    CheckCode,
    SetKey,
    SignIn,
    SignOut,
    Versions,
    Check,
    PutFile,
    GetFile,
    Publish,
    Undo,
    Messages,
    TakeMessagesIn,
    MarkMessagesSeen,
    DeleteMessage,
    Download,
}

type Row = EndpointRoute<(Guard, Route)>;

const fn open(method: HttpMethod, template: &'static str, route: Route) -> Row {
    EndpointRoute::public(method, template, (Guard::Open, route))
}

const fn session(method: HttpMethod, template: &'static str, route: Route) -> Row {
    EndpointRoute::public(method, template, (Guard::Session, route))
}

/// The addresses, each with its [`Guard`]. For the router they are all public.
///
/// They declare no schema, so `/openapi.json` does not name them, and none is
/// a tool for an agent.
pub(super) const ROUTES: &[Row] = &[
    open(HttpMethod::Get, "/b/site/", Route::Page).summary("The page of the site's owner"),
    open(HttpMethod::Get, "/b/site/assets/{name}", Route::Asset)
        .summary("The script and the styles of that page"),
    open(HttpMethod::Get, "/b/site/api/state", Route::State)
        .summary("Whether the site has a key, and whether this browser is signed in"),
    open(HttpMethod::Post, "/b/site/api/code", Route::CheckCode)
        .summary("Whether a key can be made with a one-time code"),
    open(HttpMethod::Post, "/b/site/api/key", Route::SetKey)
        .summary("Set the key, with a one-time code or with the current key"),
    open(HttpMethod::Post, "/b/site/api/session", Route::SignIn).summary("Sign in with the key"),
    open(HttpMethod::Delete, "/b/site/api/session", Route::SignOut).summary("Sign out"),
    session(HttpMethod::Get, "/b/site/api/versions", Route::Versions).summary(
        "The version that is online, the one Undo brings back, the limits, and how many \
             messages are new",
    ),
    session(HttpMethod::Post, "/b/site/api/check", Route::Check)
        .summary("What publishing a list of files would change, and which files to send"),
    // `PUT`: the router has one word for the two.
    session(
        HttpMethod::Patch,
        "/b/site/api/files/{sha256}",
        Route::PutFile,
    )
    .summary("Send a file for a version to come"),
    session(
        HttpMethod::Get,
        "/b/site/api/files/{sha256}",
        Route::GetFile,
    )
    .summary("A file of a version that is kept"),
    session(HttpMethod::Post, "/b/site/api/versions", Route::Publish)
        .summary("Publish a list of files as the site"),
    session(HttpMethod::Post, "/b/site/api/undo", Route::Undo)
        .summary("Put the version before the live one back")
        .description(
            "Again, it goes back one more step, up to 20 versions in all. A version with a \
             damaged file cannot come back, and the answer then names the one before it. An \
             undo cannot be undone: the version it takes away is not kept.",
        ),
    session(HttpMethod::Get, "/b/site/api/messages", Route::Messages)
        .summary("The messages sent with the contact form, newest first"),
    session(
        HttpMethod::Post,
        "/b/site/api/messages",
        Route::TakeMessagesIn,
    )
    .summary("Take in messages of another site, 1 to 100 at a time"),
    session(
        HttpMethod::Post,
        "/b/site/api/seen",
        Route::MarkMessagesSeen,
    )
    .summary("Mark the messages as seen, up to the newest one that the page has shown"),
    session(
        HttpMethod::Delete,
        "/b/site/api/messages/{id}",
        Route::DeleteMessage,
    )
    .summary("Delete a message for good"),
    // `POST`, though it changes nothing: so no other page can ask for it.
    session(HttpMethod::Post, "/b/site/download", Route::Download)
        .summary("The site that is online as a zip, with its messages when they are asked for"),
];

/// The answer to `msg`. A browser keeps none of them, except the page's own
/// script and styles.
pub(super) async fn answer(
    ctx: &dyn Context,
    shared: &SiteShared,
    msg: &mut Message,
    input: InputStream,
) -> OutputStream {
    let (guard, route) = match endpoint_match::resolve(ctx, msg, ROUTES).await {
        Ok(row) => row,
        Err(not_found) => return with_headers(not_found, &[page::NO_STORE]).await,
    };
    let answer = match guard.admits(ctx, msg).await {
        Ok(Ok(())) => handle(route, ctx, shared, msg, input).await,
        Ok(Err(Refused::FromElsewhere)) => refused(403, "from_elsewhere"),
        Ok(Err(Refused::SignedOut)) => refused(401, "signed_out"),
        Err(e) => failed(e),
    };
    if matches!(route, Route::Asset) {
        return answer;
    }
    with_headers(answer, &[page::NO_STORE]).await
}

async fn handle(
    route: Route,
    ctx: &dyn Context,
    shared: &SiteShared,
    msg: &Message,
    input: InputStream,
) -> OutputStream {
    let answer = match route {
        Route::Page => page::page(ctx).await,
        Route::Asset => Ok(page::asset(ctx, msg).await),
        Route::State => state(ctx, msg).await.map(|state| ok_json(&state)),
        Route::CheckCode => Ok(check_code(ctx, msg, input).await),
        Route::SetKey => Ok(set_key(ctx, msg, input).await),
        Route::SignIn => Ok(sign_in(ctx, msg, input).await),
        Route::SignOut => sessions::end(ctx, msg)
            .await
            .map(|()| no_content(&sessions::no_cookie(msg))),
        Route::Versions => publish::online(ctx, msg).await,
        Route::Check => publish::check(ctx, msg, input).await,
        Route::PutFile => publish::put_file(ctx, shared, msg, input).await,
        Route::GetFile => publish::get_file(ctx, msg).await,
        Route::Publish => publish::publish(ctx, shared, msg, input).await,
        Route::Undo => publish::undo(ctx, shared, msg, input).await,
        Route::Messages => Ok(messages::list(ctx, msg).await),
        Route::TakeMessagesIn => messages::take_in(ctx, msg, input).await,
        Route::MarkMessagesSeen => messages::mark_seen(ctx, msg, input).await,
        Route::DeleteMessage => messages::delete(ctx, msg).await,
        Route::Download => download::download(ctx, msg, input).await,
    };
    answer.unwrap_or_else(failed)
}

/// `status` and a word that the page's script knows.
pub(super) fn refused(status: u16, why: &str) -> OutputStream {
    ResponseBuilder::new()
        .status(status)
        .json(&json!({ "error": why }))
}

fn failed(e: WaferError) -> OutputStream {
    crud::db_error_internal(e, "site: the owner's page was not answered")
}

fn no_content(cookie: &str) -> OutputStream {
    ResponseBuilder::new()
        .status(204)
        .set_cookie(cookie)
        .empty()
}

#[derive(Serialize)]
struct State {
    /// Whether the site has a key. Until then it waits for its owner.
    key_set: bool,
    signed_in: bool,
}

async fn state(ctx: &dyn Context, msg: &Message) -> Result<State, WaferError> {
    Ok(State {
        key_set: keys::current(ctx).await?.is_some(),
        signed_in: sessions::is_open(ctx, msg).await?,
    })
}

/// What `POST /b/site/api/key` takes: the new key, and one of the other two.
#[derive(Deserialize)]
struct NewKey {
    key: String,
    code: Option<String>,
    current: Option<String>,
}

#[derive(Deserialize)]
struct Key {
    key: String,
}

#[derive(Deserialize)]
struct Code {
    code: String,
}

/// The body of a request that carries a key or a code, or why it is not looked
/// at.
async fn with_a_secret<T: DeserializeOwned>(
    msg: &Message,
    input: InputStream,
) -> Result<T, OutputStream> {
    if !site_address::key_may_travel(msg) {
        return Err(refused(403, "needs_https"));
    }
    json_body(msg, input).await
}

/// The body of a request as JSON, or why it is not looked at.
pub(super) async fn json_body<T: DeserializeOwned>(
    msg: &Message,
    input: InputStream,
) -> Result<T, OutputStream> {
    if !is_media_type(msg.header("content-type"), "application/json") {
        return Err(refused(415, "not_json"));
    }
    let body = input
        .collect_to_bytes()
        .await
        .map_err(OutputStream::error)?;
    // The error of the parser can quote the body, so it goes nowhere.
    serde_json::from_slice(&body).map_err(|_| refused(400, "not_understood"))
}

fn no_key(why: KeyRefusal) -> OutputStream {
    match why {
        KeyRefusal::Wrong => refused(401, "wrong"),
        KeyRefusal::CodeUsed => refused(409, "code_used"),
        KeyRefusal::Shape => refused(400, "not_understood"),
    }
}

async fn check_code(ctx: &dyn Context, msg: &Message, input: InputStream) -> OutputStream {
    let sent: Code = match with_a_secret(msg, input).await {
        Ok(sent) => sent,
        Err(refused) => return refused,
    };
    match keys::check_code(ctx, &sent.code).await {
        Ok(None) => ResponseBuilder::new().status(204).empty(),
        Ok(Some(why)) => no_key(why),
        Err(e) => failed(e),
    }
}

async fn set_key(ctx: &dyn Context, msg: &Message, input: InputStream) -> OutputStream {
    let sent: NewKey = match with_a_secret(msg, input).await {
        Ok(sent) => sent,
        Err(refused) => return refused,
    };
    let authority = match (sent.code, sent.current) {
        (Some(code), None) => Authority::Code(code),
        (None, Some(current)) => Authority::Current(current),
        _ => return refused(400, "not_understood"),
    };
    match keys::set_key(ctx, authority, &sent.key).await {
        Ok(Ok(number)) => signed_in(ctx, msg, number).await,
        Ok(Err(why)) => no_key(why),
        Err(e) => failed(e),
    }
}

async fn sign_in(ctx: &dyn Context, msg: &Message, input: InputStream) -> OutputStream {
    let sent: Key = match with_a_secret(msg, input).await {
        Ok(sent) => sent,
        Err(refused) => return refused,
    };
    match keys::check_key(ctx, &sent.key).await {
        Ok(Some(number)) => signed_in(ctx, msg, number).await,
        Ok(None) => refused(401, "wrong"),
        Err(e) => failed(e),
    }
}

async fn signed_in(ctx: &dyn Context, msg: &Message, key_number: i64) -> OutputStream {
    match sessions::begin(ctx, key_number).await {
        Ok(token) => no_content(&sessions::cookie(msg, &token)),
        Err(e) => failed(e),
    }
}
