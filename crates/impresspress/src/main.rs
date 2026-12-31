//! Impresspress — unified CLI dispatcher.
//!
//! Bare `impresspress` boots the native server (preserves the prior bin UX
//! and `examples/run-tests.sh`). All other invocations parse a verb
//! (`build`/`serve`) + flags and dispatch to one of the four flow
//! handlers based on (mode × target). Mode is auto-detected from the
//! presence of a `Cargo.toml` walking up from the cwd; target defaults
//! follow the crate-types in that Cargo.toml when in embed mode.
//! `impresspress site` looks at no project: it starts a site of pages in a
//! folder (`impresspress_server::site::command`).

use std::process::ExitCode;

use clap::Parser;
use impresspress::cli::{
    cli_args::{Cli, Command, DeployAction, Target},
    flows::{embed_cloudflare, embed_native, embed_web, sealed_native, sealed_web},
    helpers::cloudflare::password_hasher::PasswordHasherMode,
    mode::{default_target, detect_mode, Mode, ModeContext},
};
#[cfg(feature = "site")]
use impresspress_server::site::command;

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e:#}");
            ExitCode::from(1)
        }
    }
}

async fn run() -> anyhow::Result<()> {
    // Bare `impresspress` (no args) defaults to `serve --target native`.
    // Parse the synthetic argv `["impresspress", "serve"]` rather than
    // hand-constructing a default `Cli`, so clap's verb-level defaults
    // (port, release) and any future flag additions stay
    // in one place — `Cli::default()` would silently bypass them.
    let cli = if std::env::args_os().count() == 1 {
        Cli::try_parse_from(["impresspress", "serve"])?
    } else {
        Cli::parse()
    };

    // Every command but `site` is about the project in the current folder.
    let project = || -> anyhow::Result<ModeContext> {
        let cwd = std::env::current_dir()?;
        ModeContext::scan(&cwd)
    };

    // Flow functions take `repo_root` (= `ctx.cwd`) explicitly, and
    // `impresspress_server::run` plumbs it into `load_dotenv` directly. We no
    // longer mutate the process cwd here — process-global state shouldn't
    // change as a side effect of dispatch (and `set_current_dir` is racy
    // with anything else holding a cwd-relative path).

    match cli.command {
        #[cfg(feature = "site")]
        Command::Site(args) => {
            command::run(command::Options {
                folder: args.folder,
                port: args.port,
                address: args.address,
                new_key: args.new_key,
                typed: std::env::args_os().collect(),
            })
            .await
        }
        Command::Build { target, release } => {
            let ctx = project()?;
            let target = default_target(&ctx, target)?;
            dispatch_build(&ctx, target, release).await
        }
        Command::Serve {
            target,
            release,
            port,
        } => {
            let ctx = project()?;
            let target = default_target(&ctx, target)?;
            dispatch_serve(&ctx, target, release, port).await
        }
        Command::Deploy {
            target,
            release: _,
            password_hasher,
            action,
        } => {
            let ctx = project()?;
            let target = default_target(&ctx, target)?;
            match action {
                Some(DeployAction::Secret) => dispatch_deploy_secret(&ctx, target).await,
                None => dispatch_deploy(&ctx, target, password_hasher).await,
            }
        }
    }
}

async fn dispatch_build(ctx: &ModeContext, target: Target, release: bool) -> anyhow::Result<()> {
    let repo_root = &ctx.cwd;
    match (detect_mode(ctx), target) {
        (Mode::Sealed, Target::Native) => sealed_native::build(repo_root, release).await,
        (Mode::Sealed, Target::Web) => sealed_web::build(repo_root, release).await,
        (Mode::Sealed, Target::Cloudflare) => anyhow::bail!(
            "--target cloudflare requires a Cargo package; sealed mode not yet implemented"
        ),
        (Mode::Embed, Target::Native) => embed_native::build(repo_root, release).await,
        (Mode::Embed, Target::Web) => embed_web::build(repo_root, release).await,
        (Mode::Embed, Target::Cloudflare) => embed_cloudflare::build(repo_root).await,
    }
}

async fn dispatch_serve(
    ctx: &ModeContext,
    target: Target,
    release: bool,
    port: Option<u16>,
) -> anyhow::Result<()> {
    let repo_root = &ctx.cwd;
    match (detect_mode(ctx), target) {
        (Mode::Sealed, Target::Native) => sealed_native::serve(repo_root, release, port).await,
        (Mode::Sealed, Target::Web) => sealed_web::serve(repo_root, release, port).await,
        (Mode::Sealed, Target::Cloudflare) => anyhow::bail!(
            "--target cloudflare requires a Cargo package; sealed mode not yet implemented"
        ),
        (Mode::Embed, Target::Native) => embed_native::serve(repo_root, release, port).await,
        (Mode::Embed, Target::Web) => embed_web::serve(repo_root, release, port).await,
        (Mode::Embed, Target::Cloudflare) => embed_cloudflare::serve(repo_root, port).await,
    }
}

async fn dispatch_deploy(
    ctx: &ModeContext,
    target: Target,
    password_hasher: PasswordHasherMode,
) -> anyhow::Result<()> {
    let repo_root = &ctx.cwd;
    match (detect_mode(ctx), target) {
        (Mode::Embed, Target::Cloudflare) => {
            embed_cloudflare::deploy(repo_root, password_hasher).await
        }
        (Mode::Sealed, Target::Cloudflare) => anyhow::bail!(
            "--target cloudflare requires a Cargo package; sealed mode not yet implemented"
        ),
        _ => anyhow::bail!(
            "only a Cloudflare site can be deployed: impresspress deploy --target cloudflare"
        ),
    }
}

async fn dispatch_deploy_secret(ctx: &ModeContext, target: Target) -> anyhow::Result<()> {
    let repo_root = &ctx.cwd;
    match (detect_mode(ctx), target) {
        (Mode::Embed, Target::Cloudflare) => embed_cloudflare::deploy_secret(repo_root).await,
        (Mode::Sealed, Target::Cloudflare) => anyhow::bail!(
            "--target cloudflare requires a Cargo package; sealed mode not yet implemented"
        ),
        _ => {
            anyhow::bail!(
                "only a Cloudflare site has these secrets: impresspress deploy --target \
                 cloudflare secret"
            )
        }
    }
}
