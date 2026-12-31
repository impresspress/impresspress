#![cfg(feature = "site")]
//! The addresses of a server that is a site of pages (`site::hooks`), built
//! with every block of the released program: those in `site_addresses.txt`, and
//! no other one. `/**` there is a file of the site at any address that is not
//! below `/b/`, and `GET` stands for `HEAD` too.
//!
//! `OPTIONS` tells nobody which addresses there are: the flow answers it with
//! an empty 204 at every address.

use std::{collections::BTreeSet, path::Path, process::Stdio, sync::Arc};

use impresspress_core::{
    blocks::{
        all_block_infos,
        auth::config::{BOOTSTRAP_ADMIN_EMAIL_KEY, BOOTSTRAP_ADMIN_PASSWORD_KEY},
    },
    config_vars::APP_NAME_KEY,
    routing::{OwnAnswer, ROUTES},
    test_support::SERVER_PATIENCE,
};
use impresspress_server::{
    site::{
        self,
        command::{self, Options},
    },
    AppHooks,
};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use wafer_run::{Block, BlockInfo, Context, InputStream, Message, OutputStream};

mod live_site;
use live_site::{publisher, storage_of, Server, NO_PAGES_YET};

/// What is said below `/b/` where nothing is.
const NO_PAGE: &str = "There is no page at this address.";

const METHODS: [&str; 7] = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"];

/// Addresses that somebody may try, on a site without a version.
const TRIED: &[&str] = &[
    "/",
    "/index",
    "/login",
    "/admin",
    "/favicon.ico",
    "/robots.txt",
    "/llms.txt",
    "/b",
    "/b/",
    "/b/nothing",
    "/b/auth/login",
    "/b/auth/signup",
    "/b/admin",
    "/b/admin/",
    "/b/inspector",
    "/b/inspector/ui",
    "/_inspector/ui",
    "/b/userportal",
    "/b/products",
    "/b/site/nothing",
    "/b/site/api",
    "/b/site/assets/",
    "/b/sites",
    "/b/webmcp/webmcp.js",
    "/b/webmcp/manifest.json",
    "/.well-known/agent.json",
    "/a2a",
];

/// Publish `files` as the site in `folder`.
async fn publish(folder: &Path, files: &[(&str, &'static str)]) {
    let files = files.iter().map(|(path, text)| (path.to_string(), *text));
    let server = Server::start(folder, &[], publisher(files.collect())).await;
    let (status, published) = server.page("/publish").await;
    assert_eq!(status, 200);
    assert!(published.starts_with("Ok(Ok("), "{published}");
    server.stop().await;
}

const FLOW_ROUTES: &str = "test/flow-routes";

/// Answers the routes of the flow as this runtime has them.
struct FlowRoutes;

#[wafer_block::wafer_async_trait]
impl Block for FlowRoutes {
    fn info(&self) -> BlockInfo {
        BlockInfo::new(FLOW_ROUTES, "0.0.1", "http-handler@v1", "reads the routes")
    }

    async fn handle(&self, ctx: &dyn Context, _: Message, _: InputStream) -> OutputStream {
        let routes = &ctx.block_configs()["wafer-run/router"]["routes"];
        OutputStream::respond(routes.to_string().into_bytes())
    }
}

/// [`site::hooks`], and a block that no address leads to.
fn site_with_flow_routes() -> AppHooks {
    AppHooks {
        register_post_build: Box::new(|wafer, _| {
            wafer.register_block(FLOW_ROUTES, Arc::new(FlowRoutes))?;
            Ok(())
        }),
        ..site::hooks()
    }
}

/// Every address that this build could have, as its owner writes it: what the
/// blocks declare, the routing table, the answers of the pipeline itself and
/// the routes of the flow in front of them, by a server of
/// [`site_with_flow_routes`].
async fn addresses_of_the_build(server: &Server) -> BTreeSet<String> {
    let declared = all_block_infos();
    let registered = server.wafer.block_infos();
    let blocks = declared
        .iter()
        .chain(registered.iter().map(|block| &**block));
    let mut addresses: BTreeSet<String> = blocks
        .flat_map(|block| block.endpoints.iter().map(|ep| ep.path.clone()))
        .collect();
    addresses.extend(ROUTES.iter().map(|route| route.prefix.to_string()));
    addresses.extend(OwnAnswer::ALL.iter().map(|own| own.address().to_string()));
    let asked = Message::new("retrieve:/");
    let routes = server
        .wafer
        .run_block(FLOW_ROUTES, asked, InputStream::empty());
    let routes = routes.await.collect_buffered().await.expect("the routes");
    let flow: Vec<Value> = serde_json::from_slice(&routes.body).expect("a list");
    addresses.extend(
        flow.iter()
            .map(|row| row["path"].as_str().expect("a path").to_string()),
    );
    for shown in [
        "/b/auth/login",
        "/b/admin/users",
        "/b/products",
        "/b/inspector",
    ] {
        let found = addresses.iter().any(|address| address.starts_with(shown));
        assert!(found, "{shown} is an address of this build");
    }
    addresses
}

/// `address` with something in the place of each variable: `style` for the
/// name of a file of ours, one of the owner's page for `{name}`, and a page that
/// the test's site has for `**`.
fn sample(address: &str, style: &str) -> String {
    let segments = address.split('/').map(|segment| match segment {
        "**" => "a/page.html",
        "{filename}" => style,
        "{name}" => "site.css",
        variable if variable.starts_with('{') => "x",
        segment => segment,
    });
    segments.collect::<Vec<_>>().join("/")
}

/// The values of `name` in the HTML of `page`.
fn attributes<'a>(page: &'a str, name: &str) -> Vec<&'a str> {
    page.split(&format!(" {name}=\""))
        .skip(1)
        .map(|rest| rest.split('"').next().expect("a value"))
        .collect()
}

/// The name of the stylesheet of the form's page.
async fn a_style(server: &Server) -> String {
    let (_, form) = server.page("/b/contact/form").await;
    let links = attributes(&form, "href");
    let style = links.iter().find_map(|link| {
        link.strip_prefix("/b/static/")
            .filter(|n| n.ends_with(".css"))
    });
    style.expect("the form has a stylesheet").to_string()
}

#[tokio::test]
async fn these_are_all_the_addresses() {
    let folder = tempfile::tempdir().expect("a folder");
    let pages = [("index.html", "start"), ("a/page.html", "a page")];
    publish(folder.path(), &pages).await;
    let site = Server::start(folder.path(), &[], site_with_flow_routes()).await;

    let style = a_style(&site).await;
    let mut answered = BTreeSet::new();
    for address in addresses_of_the_build(&site).await {
        let mut read = Vec::new();
        for method in METHODS {
            let answer = site.send(method, &sample(&address, &style), &[], "").await;
            let status = answer.status().as_u16();
            match method {
                "OPTIONS" => assert_eq!(status, 204, "{method} {address}"),
                "GET" | "HEAD" => read.push(status),
                _ => {}
            }
            // 405 is the site's word for a page that is only read.
            if !["HEAD", "OPTIONS"].contains(&method) && ![404, 405].contains(&status) {
                answered.insert(format!("{method} {address}"));
            }
        }
        assert_eq!(read[0], read[1], "GET and HEAD of {address}");
    }
    let listed: Vec<&str> = include_str!("site_addresses.txt").lines().collect();
    assert_eq!(
        answered.iter().map(String::as_str).collect::<Vec<_>>(),
        listed,
        "A site got or lost an address. If that is wanted, change the list here and in the pull \
         request's text."
    );
    site.stop().await;
}

/// The site is in a folder that a server with every block used before, and its
/// administrator is still signed in there.
#[tokio::test]
async fn every_other_address_of_impresspress_is_404() {
    let folder = tempfile::tempdir().expect("a folder");
    let (email, password) = ("admin@example.com", "correct-horse-battery-staple");
    let administrator = [
        (BOOTSTRAP_ADMIN_EMAIL_KEY, email),
        (BOOTSTRAP_ADMIN_PASSWORD_KEY, password),
    ];
    let before = Server::start(folder.path(), &administrator, AppHooks::none()).await;
    let from_a_page = [
        ("content-type", "application/json"),
        ("sec-fetch-site", "same-origin"),
    ];
    let login = json!({ "email": email, "password": password }).to_string();
    let login = before
        .send("POST", "/b/auth/api/login", &from_a_page, &login)
        .await;
    let login = login.text().await.expect("the answer");
    let login: Value = serde_json::from_str(&login).expect("JSON");
    let token = login["access_token"].as_str().expect("a token");
    let signed_in = [("cookie", format!("auth_token={token}"))];
    let signed_in = signed_in.each_ref().map(|(name, v)| (*name, v.as_str()));
    let users = before.send("GET", "/b/admin/users", &signed_in, "").await;
    assert_eq!(users.status(), 200, "the cookie is an administrator's");
    before.stop().await;

    let site = Server::start(folder.path(), &[], site_with_flow_routes()).await;
    let listed: BTreeSet<&str> = include_str!("site_addresses.txt").lines().collect();
    let mut others: BTreeSet<(&str, String)> = TRIED
        .iter()
        .map(|address| ("GET", address.to_string()))
        .collect();
    for address in addresses_of_the_build(&site).await {
        for method in METHODS {
            let listed_as = if method == "HEAD" { "GET" } else { method };
            if !listed.contains(format!("{listed_as} {address}").as_str()) {
                others.insert((method, sample(&address, "x")));
            }
        }
    }
    assert!(others.len() > 500, "{} are asked", others.len());
    for (method, address) in &others {
        for headers in [&[][..], &signed_in[..]] {
            let answer = site.send(method, address, headers, "").await;
            let what = format!("{method} {address}, signed in: {}", !headers.is_empty());
            let status = if *method == "OPTIONS" { 204 } else { 404 };
            assert_eq!(answer.status(), status, "{what}");
            for header in ["location", "set-cookie", "www-authenticate"] {
                assert_eq!(answer.headers().get(header), None, "{what}");
            }
            let says = answer.text().await.expect("the answer");
            if ["HEAD", "OPTIONS"].contains(method) {
                assert_eq!(says, "", "{what}");
                continue;
            }
            let sentence = match address.starts_with("/b/") {
                true => says.contains(NO_PAGE),
                false => says.contains(NO_PAGE) || says.contains(NO_PAGES_YET),
            };
            assert!(sentence, "{what}: {says}");
        }
    }

    // The page of the site's owner knows no administrator either.
    let versions = "/b/site/api/versions";
    for headers in [&[][..], &signed_in[..]] {
        let answer = site.send("GET", versions, headers, "").await;
        assert_eq!(answer.status(), 401);
        let says = answer.text().await.expect("the answer");
        assert_eq!(says, r#"{"error":"signed_out"}"#);
    }
    site.stop().await;
}

/// Everything below `/b/` is the program's, and the site's own page for what
/// is not there answers outside it.
#[tokio::test]
async fn the_sites_own_404_is_for_its_own_addresses() {
    let folder = tempfile::tempdir().expect("a folder");
    let pages = [("index.html", "start"), ("404.html", "not at the bakery")];
    publish(folder.path(), &pages).await;
    let site = Server::start(folder.path(), &[], site::hooks()).await;
    for address in ["/nothing", "/login", "/admin", "/favicon.ico"] {
        let own = (404, "not at the bakery".to_string());
        assert_eq!(site.page(address).await, own, "{address}");
    }
    for address in ["/b/nothing", "/b/auth/login", "/b/admin", "/b/site/nothing"] {
        let no_page = (404, NO_PAGE.to_string());
        assert_eq!(site.page(address).await, no_page, "{address}");
    }
    site.stop().await;
}

#[tokio::test]
async fn robots_and_llms_are_404_without_a_file_and_the_file_with_one() {
    let folder = tempfile::tempdir().expect("a folder");
    publish(folder.path(), &[("index.html", "start")]).await;
    let site = Server::start(folder.path(), &[], site::hooks()).await;
    for address in ["/robots.txt", "/llms.txt"] {
        assert_eq!(site.page(address).await.0, 404, "{address}");
    }
    site.stop().await;

    let files = [
        ("index.html", "start"),
        ("robots.txt", "User-agent: *"),
        ("llms.txt", "# The bakery"),
    ];
    publish(folder.path(), &files).await;
    let site = Server::start(folder.path(), &[], site::hooks()).await;
    let robots = site.page("/robots.txt").await;
    assert_eq!(robots, (200, "User-agent: *".to_string()));
    let llms = site.page("/llms.txt").await;
    assert_eq!(llms, (200, "# The bakery".to_string()));
    site.stop().await;
}

#[tokio::test]
async fn without_file_storage_what_is_not_there_is_still_404() {
    let folder = tempfile::tempdir().expect("a folder");
    let pages = [("index.html", "start"), ("404.html", "not at the bakery")];
    publish(folder.path(), &pages).await;
    let site = Server::start(folder.path(), &[], site::hooks()).await;
    assert_eq!(site.page("/").await, (200, "start".to_string()));

    // A file in the place of the folder: every call to the storage fails.
    let storage = storage_of(folder.path());
    std::fs::remove_dir_all(&storage).expect("remove the files");
    std::fs::write(&storage, "").expect("take their place");

    assert_eq!(site.page("/").await.0, 503, "a page that is there");
    assert_eq!(site.page("/health").await.0, 200);
    for address in TRIED
        .iter()
        .filter(|address| !["/", "/index"].contains(address))
    {
        let (status, says) = site.page(address).await;
        assert_eq!(status, 404, "{address}: {says}");
        assert!(says.contains(NO_PAGE), "{address}: {says}");
    }
    site.stop().await;
}

#[tokio::test]
async fn the_contact_forms_pages_have_their_stylesheet() {
    let folder = tempfile::tempdir().expect("a folder");
    publish(folder.path(), &[("index.html", "start")]).await;
    let site = Server::start(folder.path(), &[], site::hooks()).await;
    for address in ["/b/contact/form", "/b/contact/sent"] {
        let (status, page) = site.page(address).await;
        assert_eq!(status, 200, "{address}");
        let mut leads_to = attributes(&page, "href");
        leads_to.extend(attributes(&page, "src"));
        assert!(leads_to.iter().any(|link| link.ends_with(".css")));
        for link in leads_to {
            let (status, _) = site.page(link).await;
            assert_eq!(status, 200, "{link} on {address}");
            assert!(!link.contains("webmcp"), "a site has no tools: {link}");
        }
    }
    site.stop().await;
}

/// The description is the site's: it has its name, and offers no way to sign
/// in.
#[tokio::test]
async fn the_description_is_the_sites_own() {
    let folder = tempfile::tempdir().expect("a folder");
    let named = [(APP_NAME_KEY, "The Bakery")];
    for (env, name) in [(&[][..], "Website"), (&named[..], "The Bakery")] {
        let site = Server::start(folder.path(), env, site::hooks()).await;
        let openapi = site.page("/openapi.json").await.1;
        for absent in ["Impresspress", "JWT", "earer", "ecurity", "/b/auth"] {
            assert!(!openapi.contains(absent), "{absent}: {openapi}");
        }
        let openapi: Value = serde_json::from_str(&openapi).expect("JSON");
        assert_eq!(openapi["info"]["title"], name);
        let operations = openapi["paths"].as_object().expect("paths").keys();
        assert_eq!(operations.collect::<Vec<_>>(), ["/b/contact/api/messages"]);
        site.stop().await;
    }
}

/// The env var naming the folder of the site that the child process serves.
const FOLDER_VAR: &str = "IMPRESSPRESS_TEST_SERVE_SITE";

/// `command::run` in a process of its own, because it makes the process's log:
/// the test runs this test binary again as the server ([`serve_a_site`]).
#[tokio::test]
async fn a_site_starts_in_a_folder_of_its_own() {
    let folder = tempfile::tempdir().expect("a folder");
    // A start that read it would stop at this line.
    std::fs::write(folder.path().join(".env"), "no setting at all\n").expect("write the file");
    // Pages that are not the site's: it has the ones its owner publishes.
    std::fs::create_dir(folder.path().join("public")).expect("a folder of pages");
    std::fs::write(folder.path().join("public/index.html"), "a page").expect("a page");
    // Nobody else is given the port while the socket is there, and the server can
    // listen on it, as the socket does not.
    let own = tokio::net::TcpSocket::new_v4().expect("a socket");
    own.set_reuseaddr(true).expect("share the port");
    own.bind(([127, 0, 0, 1], 0).into()).expect("bind a port");
    let port = own.local_addr().expect("its address").port();
    let mut server =
        tokio::process::Command::new(std::env::current_exe().expect("this test binary"))
            .args(["serve_a_site", "--exact", "--ignored", "--nocapture"])
            .env_clear()
            .env(FOLDER_VAR, folder.path())
            .env(APP_NAME_KEY, "The Bakery")
            .env("IMPRESSPRESS_LISTEN", format!("127.0.0.1:{port}"))
            // With each step of the start, and the line that it listens.
            .env("RUST_LOG", "info")
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("start the server");
    let log = server.stdout.take().expect("the server's log");
    let mut log = BufReader::new(log).lines();
    let mut logged = Vec::new();
    let address = tokio::time::timeout(SERVER_PATIENCE, async {
        loop {
            let line = log.next_line().await.expect("read the log");
            let line = line.expect("the server stopped before it listened");
            logged.push(line.clone());
            if let Some((_, address)) = line.split_once("event=\"listening\" addr=") {
                return address.to_string();
            }
        }
    })
    .await
    .expect("the server did not listen");
    assert_eq!(address, format!("127.0.0.1:{port}"));
    let of_pages: Vec<_> = logged
        .iter()
        .filter(|line| line.contains("the project"))
        .collect();
    assert_eq!(of_pages, Vec::<&String>::new(), "a site has no project");

    let page = async |path: &str| {
        let answer = reqwest::get(format!("http://{address}{path}")).await;
        let answer = answer.expect("the server answers");
        let status = answer.status().as_u16();
        (status, answer.text().await.expect("read the answer"))
    };
    let (status, start) = page("/").await;
    assert_eq!(status, 404);
    assert!(start.contains(NO_PAGES_YET), "{start}");
    assert_eq!(page("/b/contact/form").await.0, 200);
    for address in ["/b/admin", "/b/webmcp/webmcp.js"] {
        assert_eq!(page(address).await.0, 404, "{address}");
    }
    let openapi = page("/openapi.json").await.1;
    assert!(openapi.contains("The Bakery"), "a setting of the process");
    assert!(folder.path().join("data/impresspress.db").is_file());
}

/// The server of [`a_site_starts_in_a_folder_of_its_own`]. Does nothing when
/// run any other way.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a helper process, run by a_site_starts_in_a_folder_of_its_own"]
async fn serve_a_site() {
    let Some(folder) = std::env::var_os(FOLDER_VAR) else {
        return;
    };
    command::run(Options {
        folder: folder.into(),
        port: None,
        address: None,
        new_key: false,
        typed: vec!["impresspress".into(), "site".into()],
    })
    .await
    .expect("serve the site");
}
