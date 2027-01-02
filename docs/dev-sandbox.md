# The dev sandbox

The dev sandbox — `dev.impresspress.org`, and one more address for each
other [template](#templates) — is a browser-local sandbox for building an
ImpressPress site with an AI agent: one whose browser has WebMCP, or one
that can only drive the page (see [Without WebMCP](#without-webmcp)). Everything runs in your
browser tab: the ImpressPress service worker, an in-browser SQL database,
OPFS (Origin Private File System) storage for the workspace, and — once you
compile a backend block — an in-browser Rust-to-WebAssembly compiler. There
is no server behind any of it. When you like the result, one export
downloads it as a static bundle you can serve yourself.

Every visitor who opens the page gets their own instance: their own service
worker and their own OPFS database, created fresh on first load. Nothing you
do — writing a page, compiling a block, stocking the shop — reaches this
codebase, any other visitor, or any server. The only thing every visitor
shares is the static welcome bundle the site first boots with.

## Opening it with an agent

You need a Chromium-based browser (see
[Browser requirements](#browser-requirements) below); WebMCP support is what
lets an agent call the tools directly, and an agent without it uses the
[Tool console](#without-webmcp). Open the site and follow **Open
workspace**: it goes to `/b/dev/enter`, which signs you in as the sandbox's
admin and lands you on `/b/dev`, the workspace, with nothing to type.

When the session expires, open `/b/dev/enter` again. The instance's admin
account is a throwaway — this is a per-browser, per-visitor instance with
nothing of consequence behind it — and the workspace page shows the email and
password this instance is configured with, for the login form at
`/b/auth/login`. No page or document prints a fixed password, because it can
be changed: if you change the admin's password in your instance, one-click
entry stops working for it — the entry page says so and links the login page.

An agent that has not opened the sandbox yet reads `/llms.txt`: what the
sandbox is, how to get in, the two ways to call the tools, and the site
guide. The static host serves it, so it is there for a client with no service
worker and for one that runs no JavaScript — which is told there that it
cannot build anything and must say so. The boot page (what every path
answers with until the service worker is installed) says at its end what the
sandbox is and what one can do in it, in the same words for everybody, that
this needs a browser with JavaScript, and links both `/llms.txt` and
`/b/dev/enter`. Once the sandbox is
running, `/llms.txt` is answered by the runtime: the same text until the site
has an `llms.txt` of its own (`site/llms.txt`), and that file from then on.
Opening `/llms.txt` in a tab shows the text in every state: before the
service worker is installed, while the boot page is still starting (the boot
page lets a navigation that has begun finish rather than reloading itself
over it), and once the runtime answers. The sandbox's text is plain ASCII
(`seeds/check-seeds.py` refuses anything else), because a static host serves
it with no charset and a browser would not decode it as UTF-8.
A sandbox opened in a browser before this existed picks the text up on its
next load. An [export](#export) never carries the sandbox's text or its boot
page wording — the exported boot page is titled with the site's own name —
and a site's own `llms.txt` is exported twice: for the exported runtime, and
at the folder's root so a static host serves it to readers that run no
JavaScript. A site's text can be in any language, so the root copy (and the
export's `README.md`, also served from the root) starts with a UTF-8 byte
order mark when it is not plain ASCII: the static host sends it with no
charset, and the mark is what makes a browser read it as UTF-8 on any host.
The runtime serves the site's copy, unmarked, as `text/plain; charset=utf-8`.

*Changed 2026-10-02: the link used to lead to the login form, and the visitor
or their agent typed the credentials. One-click entry exists only in the
sandbox's workspace; an [exported bundle](#export) has no `/b/dev/enter`.*

Have your agent call `dev_status` first — it
reports the active generation, the compiler state and a summary of the
workspace — then it can read and write files, scaffold and compile backend
blocks, stock the shop, and export.

The page includes a "Suggested prompt" you can copy and paste — each
template's own. The prompt comes from the sandbox's seed (its
`sandbox.json`), so the panel is absent when the seed carries none; both
templates' prompts walk an agent through building a small shop end to end: a
home page, three products, a published offer for each, and a script tag that
gives a visitor's *own* agent the shop's tools once the page is live.

## Templates

A sandbox is seeded from a **template**: what generation 0 holds, and the
site-authoring guide `dev_read_reference` serves as `site_markdown`. Each
template is its own sandbox; pick one by opening its address.

| Template | Sandbox | What it ships |
|---|---|---|
| bootstrap (default) | https://build-bootstrap.impresspress.org | Bootstrap 5 vendored under `site/vendor/bootstrap/`, a Bootstrap-built welcome page, a guide to the framework and the shop pieces |
| blank | https://dev.impresspress.org | A minimal welcome page and stylesheet, the same guide without a framework |

`dev_status` reports the template's name, and the workspace page names it
in its guide pane, above the suggested prompt. There is no switching
templates inside a workspace: a template is a starting point, and
everything after it is yours.

The blank sandbox follows `main`. The bootstrap one stays as it was last
deployed by hand, so it can lack what this page describes as new.

## A sandbox of pages only

A sandbox offers everything this page describes unless its bundle says
otherwise, in `impresspress.toml`:

```toml
[sandbox]
mode = "workspace"
offer = "pages"          # "everything" is the default
```

A sandbox that offers `pages` is for a site that is pages and nothing else,
which is what can go online with ImpressPress behind it and no program of its
own. The one of `examples/pages-sandbox/` is at https://build.impresspress.org,
and https://impresspress.org/build leads to it. It answers at
https://sandbox.impresspress.org as well: what somebody built under one of the
addresses is in their browser under that one.

- **It keeps** files under `site/`: pages (`.html`, `.htm`), styles (`.css`),
  pictures (`.png`, `.jpg`, `.jpeg`, `.gif`, `.webp`, `.avif`, `.svg`, `.ico`),
  fonts (`.woff`, `.woff2`) and documents (`.pdf`, `.txt`, `.xml`). At most 100
  files, 10 MiB in all of them together and 512 KiB in one. A write of anything
  else, or of more, is refused with a sentence that says what is kept, and
  writes nothing. The bundle's own `seed/` is refused if it carries a backend
  block. Its files are imported under the general [limits](#known-limits), so a
  seed for such a sandbox has to keep to these itself.
- **It serves** the workspace without what is there for
  [backend blocks](#backend-blocks): creating, compiling and removing one, the
  guest SDK and the compiler adapter answer as an address that was never
  served. Nothing compiles, so no answer carries the cross-origin isolation
  headers ([Browser requirements](#browser-requirements)).
- **It shows** the site at `/`, with a bar along the lower edge of every page:
  `Only in this browser`, and four links: `Change this site` to the workspace,
  `Messages`, `Put it online`, and `Download` to the workspace's download. A click on the words
  folds the bar to them, for a page that has something of its own there, and it
  stays folded for this visit. The bar is not part of the site. A script draws
  it, and the runtime puts the tag for that script after the last byte of a
  page as it answers: files, generations and the download are what was written.
  There is no bar in the workspace's preview or on paper. It is there for
  whoever makes the site, to say where the site is and to lead back to the
  workspace. A page can still hide it.
  A site without a start page says so at `/`, with the way to the workspace.
- **Its workspace is a plain page** for whoever has the site made, with the way
  back to the site: how it works, the Tool console, the files with their editor,
  the site as it is now, the download, and a log. It is no page of the
  administration and shows no password. After its session has ended, opening the
  workspace, the messages or `Put it online` again signs in again through `/b/dev/enter`. A page
  that was open says so, and keeps what was typed in the editor.
- **It has a page with the site's messages**, `/b/dev/messages`: the newest 100
  that were sent with the contact form in this browser. An agent reads the same
  list with `site_read_messages`.
- **It has a page about going online**, `/b/dev/online`: what the site is made of,
  the places that fit it with the best one first, what each needs, and the steps to
  start `impresspress site` on a computer of one's own. An agent reads the same
  answer with `site_places` (`GET /b/dev/api/places`). Once the site is online
  the page begins with `Publish the change`. Where that was, and as which
  version, is a row of the workspace (`impresspress__dev__project`): the page reads it
  with `GET /b/dev/api/project` and writes it with `PATCH`, and no tool does. The page leads to the packages
  of the latest release and to the instructions on `https://impresspress.org`.
- **It opens a zip of a site**, at `/b/dev/open`: a download, or the zip of a site that
  runs with `impresspress site`. The workspace, its download and the page about going online
  link to it, the bar does not. The page reads the zip and says what is in it. After a yes it
  sends each file that is missing with `POST /b/dev/api/site/files/{sha256}` and the list
  with `POST /b/dev/api/site/replace`, which puts all of it in place as one generation, with
  the cause `rollback`, or none of it. Each generation says which site it is of
  (`brought_by`), so another site begins with that one, and with a rollback to a generation
  of another site. So it does when the generation that was live cannot be read any more:
  nothing says then which site that was. Then `impresspress__dev__project` has no address,
  and its `started_at` is when that generation was made. What the seed said of its example
  (`suggested_prompt`, `site_markdown`, `template`) is left out while another site is here.
  No tool does any of this.
- **It takes a site that is online, to change it**, at `/b/dev/change`. `Change this site` on
  the page of a site that runs with `impresspress site` opens it, and hands over the pages that
  are online with their version, by messages between the two tabs (`ui/assets/incoming.js` has
  them). The page takes them from the tab that opened it and from no other. It names that
  address, says whether work here would be lost, and replaces nothing before a yes. Then it
  does what the page for a zip does, with the address and the version as `from`: they are
  written in the same batch as the generation. `site_sha256` in `impresspress__dev__project` is
  the fingerprint of what went online last, and tells a change that is not online from one that
  is. `dev_status` names the address as `online`.
- **It holds the site to the policy for a site of pages.** So far the sandbox
  is the one place that applies it. Every answer of the site carries it as a
  second `Content-Security-Policy` beside the general one, and a browser
  applies both. It is there so that a site made here works with what a site of
  pages has, and with no program of its own. A page gets its styles, pictures,
  fonts, sound and video from the site itself (a style may also stand in the
  page, and a picture be a `data:` address). It runs the contact form's script
  and the bar's, by their full address, and no other. The contact form can send
  its message; a form of the page's own goes nowhere. Nothing is shown in a
  frame, and no other site can show this one in a frame. A page can still lead
  a visitor to another site, but nothing read from this one goes along.

  The full address starts with the host of the request, and a policy cannot
  name every host: at an IPv6 address such as `http://[::1]:8000` there is no
  bar, and a link in place of the contact form. In a sandbox the policy names
  `/sw.js` too, the script of its service worker: Firefox holds every answer a
  worker makes to the policy with that address as well. In a page the script
  does not run.
- **It offers** eleven `dev_*` tools, `site_places`, `site_read_messages` and `dev_export`.
  `dev_create_block`, `dev_compile_block`, `dev_remove_block` and the `shop_*`
  tools are not among them. `dev_read_reference` returns a guide to writing pages in place of the
  one to writing a block, and `dev_status` gives the offer and its limits.
- **Its download** is the site's own files at their own paths and a
  `README.txt`: no runtime, no `seed/`, no data. A site that has a
  `README.txt` of its own keeps it.

`examples/pages-sandbox/` is a sandbox of pages that starts with an example
site: a home page, an about page and a contact page for a made-up bakery. Its
[README](../examples/pages-sandbox/README.md) says how to build it, how to
change the example, how it is deployed, and what its tests run. Those run the app in Chromium, at
the size of a desk and of a phone. The WebKit that Playwright drives has no file
storage in a test's context, so there they cover what the boot page says in a
browser that cannot start the app, and the contact form.

A workspace that offers everything needs `export_shell`, the runtime its
[export](#export) ships. One that offers pages must not have it.
`impresspress build` refuses either mistake and says what to write instead.

The setting is the bundle's and the program is the same: the service worker
hands it to the runtime when it starts, and nothing a sandbox keeps, its seed
included, can change it.

Do not change the offer of an address that people already use. What they made
stays in their browsers, and under `pages` their backend blocks would go on
running with nothing there to change or remove them.

## The workspace

`/b/dev` has a file tree and editor, the live site rendered in an iframe
that reloads after each change, a progress/log panel, and a Tool console.

The workspace has two areas:

- `site/` — published verbatim to the live site. Writing or deleting a file
  under `site/` (`dev_write_file`, `dev_write_files`, `dev_delete_file`)
  publishes immediately.
- `blocks/<name>/` — a backend block's Rust source. Writing here only stages
  source; nothing runs until the block is compiled (see
  [Backend blocks](#backend-blocks) below).

`dev_list_files` and `dev_read_file` read the workspace; a write or delete
takes the file's last-seen `sha256` as `expected_sha256`, so an agent never
overwrites an edit it hasn't read. `dev_write_files` writes several files at
once — all under `site/`, publishing one generation, or all under one
`blocks/<name>/`, staging only. Every hash is checked before anything is
written; any mismatch refuses the whole batch and lists every conflict.

Content is stored under its hash, and compared with it whenever a tool, an
export, a rollback or a start reads it. A file that does not read back as it
was written is neither published nor exported: the answer names it, and writing
it again or deleting it puts that right.

When the list of the workspace's files is lost, a start writes it again from the
live site. Files the browser still has and no kept generation names, such as the
sources of a block, are under `blocks/recovered/` then, without the names they
had. A file that another generation names, also one that failed, is not listed.

### Generations, rollback and retention

Every successful change — a site write or delete, a block compile, removing
a block, or a rollback — creates a new **generation** and publishes it
immediately; there is no separate confirmation step. `dev_list_generations`
lists the ledger newest-first; `dev_get_generation` reads one generation's
full manifest and what it changed relative to the one it came from;
`dev_rollback` republishes an earlier generation as a *new* one — rollback
never rewrites history, it appends a generation that copies an old one's
files and blocks.

The ledger doesn't grow forever: it keeps the 20 most recent generations,
plus whichever one is currently live and the one that was live before it
(however far they have fallen behind) and any generation still
mid-activation. Everything else is deleted, and that's
also the practical bound on how far back `dev_rollback` can reach. It is less
where a change needs the room: stored content is limited to 64 MiB, earlier
generations included, and the oldest go first until the change fits. The live
one and the one before it always stay. A change that does not fit even then is
refused, and nothing is dropped for it. The answer of a write that dropped any
says how many, as `dropped_generations`. A
generation's `Superseded` status only means a later generation replaced it —
it isn't a countdown to deletion, and a generation still shows its real
outcome (`Active`, `Failed`, and so on) for as long as the ledger keeps it.

### The progress panel

Every mutating tool call reports the same phases the panel shows live —
validating, rebuilding the runtime (only when the block set changed),
publishing, active — so you can watch, and diagnose, what an agent's change
is doing without leaving the page.

### Without WebMCP

The page hands its tools to every WebMCP registry the browser provides:
`navigator.modelContext` (Chrome) and `document.modelContext` (the OpenAI
Codex / ChatGPT in-app browser). A browser with either has WebMCP.

An agent whose browser has no WebMCP — a cloud browser driving the page, say
— is not handed the tools, so the page offers them as controls. The **Tool
console** lists every tool the page publishes (`#dev-console-tool`), shows
the selected tool's description and input schema, takes its arguments as
JSON (`#dev-console-args`, pre-filled with the required properties), and on
**Run** (`#dev-console-run`) shows the result and whether it is an error
(`#dev-console-result`). It runs the very functions a WebMCP agent's calls
run, so a write from the console publishes, refreshes the file tree and
reloads the preview exactly as a tool call does. The guide pane at the top
of the page says which case you are in: "This browser has no WebMCP: use the
Tool console below, or the file editor", or how many tools are registered for
an agent in the tab, counting both registrars: the workspace tools this page
registers and the site's own public tools (`webmcp.js`, on every page).

## Backend blocks

A backend block is a small Rust crate under `blocks/<name>/`, compiled to
WebAssembly in the browser and run by an in-process WebAssembly
interpreter — a normal ImpressPress block, minus everything that needs a
crate registry:

    blocks/<name>/
      Cargo.toml            crate-type cdylib, opt-level "z", panic = "abort",
                            one dependency: wafer_guest = { path = "../../wafer_guest" }
      src/lib.rs             your code: declares the block, its endpoints and agent tools

The SDK is the `wafer_guest` crate — ABI plumbing, request/response types,
database/storage/config/log calls, a JSON-schema builder, and the `export!`
macro a block's `lib.rs` calls to wire its `block()` and `init()` to the
host. It is not part of the block and not a workspace file: the sandbox
serves it at `GET /b/dev/api/guest`, and the compiler places it at
`../../wafer_guest` beside the blocks, the one path every block's manifest
names.

`<name>` matches `^[a-z][a-z0-9-]{1,31}$`; the block is registered as
`site/<name>` and its routes live under `/b/<name>/`. Only Rust's standard
library and `wafer_guest` are available — no crates.io dependencies and no
procedural macros, because the in-browser compiler doesn't do dependency
resolution. A block can read and write its own database tables and its own
storage folder, read config, and log; it cannot reach the network, and it
cannot call another block.

### Starting one

Don't write those two files by hand — `dev_create_block` writes them, from
one of two templates:

- `hello` — one public `GET` and nothing else, the smallest block that
  serves something;
- `table` — a newsletter block: a claimed collection, a table created in
  `init`, a public write endpoint with an agent tool, and two admin reads.

Both come out already carrying what an agent writing them by hand would have
to get exactly right: the path dependency on `wafer_guest`, the
`wafer_guest::export!(block, init);` line, and the block's name everywhere
it has to appear at once: the crate name, the block id `site/<name>`, the
route prefix `/b/<name>/`, the collection prefix `site__<name>__` and the
config prefix `SITE__<NAME>__` (a hyphen in the name is `_` in those two
prefixes, as the runtime spells a block's resources: `my-shop` owns
`site__my_shop__*` and `SITE__MY_SHOP__*`).

Scaffolding only stages source, the same as any other write under `blocks/`;
nothing serves until the block is compiled. If anything already exists under
`blocks/<name>/` the call is refused rather than overwriting — a directory
with a stray file in it is a block someone started, and writing a template
over it would leave a crate that is neither.

`dev_read_reference` returns the authoring guide: the block API, the host
services (database, storage, config, logging), what each refusal diagnostic
means, the limits, and the complete source of both templates — spliced
in at render time from the very files `dev_create_block` writes, so the guide
cannot drift from them. Read it before writing Rust.

The same response carries `site_markdown` — the site-authoring guide this
sandbox's seed ships: the page skeleton, the shop pieces, what a write
refuses — `template`, the seed's name (`dev_status` reports it too), and
`suggested_prompt`, the task the workspace page suggests for that template
(empty when it suggests none or the sandbox has no seed). Read
`site_markdown` before writing under `site/`.

### Compiling one

The Compile button — or the `dev_compile_block` tool — compiles
`blocks/<name>/` in the browser. The toolchain (about 72 MiB, downloaded
on first visit) downloads and starts in the background as soon as the
workspace has a block — on page load, or when the first block is
scaffolded — and a workspace with no block never loads the compiler.
Starting a session includes building the `wafer_guest` crate once, about
30 seconds; a compile that arrives before that has finished waits for it.
After that, each compile rebuilds only the block's own crate and takes a few
seconds (measured: about 2 seconds for the `hello` template and about 6 for
`table`). A block from before the SDK was a crate — three files, with its own
`src/wafer_guest.rs` — still compiles, rebuilding its copy every time, in
about 20 seconds, and staging still checks it against the guest version its
own vendored copy states. A failed compile returns diagnostics (file,
line, column, message) without touching the live site; a successful one is
validated, staged and activated automatically, the same as any other
change.

Limits: at most 16 blocks per workspace; one compile at a time, with a
120-second timeout; a compiled block's artifact must be 4 MiB or smaller; a
source file (workspace-wide, not just under `blocks/`) must be 512 KiB or
smaller.

## Stocking the shop

The `shop_*` tools are curated projections of the products admin API,
registered only on `/b/dev`:

`shop_list_products`, `shop_create_product`, `shop_update_product`,
`shop_delete_product`, `shop_restore_product`, `shop_list_groups`,
`shop_create_group`, `shop_list_offers`, `shop_create_offer`,
`shop_update_offer`, `shop_publish_offer`, `shop_archive_offer`.

A new product starts in `draft` and is invisible to shoppers until
`shop_update_product` sets `status: "active"`. A new offer starts in
`draft` and is unpurchasable until `shop_publish_offer` publishes it.
Orders, refunds, payment links, sellers, provider/Stripe settings, users,
roles and site settings are deliberately out of reach of these tools — an
agent working on `/b/dev` can build and price a catalog, not move money or
touch accounts.

Anyone who opens `/` — the same browser, or an incognito window — sees the
published catalog as an anonymous shopper. There's no cart, and no real
checkout: without a Stripe key configured, starting a checkout returns an
honest error instead of pretending to take payment.

## Export

The Export button — or the `dev_export` tool — downloads a zip you can
serve from any ordinary static file host. Each visitor then runs a copy of
their own in their browser: an order or a message stays there and never
reaches you, so a shop cannot go online this way. (`dev_export_manifest` answers the
same question without downloading anything: every file the bundle would
carry, with its size, and how many rows of each data table.) The zip holds:

- the runtime shell: not the files the sandbox itself serves, but its
  *export shell* — a second bundle every sandbox deployment carries at
  `/__impresspress_dev/export-shell/`, built as a plain site around a
  runtime compiled without the workspace (no `/b/dev`, no compiler adapter,
  no agent tooling — not even switched off). The export copies it file for
  file, checking each against the digest its manifest lists, and changes only
  the boot page's title to your site's name. A deployment built without one
  refuses to export, with a message saying to rebuild it with
  `examples/dev-sandbox/build.sh`; it never ships the sandbox's own runtime
  instead;
- `seed/site/**` — your site files;
- `seed/blocks/<name>.wasm` and `seed/blocks/<name>/src/**` — every backend
  block's compiled artifact *and* its source, so the export stays editable
  and recompilable, not a binary drop;
- `seed/wafer_guest/**` — the guest SDK crate the blocks depend on by path,
  whenever there is at least one block, so `cargo build --release --target
  wasm32-wasip1` inside `seed/blocks/<name>/` works on your own machine;
- `seed/data.json` — a snapshot of your shop's data;
- a `README.md` explaining how to serve it and what it contains.

**What `data.json` carries:** products, offers, groups, types, templates
and presets, non-sensitive site configuration, and your own admin account —
`users`, its password hash, and its role assignment, `Replace`d as a set so
a fresh copy's own bootstrap admin is gone once yours is imported. You own
that account, and the export's README says so. A site that starts without an
administrator makes its bootstrap admin: if you edit `data.json` so that it
brings accounts and no administrator, the site has those accounts and its
bootstrap admin.

**What it deliberately leaves out:** everything scoped to *this running
instance* rather than to the shop — orders, purchases, refunds,
entitlements, payment links, seller accounts, Stripe/provider operations
and webhook events, sessions, tokens, API keys, and the audit log. On the
rows that are exported, every Stripe/provider-linkage column (a product's
`stripe_product_id` and `seller_account_id`; an offer's `stripe_product_id`,
`stripe_price_id` and `sync_status`; an offer component's `stripe_price_id`)
is reset to "not yet synced" — those ids point at Stripe objects belonging
to *this* instance, not wherever you re-host the export.

**When it is imported.** On the first load of the site, in each browser. The
whole bundle is fetched and checked before any of it is stored, so a bundle
that is incomplete or changed is refused and leaves nothing behind. A load
that found no bundle, or could not fetch it, or refused it, is made up for by
the next one, for as long as nobody uses the site: once there is a file in
the workspace, or an account created since the first load, nothing is
imported over them. The variable `IMPRESSPRESS__DEV__SEED_ERROR` says why a
bundle is not on the site; `dev_status` reports it as `seed_error`. To import
it after all, clear the site's data in that browser, which also deletes what
was made there.

The rows of `data.json` go into the database in one transaction, together
with the generation the site becomes: a load that ends half way has brought
all of them or none, and the next one goes on from there. `users`,
`local_credentials` and `user_roles` replace what is there; every other table
is upserted by id.

To serve an exported bundle, unzip it and point an ordinary static file
server at the unzipped directory:

```sh
python3 -m http.server -d <unzipped dir>
```

Then open the printed URL and sign in with your account. The exported
bundle is a site, not a sandbox — there is no `/b/dev` on it and no
in-browser compiler, because neither is compiled into its runtime.

**Change the admin password before serving an export anywhere but
localhost.** Every sandbox is seeded with the same starter admin account
(its email and password are shown on the workspace page), and the export
carries that account — so until you change it, anyone who gets the folder, or who can
reach the host you serve it from, is an admin of the exported site. Sign in
as that admin and change it on `/b/userportal/security`. The
"they're throwaway because this is a per-browser instance with nothing of
consequence behind it" premise stops holding the moment a copy of the
instance leaves the browser.

`seed/data.json` carries the user accounts, including their password
hashes — PBKDF2-HMAC-SHA256, since the sandbox is a browser deployment (the
native binary's Argon2id is too slow in wasm). They are in there so signing
in to the copy works with the same credentials; treat the folder the way you
would treat any export of an account table.

## Browser requirements

The sandbox and every site exported from it run in the browser. They need one
of these, or newer:

| Browser | Version | What came with it | An app was started in |
|---|---|---|---|
| Chrome, Edge | 96, on Android 109 | WebAssembly 2.0, which the runtime is built as; on Android `createWritable()` | Chromium 96 and 147 |
| Firefox | 147 | service workers that are ES modules, as `sw.js` is | Firefox 148 |
| Safari | 26 (iOS 26, iPadOS 26) | `createWritable()`, which writes the database and the files in OPFS | WebKit 26.4 on Linux |

The window has to allow storage as well; a private window of Firefox or Safari
does not. Before it starts anything, the boot page asks for the service worker
and the storage, and where one is missing it says in one sentence what to do.
A private window of Safari answers as a failing disk does, so there the
sentence comes a little later, on the screen that says the app couldn't start.

`/b/dev` also has to be cross-origin isolated: the sandbox sets
`Cross-Origin-Opener-Policy: same-origin` and
`Cross-Origin-Embedder-Policy: credentialless` so the document gets
`crossOriginIsolated`, which is what makes `SharedArrayBuffer` — and so the
in-browser Rust compiler — available. The compiler needs a newer browser than
the table says: Chrome or Edge 137, which brought the current form of
WebAssembly's exceptions (`exnref`). An older one downloads the compiler and
then stops at a `CompileError`. The workspace and its database live in OPFS.

In practice that means a **Chromium-based browser** — with WebMCP support
for an agent to call the tools directly, or without it through the
[Tool console](#without-webmcp). Safari does not implement the `credentialless` cross-origin-embedder-policy
mode the sandbox relies on, so it gets no cross-origin isolation and no
in-browser compiler. In Firefox only an app without the sandbox has been
tried, and version 148 starts it; the workspace and its compiler are untested
there.

The isolation is for the compiler. A sandbox of
[pages only](#a-sandbox-of-pages-only) has none and is not isolated.

## Resetting

Clearing this site's data in your browser (or opening it in a fresh or
incognito profile) throws the instance away completely: the service worker,
the database, everything under `site/` and `blocks/`. There is no
server-side copy to fall back on — export first if you want to keep
anything.

A start that can no longer read the site's files, and has nothing to write them
again from, says so and offers the same as a button. Nothing is erased before
somebody presses it.

## Known limits

- No crates.io dependencies for backend blocks — standard library only, and
  no procedural macros.
- No network access from a backend block, and no cross-block calls — a
  block's *frontend* talks to other blocks over HTTP like any page does.
- No cart, no multi-product checkout.
- No real payments — without a configured Stripe key, checkout returns an
  honest error rather than pretending to charge.
- No collaboration — one visitor's browser is one instance, with nothing to
  share it with.
- Workspace quotas: up to 2,000 files, 512 KiB per file, 64 MiB of stored
  content in total (earlier generations make room for a change), and 16 backend blocks. A sandbox of
  [pages only](#a-sandbox-of-pages-only) keeps less.
- `dev_write_files` writes at most 64 files per batch; a larger change is
  several batches, and so several generations.
- No switching templates inside a workspace; each template is its own
  sandbox.

## See also

- [`docs/superpowers/specs/2026-09-02-dev-sandbox-design.md`](superpowers/specs/2026-09-02-dev-sandbox-design.md) —
  the full design, including every decision this guide only summarizes.
- [`examples/dev-sandbox/README.md`](../examples/dev-sandbox/README.md) —
  building, serving and deploying the sandbox bundle itself.
- [`examples/pages-sandbox/README.md`](../examples/pages-sandbox/README.md) —
  the sandbox of pages with an example site.
