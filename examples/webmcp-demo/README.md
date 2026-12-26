# WebMCP demo Worker

**Live:** https://impresspress-webmcp-demo.jorissuppers.workers.dev

impresspress with the products block, deployed to Cloudflare Workers so a
WebMCP-capable browser can register the storefront tools from a public URL.
This is the live deployment behind the WebMCP Challenge submission; it is also
the smallest complete Cloudflare consumer in the repo.

There is no consumer code to speak of: `src/lib.rs` is the three Worker entry
points (`start`, `fetch`, `scheduled`) handing every request to
`impresspress_cloudflare`. Everything the demo shows lives in impresspress
itself:

- `crates/impresspress-core/src/blocks/products/routes.rs` — the seven
  storefront endpoints annotated with `.agent_tool(...)`: six Public, plus
  `list_my_purchases` for a signed-in buyer.
- `crates/impresspress-core/src/ui/assets/webmcp.js` — on every page, fetches
  `/b/webmcp/manifest.json` (filtered to the visitor's auth level) and calls
  `registerTool` per tool on every registry the browser provides
  (`navigator.modelContext` in Chrome, `document.modelContext` in the OpenAI
  Codex / ChatGPT in-app browser).
- `crates/impresspress-core/src/pipeline.rs` — serves that manifest after auth
  resolution, so an anonymous visitor's agent never learns a tool it cannot
  use.

## Deploy

One-time, on the target account:

```sh
wrangler d1 create impresspress-webmcp-demo        # note the database_id
wrangler r2 bucket create impresspress-webmcp-demo
wrangler kv namespace create impresspress_webmcp_demo_CONFIG_CACHE   # note the id
```

The Worker also needs that KV namespace bound as `CONFIG_CACHE` (the D1 config
cache; `/_deploy/prepare` fails with `invalid kv store: CONFIG_CACHE` without
it). The deploy CLI does not emit KV bindings, so it comes from
`wrangler.overrides.toml`, deep-merged into the generated `wrangler.toml` —
put the namespace id there.

The same file sets `IMPRESSPRESS_ALLOW_WORKERS_DEV = "1"`: the adapter answers
404 on any `*.workers.dev` host unless a consumer opts in (it expects a custom
domain; `impresspress-cloudflare/src/lib.rs`, `host_is_workers_dev`). The demo
has no custom domain, so it opts in. The opt-in admits the canonical host
only — a version-preview host (`<8-hex>-<worker>.…workers.dev`) stays locked,
which is what lets `impresspress deploy`'s pre-promotion lockdown check pass.

Then, from this directory, with the wafer-run `[patch]` the workspace uses
(see the repo-level `.cargo/config.toml` note) and `wrangler` logged in:

```sh
export CLOUDFLARE_ACCOUNT_ID=<account id from `wrangler whoami`>
export IMPRESSPRESS_CLOUDFLARE_D1_DATABASE_ID=<id from `wrangler d1 create`>

impresspress deploy --target cloudflare --release
```

That is the whole first deploy. `impresspress deploy` finds that the account
has no Worker by this name yet (`wrangler versions upload`, which every deploy
ships the site with, cannot create one), so after deploying the
password-hasher Worker it creates the main Worker as a placeholder answering
503, sets its `IMPRESSPRESS_DEPLOY_TOKEN` and JWT secret, and carries on
through `/_deploy/prepare`, verification and promotion. It prints the
generated deploy token once; export it for every later deploy:

```sh
export IMPRESSPRESS_DEPLOY_TOKEN=<the printed token>
impresspress deploy --target cloudflare --release
```

To choose the values instead, export `IMPRESSPRESS_DEPLOY_TOKEN` (and
`WAFER_RUN__AUTH__JWT_SECRET`, at least 32 bytes) before the first deploy; it
sets those.

## The scheduled sweep is opt-in — two steps

The auth retention sweep (expired sessions, tokens and OAuth PKCE rows) runs
opportunistically on login, so a busy deployment already prunes.
The cron exists for a deployment with no logins. It is **off by default**:
`impresspress` cannot supply the `scheduled` export for you (it needs your own
registration hooks) and the CLI scaffolds no consumer source file, so a default
schedule would buy every existing consumer a daily failed invocation for code
they never wrote. Turn it on with both of:

1. **Export a `scheduled` entry point.** `src/lib.rs` here is the worked
   example — `#[worker::event(scheduled)]` handing off to
   `impresspress_cloudflare::run_scheduled`, passing **the same two
   registration hooks** the `fetch` entry point passes. Both entry points share
   one per-isolate runtime cache; a different block set on the cron would
   publish the wrong runtime for the next request to serve.
2. **Set `[cloudflare].crons` in `impresspress.toml`.** `crons = ["17 3 * * *"]`
   here: once a day at an off-peak minute that is not `:00`, since Cloudflare
   fires every account's `0 * * * *` at the same instant.

Step 2 without step 1 is a daily invocation that fails. Step 1 without step 2 is
dead code. Setting `crons = []` (or leaving it unset) removes the schedule from
the live Worker on the next deploy.

**Trap:** cron triggers are a *worker-level* setting, and `wrangler versions
upload` / `wrangler versions deploy` — which is exactly what `impresspress
deploy` runs — do not apply them. The upload says so itself: *"Changes to
triggers (routes, custom domains, cron schedules, etc) must be applied with the
command `wrangler triggers deploy`"*. `impresspress deploy` now runs that
command after promotion, so the schedule does reach the live Worker; if you
deploy by hand with `wrangler versions upload`, you have to run it yourself,
with `--config target/impresspress-cloudflare/wrangler-triggers.toml`. The
`wrangler.toml` beside it is for local use and leaves routes out.

## The first admin

The same bootstrap `impresspress serve` runs from the process environment
(`auth::bootstrap`): with `WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_EMAIL` and
`..._PASSWORD` set, the auth block's `Init` creates that account as the admin
while the site has no administrator, and does nothing once it has one. The
address must not belong to an account that signed up before. On Workers the two
are Worker secrets, which `src/lib.rs` hands to
`impresspress_cloudflare::run_with_config` as request config
(`bootstrap_admin_config`); a `WAFER_RUN_SHARED__*` key is otherwise read from
D1's variables table, which nobody can edit before there is an admin.

Set them in this folder, with the config that the last build wrote, before a
deploy, whose `/_deploy/prepare` creates the admin — the
first deploy, or any later one while there is no administrator:

```sh
wrangler secret put WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_EMAIL --config target/impresspress-cloudflare/wrangler.toml
wrangler secret put WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_PASSWORD --config target/impresspress-cloudflare/wrangler.toml
impresspress deploy --target cloudflare --release
```

On a site's first deploy the Worker does not exist yet, so run that deploy
first (it creates the Worker; the database gets no accounts from it), then the
three commands above. Sign in at `/b/auth/login` with that email and password.

Then delete the password secret and deploy again: it is a plaintext copy of
the admin's password, and nothing reads it once the admin exists:

```sh
wrangler secret delete WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_PASSWORD --config target/impresspress-cloudflare/wrangler.toml
impresspress deploy --target cloudflare --release
```

The email secret is spent too, and deleting it is optional tidying: no sign-in
grants a role from it, so leaving it set opens nothing. If you do, delete it
the same way (`wrangler secret delete
WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_EMAIL --config target/impresspress-cloudflare/wrangler.toml`).
Do not set the email again without the password on a database with no
accounts: that first boot refuses to start, because nothing would create the
admin.

Further admins are granted in the admin UI (`/b/admin`), which records them
in `impresspress__admin__user_roles`; editing the database by hand is not a
supported way to change a role.

Enter the address people open the demo at as "Site address"
(`WAFER_RUN_SHARED__FRONTEND_URL`) in the admin UI (`/b/admin/variables`):
`start_checkout` sends buyers back to it after a payment, and links in mails
start with it. Everyone signs in once more after that.

Stripe keys are entered afterwards in the admin UI (`/b/admin/variables`).
Without a Stripe key the `start_checkout` tool returns an error result rather
than a URL — which is the honest answer, and what the e2e spec
(`crates/impresspress-web/tests/e2e/webmcp.spec.ts`) pins.

## Try it

- `GET /b/webmcp/manifest.json` — the six Public storefront tools
  anonymously; seven with an authenticated session (`list_my_purchases`
  added); an admin session also gets the admin block's read tools.
- Open any page in Chrome started with `--enable-features=WebMCPTesting`
  (over https or on localhost) and run
  `await navigator.modelContextTesting.listTools()` in the console.
