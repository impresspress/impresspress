//! Clap definitions for the unified impresspress CLI.

#[cfg(feature = "site")]
use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

use super::helpers::cloudflare::password_hasher::PasswordHasherMode;

#[derive(Parser, Debug)]
#[command(
    name = "impresspress",
    version,
    about = "Impresspress — build and run Impresspress apps for native or browser targets",
    arg_required_else_help = false
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Build the app for `--target` (defaults per directory contents).
    Build {
        #[arg(long)]
        target: Option<Target>,

        /// Use the release profile. Default is debug for fast iteration.
        /// A Cloudflare Worker is always a release build, with or without
        /// this.
        #[arg(long)]
        release: bool,
    },
    /// Build the app and run a server.
    Serve {
        #[arg(long)]
        target: Option<Target>,

        /// Build with the release profile, as `build --release` does.
        #[arg(long)]
        release: bool,

        /// Override the listen port.
        ///
        /// Native: replaces the port of the `IMPRESSPRESS_LISTEN` address
        /// (process environment, then `.env`, then `0.0.0.0:8090`) and keeps
        /// its host; refused for an embedded native app, whose own binary
        /// chooses its address. Web: defaults to 8080. Cloudflare: the
        /// `wrangler dev` port, defaults to 8787.
        ///
        /// Every target applies pending block migrations before it serves:
        /// a native server at every boot (refusing to start if one fails),
        /// `--target cloudflare` through the `/_deploy/init` funnel once
        /// `wrangler dev` is reachable, `--target web` when the bundle loads.
        #[arg(long)]
        port: Option<u16>,
    },
    /// Start a site of your own on this computer.
    ///
    /// It starts empty, and prints its address and a link that makes the key
    /// you change it with. Everything it keeps is in the folder `data`.
    #[cfg(feature = "site")]
    Site(SiteArgs),
    /// Build the app and deploy it to the target's hosting environment.
    /// (v1: only `--target cloudflare` is supported.)
    ///
    /// Cloudflare deploys are atomic: a dynamic candidate runs the one
    /// authenticated `/_deploy/prepare` mutation funnel, then its strict plan
    /// is packaged with the exact same Wasm into a second candidate. Only the
    /// second version is promoted after mutation-free plan/asset/health
    /// verification. Every deploy runs the prepare funnel, which applies
    /// pending block migrations. A site's first deploy also creates its
    /// Worker and sets its deploy secrets.
    Deploy {
        #[arg(long)]
        target: Option<Target>,

        /// Changes nothing: a Cloudflare Worker is always a release build.
        /// Accepted so that `build`, `serve` and `deploy` take the same flag.
        #[arg(long)]
        release: bool,

        /// What a Cloudflare deploy does with the password-hasher Worker.
        /// `deploy` (the default) builds it from this release and deploys it
        /// before any main Worker version is uploaded. `keep` neither builds
        /// nor deploys it: the deployed one must serve a single version, which
        /// the deploy prints, that version must already hold this release's
        /// `[cloudflare.password_hasher]` vars (e.g. `pepper_required`), and
        /// promotion still needs it to answer this release's protocol
        /// version (the `/_deploy/verify` probe).
        #[arg(long, value_enum, default_value_t = PasswordHasherMode::Deploy)]
        password_hasher: PasswordHasherMode,

        /// Optional subaction. Without one, the full deploy runs;
        /// `impresspress deploy --target cloudflare secret` provisions worker
        /// secrets instead.
        #[command(subcommand)]
        action: Option<DeployAction>,
    },
}

/// The options of `impresspress site`.
#[cfg(feature = "site")]
#[derive(clap::Args, Debug)]
pub struct SiteArgs {
    /// The folder of the site, which is made when it is not there.
    #[arg(long, default_value = ".")]
    pub folder: PathBuf,

    /// The port, in the place of 8090. It replaces the port of
    /// `IMPRESSPRESS_LISTEN` and keeps its host.
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..))]
    pub port: Option<u16>,

    /// The address people open the site at, such as https://bakery.example,
    /// for the link that is printed.
    #[arg(long)]
    pub address: Option<String>,

    /// Print a link that makes a new key, when the key is lost.
    #[arg(long)]
    pub new_key: bool,
}

/// Subactions of `impresspress deploy`.
#[derive(Subcommand, Debug)]
pub enum DeployAction {
    /// Set the worker secrets the deploy funnel needs
    /// (`IMPRESSPRESS_DEPLOY_TOKEN` + the auth JWT secret) via
    /// `wrangler secret put`. Each value is taken from the same-named env var
    /// if set (the JWT secret needs at least 32 bytes), otherwise a fresh
    /// 32-byte hex token is generated. A site's first `impresspress deploy`
    /// sets both itself; this sets them again.
    /// Requires a generated `wrangler.toml` (run `impresspress build --target
    /// cloudflare` first).
    Secret,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Native,
    Web,
    Cloudflare,
}

// No `Default for Cli` impl on purpose: hand-constructing a default
// `Cli` bypasses clap's verb-level flag handling, so any new flag added
// to a verb silently defaults to whatever value happens to be in the
// hand-rolled default. The bare-`impresspress` fallback in `main` instead
// reparses the synthetic argv `["impresspress", "serve"]`, which keeps clap
// as the single source of truth.
