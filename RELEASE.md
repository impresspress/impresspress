# Releasing Impresspress

## Version Scheme

Impresspress uses [Semantic Versioning](https://semver.org/): `MAJOR.MINOR.PATCH`

- **MAJOR** — breaking changes to CLI flags, config format, or stored data
- **MINOR** — new features, new blocks, new config options
- **PATCH** — bug fixes, security patches, dependency updates

## Upgrade Notes

Notes for operators upgrading an **existing** deployment. Every target
applies a release's pending block migrations before it serves it: a native
server at every boot, a Cloudflare deploy (`impresspress deploy`) before the
new version is promoted, a browser install on the first boot of a bundle that
changes them. Before 1.0, an upgrade may require wiping local data.

Older entries say "upgrade with `--run-migrations`"; that flag is gone, and
what it did happens on every native boot.

### "Change this site": a site that is online opens in the browser to be changed

**What changes.** The page of a site that runs with `impresspress site` has the button
"Change this site". It opens the browser workspace with the pages that are online, in any
browser, also one that never saw the site. The owner or their assistant changes them there,
and "Publish the change" brings them back. No connector, no second key and no zip are needed.

- The workspace names the address of the site and replaces nothing before a yes. Where work
  is in it that is not online, it says so first and offers the download. Whoever has begun
  to change the same version can go on with that.
- Only pages that are online go over, no messages and nothing that waits to be published.
  They go to the first address in `IMPRESSPRESS__SITE__SANDBOX_ADDRESSES`, which is
  `https://build.impresspress.org` until somebody sets another. The site needs
  https, or to be on the same computer.
- The workspace knows from then on where the site is online, and as which version. So the
  site asks for no tick when the change is published.
- Pages that started from something older now lead to this button. "Replace everything" on
  `/b/dev/online` is still there for whoever wants that.
- `dev_status` says in `online` where the site is online, and an assistant reads that it
  changes only what it is asked for.
- In the workspace `/b/dev/change` is new, `POST /b/dev/api/site/replace` takes `from`,
  `PATCH /b/dev/api/project` needs `site_sha256`, which a download names in the header
  `X-Site-Sha256`, and `impresspress__dev__project` has a column of that name. The migration
  runs when the workspace is opened the next time.
- A site larger than a browser workspace (100 files, 10 MB in all, 512 KB in one file) is
  changed on a computer: "Download the site", then "Open a zip".

**Who has to act.** Nobody. A workspace and a site have to be of the same release for it.

### "Open a site here": a zip of a site opens in the browser

**What changes.** A browser workspace of pages has a page `/b/dev/open`. It opens the zip of
a site: a download from the same or another browser, one that a site made that runs with
`impresspress site`, or a folder that somebody packed. The workspace, its download and "Put
it online" link to it.

- The page says what is in the zip before anything changes. One press on "Replace it" puts
  that site in the place of the one that is there, as one version. The earlier site stays
  among the earlier versions.
- The limits are those of the workspace: 100 files, 10 MB in all, 512 KB in one file.
  Messages in a zip stay in it.
- The site from the zip has no address yet, also where the earlier one was online. Going
  back to a version of the earlier site begins anew in the same way: the first time it goes
  online after that, the site asks for the tick "Replace the whole site".
- `dev_list_generations` lists such a version with the `cause` `rollback`. No tool opens a
  zip.
- The prompt and the guide of the example are left out while another site is there, in the
  workspace and in `dev_read_reference`. They are back with a version of the example.
- When the device has no room left, the workspace answers 507, which was 500.

**Who has to act.** Nobody. The migration `dev/008_brought_by` adds a column to
`impresspress__dev__generations`.

### "Publish the change": a site that is online is changed without replacing it

**What changes.** A browser workspace of pages remembers where its site went online, and as
which version. `/b/dev/online` then begins with "Your site is online" and the button "Publish
the change at …", in every tab and after a restart of the browser. At the site one press on
"Publish" is enough: it asks for the tick "Replace the whole site" only when that is true.

- When something newer is online than what the workspace started from, the site says so and
  changes nothing. "Your site did not take the change?" on `/b/dev/online` leads on: start
  again from what is online, or hand everything over, and the site asks for the tick.
- Another address is another site: it is told neither the version nor the first address.
  What is remembered is the last one where something was published.
- `site_places` says it too, as `online`. No tool sets it.
- The workspace has one table more, `impresspress__dev__project`. What is stored in a
  browser stays; the migration runs when the workspace is opened the next time.
- The messages between the two tabs say more: `files` has `published_at` beside `base`, and
  `published` has `round` and `published_at`. A workspace and a site have to be of the same
  release for it.

**Who has to act.** Whoever put a site online with a build from before this: the first change
still asks for the tick, once.

### Building a site of pages: the texts begin with where the site can go

**What changes.** Only texts, and all but the last in a bundle with `offer = "pages"`:

- `/llms.txt` and the guide that `dev_read_reference` returns begin with what to ask
  first: a computer that can stay on, web hosting, or neither. With neither there is no
  place to go online yet, and an assistant says so before it builds.
- The place is called a site builder, and the page with the tools a workspace. Addresses,
  settings and the names of tools are the same as before.
- A write that is refused says what to do instead. Whoever compares these sentences word
  for word finds others.
- A shop or backend blocks made in the browser cannot go online yet. `/llms.txt` says so
  before anything is built, in the example sandboxes of either kind.

**Who has to act.** Nobody.

### "Put it online": hand a site over to a server of your own

**What changes.** Where a site of pages is built in the browser, `/b/dev/online` hands it
over to a site that runs with `impresspress site`: type the address of that site and press
"Put it online". The site opens in a new tab and gets the pages there. Its owner types the
key, looks at the pages and presses "Publish". The key can also be made after the pages
came, and either tab can be loaded again on the way. The downloaded zip is the other way:
for pages from another device, a browser that is too old, or one that opens no tab.

- The files go to exactly the address that was typed. When the site answers from another
  one, such as `https://www.bakery.example`, that is named, and a press uses it. Once the
  page was loaded again, it asks whether that site is yours.
- An address needs `https://`, except on the same computer. When the whole link of the
  program is pasted, only the address stays.
- No tool for assistants hands a site over. `site_places` says what its user does.
- `/b/site` says "New pages from the page where you build your site" when they come from
  an address that is built in, and names any other. Built in are
  `https://build.impresspress.org` and `https://sandbox.impresspress.org`. What was built
  at one of them is in the browser under that address, and not under the other.

**Who has to act.** Nobody.

### "Put it online": where a site of pages can go

**What changes.** Where a site of pages is built in the browser, the bar and the
workspace lead to a new page, `/b/dev/online`. It counts what the site is made of and
names the places that fit it, the best one first: a server of one's own, with the
steps to start `impresspress site` there, or a web host, with the download. For each it
says what works and what is needed. An assistant gets the same answer from the new tool
`site_places` (`GET /b/dev/api/places`).

All of it is there only in a bundle with `offer = "pages"`. The page leads to the packages
of the latest release and to the instructions on `https://impresspress.org`.

**Who has to act.** Whoever deploys such a bundle, before they do: the latest release has
to have `impresspress site`, and the website its instructions.

### `impresspress site`: a site of your own on your computer

**What changes.** `impresspress site` starts an empty site of pages in the current
folder. It prints the site's address and a link that works once: whoever opens it gets
the key to the site, and changes the site with it at `/b/site`. Such a site has its
pages and the contact form, and no accounts, admin pages or shop.

- Everything is kept in `data/` in that folder, or in the one that `--folder` names.
  A folder whose `data/` another ImpressPress uses is refused, and so is a second start
  while the site runs. An ImpressPress whose `.env` puts its database elsewhere is not
  recognised, so give the site a folder of its own.
- It listens on `127.0.0.1:8090`. `--port` changes the port, `IMPRESSPRESS_LISTEN` the
  whole address. `--address https://...` is what people open it at, for the link.
- An https server in front of it on the same computer is trusted to say who a visitor
  is, in `X-Forwarded-For`, so each visitor has a limit of their own at the contact form.
  `IMPRESSPRESS_TRUSTED_PROXIES` names other ones, and trusts nobody when it is there and
  empty. A site that listens outside this computer trusts none unless that setting names
  it.
- That https server has to write the visitor's address into `X-Forwarded-For` itself, and
  pass on the name people opened. Caddy does both without being told. nginx needs two
  lines beside its `proxy_pass`:

  ```
  proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
  proxy_set_header Host $host;
  ```

  With a port in the address people open, such as `:8443`, write `$http_host` in the place
  of `$host`. Without the first line all visitors share one limit, or a visitor who sends
  that header chooses the address that counts.
- `--new-key` prints a link that makes a new key, when the key is lost. The old key works
  until then. A link that was not used ends with the next start.
- Started as root on a site that belongs to another user, such as the one of a service, it
  names the command for that user, with the names of the settings to bring along, and
  changes nothing. A new site that root starts in somebody else's folder says so. Who cannot
  write the files of a site hears whose they are.
- Without a terminal, as in a service, the link is not printed. It is then in the file
  `data/impresspress.db.link-to-the-key.txt`, until the program stops.
- With PostgreSQL, one program keeps the site of a database. When the connection was gone
  and another program took the site over meanwhile, the first one says so and stops.
- No `.env` is read. The log has warnings and errors only, unless `RUST_LOG` says
  otherwise.

`impresspress` without the word `site` is what it was.

Rust: `impresspress_server::AppHooks` has a new field, `decided_settings`. The feature
`site` of `impresspress`, on by default, brings the command.

**Who has to act.** Nobody, unless a Rust program names every field of `AppHooks`: add
`..AppHooks::none()`.

### Downloading a site of pages: a choice for its contact form

**What changes.** Where a site of pages is built in the browser, the download
asks what the pages have in the place of the contact form, which needs
ImpressPress: a link for e-mail, nothing, or the form itself for a server with
ImpressPress. A site without the form is downloaded at once. README.txt says how
to put the pages on a web host. The zip has a new file, `impresspress-site.json`,
by which the owner's page of a site knows what it opens.

`POST /b/dev/api/export` takes the choice:
`{"form":"keep"|"leave_out"|"mail","mail":"..."}`. `GET /b/dev/api/export` and the
tool `dev_export` keep the form, and the tool's result says so.
`GET /b/dev/api/export/form` names the pages that have it. Both new addresses are
there only in a bundle with `offer = "pages"`.

**Who has to act.** Nobody.

### Contact form: messages can be deleted, and new ones are counted

**What changes.** Four things, for an administrator:

- `DELETE /b/contact/api/messages/{id}` deletes a message for good. The answer is
  200 also when it is not there any more: `deleted` says whether it still was, and
  `total` how many messages are left.
- `GET /b/contact/api/messages/new` says how many messages are new, as `new`: those
  sent with the form that nobody marked as seen.
- `POST /b/contact/api/messages/seen` with `{"ids":["..."]}`, 1 to 100 ids of
  messages that were shown, marks these as seen and no others.
- `GET /b/contact/api/messages` also gives each message's `seen_at` (`null` while it
  is new) and the time of the list, `listed_at`. With `before` and `before_id`, the
  `created_at` and `id` of a message, it lists what follows that one, so nothing is
  left out or repeated when messages come in or are deleted meanwhile.

Migration `002_messages_seen` adds the column `seen_at` with an index. Messages that
are there before the upgrade do not count as new, because nobody kept which of them
were read, and neither do messages taken in from another site.

**Who has to act.** Nobody.

### Contact form: messages can be taken in

**What changes.** `POST /b/contact/api/messages/import` takes in messages that
another site's contact form took, for an administrator:
`{"messages":[{"name","email","message","created_at"}]}`, 1 to 100 at a time, as
`GET /b/contact/api/messages` lists them. Each keeps the time it was sent. The
answer says how many were stored and how many were here already, so the same
messages can be sent again without a double. A time can be up to five minutes
ahead, for a clock that is fast. When a message breaks a rule of the form, none is
stored, and the answer names every such message in `wrong`, by its `index` and
`fields`.

Rust: `stored_content::at_most` is now `util::at_most`.

**Who has to act.** Nobody, unless a Rust program calls `at_most`.

### There is no agent card

**What changes.** `/.well-known/agent.json` is a 404. The A2A agent card that was
there named the address `/a2a`, where nothing answers, and was not valid by the
present A2A specification. A file of your own at this address is not served.
`/openapi.json` and `/b/webmcp/manifest.json` describe the same endpoints as
before.

Rust: `ui::SiteConfig::load` and `load_for_auth` take the request's message as a
second argument, and `SiteConfig` has a new field, `has_tools`.
`site_address::described_at` returns an `Option<String>`, what was `known` in
`DescribedAt`, which is gone. wafer-run is at
`3345a79a`, where `wafer_core::discovery::generate_openapi` takes a `SignIn` and
`generate_agent_card` is gone.

**Who has to act.** Whoever reads the card, and whoever calls one of these
functions.

**What to do.** Read `/openapi.json` instead of the card. Pass the message that
the page answers. Set `has_tools: true` in a `SiteConfig` of your own.

### Rust: a program can run a few named blocks, without accounts

**What changes.** `ImpresspressBuilder::only_blocks` and
`impresspress_server::AppHooks::only_blocks` run only the blocks they name.
Nobody can sign in to such a program, and it answers nothing but the public
addresses of those blocks. Its `/openapi.json` offers no sign-in, and its title
is `WAFER_RUN_SHARED__APP_NAME`, or "Website" when that is not set. Its pages
load the script that offers tools to a browser's agent only when it has the list
of them, `/b/webmcp/manifest.json`. A route that such a program adds is an
`ExtraRoute::refined` one, and its block declares each address. A program that
does not use them runs as before.

Some Rust interfaces changed with it:

- `AppHooks` has a new field, `only_blocks`.
- `platform_state::variables::seed_and_load` and `seed_auto_generated`, and
  `impresspress_server::filter_to_declared_keys`, take a new last argument: whose
  settings the start takes, a `config_vars::StartSettings`.
- `ImpresspressRouterBlock::with_extra_routes_arc` is no longer public.
- `impresspress/contact`, `impresspress/files`, `impresspress/legalpages`,
  `impresspress/tickets` and `impresspress/dev` now require
  `impresspress/system`, which has the styles and scripts of their pages.

**Who has to act.** Whoever builds a program of their own on these crates and
uses one of them. Whoever uses `impresspress serve` has nothing to do.

**What to do.** End an `AppHooks { … }` with `..AppHooks::none()`, or set
`only_blocks: None`. Pass `&StartSettings::of_every_block()` as the new argument.
Call `ImpresspressRouterBlock::with_extra_routes` with the list of routes itself.
A program that registers one of the five blocks above on a runtime of its own
registers `impresspress/system` there too; `ImpresspressBuilder` does that by
itself when it runs every block.

### Browser: the start page can say what an app is

**What changes.** `[app] boot_about` in `impresspress.toml` names a file with a
piece of HTML, like `boot_notice`. The start page shows it below everything else.
It can be read without JavaScript and does not stand in the way of a visitor who
waits. The two sandboxes in `examples/` use it to say what they are.

**Who has to act.** Nobody. The start page of an app without it is the same as
before.

### Native: a server that says it is open can be stopped cleanly

**What changes.** A native server that is stopped right after it logs
"open http…" now closes its database. Until now SIGTERM or Ctrl+C at that moment
could end it at once.

`impresspress_native::serve_until_shutdown` takes a second argument: what to do
once the server can be stopped, for example log that it is open.

**Who has to act.** Whoever starts a native server of their own in Rust with
`serve_until_shutdown`: pass that as a closure, or `|| {}` for nothing. Whoever
uses `impresspress serve` or `impresspress_server::run` has nothing to do.

### An app in the browser starts without a network

**What changes.** After one visit the app opens offline, and a slow connection
no longer delays its start. The browser keeps the database engine with the app,
as it already keeps the app's program, and a new version replaces both together.

**Who has to act.** Whoever uploads a chosen list of files instead of the whole
build: `vendor/sql-wasm-<hash>.wasm` is new, and without it the new version does
not install. `vendor/sql-wasm.wasm` must stay too, for browsers that still have
an earlier version.

### Plain logs outside a terminal, and a shorter menu

**What changes.** The server's log has colours only on a terminal. In a file,
in `docker logs` or in another program it is plain text. `NO_COLOR` still
switches the colours off everywhere.

The admin menu and the search (⌘K) show "Vector indexes" only where the server
has a vector store. The page itself stays at `/b/vector/`.

**Who has to act.** Nobody. A script that takes the colour codes out of the log
can stop doing so.

### Cloudflare: the secrets for the first administrator work on every site

**What changes.** A Worker now uses these three of its secrets by itself while
the site has no administrator. Until now it did so only if the site's own code
handed them on.

- `WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_EMAIL` and
  `..._BOOTSTRAP_ADMIN_PASSWORD`: the next deploy creates the administrator with
  that address and password. An address in the settings, and a password that an
  earlier version stored, go before these secrets.
- `..._BOOTSTRAP_ADMIN_TOKEN`: whoever enters it at `/b/auth/bootstrap` within
  24 hours becomes the administrator.

A site that has an administrator does not change. The address can still be
changed in the settings.

**Who has to act.** Whoever has one of the three set on a Worker whose site has
no administrator:
- Do you want the administrator that they give? Then deploy.
- If not, delete them before you deploy this version, with
  `wrangler secret delete <name> --name <your Worker's name>` and the environment
  variable `CLOUDFLARE_ACCOUNT_ID` set to the project's account.
- Is only the address set, or does it belong to an account? Then there is still
  nobody. The deploy goes on and says at its end why, and what to set.

**What you may do.** Delete the password or the token once the administrator can
sign in. While one is set, each new instance of the Worker asks the database
whether there is an administrator. A site whose own code hands these secrets on
can take that code out.

### A site starts without its first administrator

**What changes.** With only the address set
(`WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_EMAIL`), or with a
`..._BOOTSTRAP_ADMIN_TOKEN` that is too short, a site without any account did
not start, and a Cloudflare deploy stopped. Now it starts, without an
administrator, and logs an error that says what to set. After that, the next
start or deploy sets the administrator up. This holds for a native server, on
Cloudflare and in the browser.

`impresspress deploy --target cloudflare` says at its end when the site has no
administrator, with the commands to run.

**Who has to act.** Whoever relied on the failed start to notice this: look for
"the site has no administrator" in the log.

### A start never erases what the app stored in a browser

**What changes.** A start of the app never erases what is stored; only the
person does. When the app cannot start in a browser, it restarts once where that
can help. If it still cannot, its page says why and offers two things: "Try
again", which keeps everything, and "Reset local data and reload", which starts
anew. This is the same in every build. A tab that waits for a reset in another
tab says so, and "Keep waiting" leads into the app once that reset is done.

The setting `opfs_wipe_on_recovery` under `[assets]` in `impresspress.toml` is
gone, whatever its value.

**Who has to act.** Whoever has `opfs_wipe_on_recovery` in an
`impresspress.toml`: take the line out. `impresspress build` and
`impresspress serve` stop at it and say so. Visitors of an app: nobody.

### Browser: a page opened over http goes to https

**What changes.** An app that runs in the browser needs https, or localhost. When
its page is opened over `http://`, it now goes to the same address over https by
itself, where https answers. Elsewhere it stays, says what it needs, and offers a link to
the https address. If another program answers there, the visitor lands on that.

**Who has to act.** Nobody. A host that redirects http to https itself does so
before the page is asked.

### Browser: the first visit says what it does

**What changes.** While an app that runs in the browser downloads for the first
time, its page shows how far the download is and, after some seconds, how much
there is to download. A new version that cannot be downloaded leaves the one in
place to start. A slow download no longer brings up the choice to restart or reset
before 90 seconds have passed. Where the app cannot start in a browser, the
reason is the page's main message, with a button that copies the address.

**Who has to act.** Nobody. A notice of your own (`[app] boot_notice`) is not
shown where the app cannot start.

### Browser: the start page waits less for a new version while another tab is busy

**What changes.** While the start page of an app that runs in the browser waits
for a new version (after a reset or a restart, say), that version usually takes
over within moments, also when another tab of the app sends requests. Before, it
could take half a minute or longer in Chromium. Requests without a break can
still hold it up; the page then asks what to do, as before.

**Who has to act.** Nobody.

### Your own pages: a native server serves them from their folder

**What changes.** A native server reads the project's pages in
`frontend/build/`, or else `public/`, where they are, whatever storage it is
set up with. Nothing is copied: a changed page is there at the next request,
and a removed one is gone. The server chooses the folder when it starts, in the
folder it is given (for an app that passes `.`, the one it is started in), and
logs it. `impresspress build` makes no storage folder and reads no `.env`. An
app's own binary, started without `impresspress serve`, serves the same pages.

The files of `[[assets.overlay]]` in `impresspress.toml` lie over the pages,
also with S3. Only the downloaded program reads that file, not an app's own
binary. A `to` that is absolute, has `..` or a hidden name, or puts a file where
there is a folder, stops the start.

As in a Cloudflare deploy, links among the pages are passed over. Hidden files
(`.env`, `.git`) are not pages; `.well-known` is. `/guide` serves
`guide/index.html`, and `/blog` serves `blog.html` also beside a folder `blog`.

**Who has to act.**
- Whoever deploys `data/storage` after `impresspress build`, or a binary on its
  own: take the pages' folder along, next to where the server starts. Without
  one of the two folders, a server serves the pages that are in its storage, as
  before. With copies of an earlier build there, these are also the pages that
  the project no longer has.
- Whoever put files into `wafer-run/web/site/` in the storage by hand, and has a
  pages' folder too: move them to that folder, which is now the whole site. If
  your build makes that folder anew, put them where the build takes them from.
- Whoever ran an earlier build and has a pages' folder where the server starts:
  you can then delete `wafer-run/web/site/` in the storage folder, whose copies
  are no longer used. Do not delete it on a server without a pages' folder:
  there it is the site.
- Whoever has pages that are links: put the files themselves there.
- Whoever has a file of the server's own in the pages' folder: the storage
  folder, the database, the model cache, the file that `IMPRESSPRESS_ENV_FILE`
  names, wafer's lock file, a file with AWS credentials, or the one that
  `PGPASSFILE` names. The server does not start, and makes nothing there. It
  does not know the key files of a PostgreSQL connection (`sslkey`): keep them
  out of there yourself. Move the file itself out of the folder, and
  then change the setting. With only the setting changed, the file that stays
  there is a page like any other. Move a database together with the files beside
  it whose names begin with its own (`-wal`, `-shm`): they can hold its latest
  changes.
- Whoever has the project's own folder as the pages' folder, through a link:
  give the pages a folder of their own.
- Whoever runs the server as a user that may not read the pages' folder: the
  server does not start, and says why.
- Whoever embeds a server of their own, not `impresspress_server::run`: put
  the pages in its storage yourself.

For an app with its own binary, `impresspress serve` becomes that binary once
it is built (not on Windows): a SIGTERM stops the server, and its exit code is
the one you get.

### Browser: what a broken-off write left is tidied up

**What changes.** While a Chromium browser writes a file, it keeps the new
content in a second file beside it, whose name ends in `.crswap`. That file stays
when the browser ends during the write. After each start of the app's worker,
such files beside the app's database and among its stored files are now removed.
One that is in use stays, and so does everything else.

An upload that was stored, but could not be entered in the app's list of files,
no longer holds its name for an hour in the browser: it can be uploaded again at
once.

**Who has to act.** Nobody.

### Sandbox: the oldest versions of a site make room for a change

**What changes.** What a sandbox stores is limited to 64 MiB, earlier versions
of the site included. A change that needs more room than is left now gets that
of the oldest versions, which go by themselves; before, it was refused. The
answer of the write says how many went (`dropped_generations`), and so does the
workspace page. Up to 20 versions are kept, as before.

These never go: the version that is live, the one that was live before it, and
one that is being downloaded or brought back. If a change does not fit even
then, it is refused, and every version stays.

**Who has to act.** Whoever wants to keep an earlier version for good: download
the site while that version is live.

### Tickets: the report form's page may load its challenge

**What changes.** The page with the public report form (`/b/tickets/submit`)
allows the script and the frame of its challenge, from
`https://challenges.cloudflare.com`, in its own content policy. The policy of
every other page stays as it is.

**Why.** The form works with the default settings.

**Who has to act.** Nobody has to.

- Whoever added that host to `WAFER_RUN_SHARED__CSP_DIRECTIVES` for this form
  may take it out again, and then only the form's page allows it.
- An application that serves these pages through a flow of its own needs one more
  step in it, right after `wafer-run/security-headers`:
  `{ "id": "page-policy", "block": "impresspress/page-policy" }`. Open the form
  once after the upgrade and look at the log: it says so when the step is
  missing.

### The password for the first administrator is used once and not kept

**What changes.** `WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_PASSWORD` and
`..._BOOTSTRAP_ADMIN_TOKEN` are used by the start that sets up the first
administrator, and are not stored as settings. A start takes them from its
environment or its `.env` file, a Worker from its secrets. A value that an
earlier version stored is still used while the site has no administrator. The
first start or deploy that finds one removes it. Of a token only its sha256 is
kept, as before.

The address and the password come from one place. While the site has no
administrator, an environment that has both is used, also over an address that
is stored; one that has only one of the two leaves a stored pair in use, and the
log says so. On Cloudflare a stored address, and a password that an earlier
version stored, go before the ones in the Worker's secrets.

A browser workspace prints the login it came with only while that login works.

Settings no longer has a field for the password, and the Variables page, the
settings API and the import of a site's data refuse both names with a sentence
that says where to set them. The address,
`..._BOOTSTRAP_ADMIN_EMAIL`, is a setting as before.

**Who has to act.**
- Whoever stored one of the two through the settings API: set it in the
  environment instead.
- Whoever started a site with an earlier build and one of the two in its
  environment, and still uses that password: change it. Its text can still be in
  the database file and in backups. With SQLite, `VACUUM;` followed by
  `PRAGMA wal_checkpoint(TRUNCATE);` removes what is left in the file.

**What you may do.** Take the line out of `.env`, or delete the Worker secret,
once you have signed in. It may also stay: it does nothing while there is an
administrator. If the first start was cut off before there was one, start again
with the same line.

### Cloudflare: a deploy works in one account

**What changes.** `impresspress deploy --target cloudflare` works in one
Cloudflare account from beginning to end, also when your login has several: the
one in `CLOUDFLARE_ACCOUNT_ID` if that is set and not empty, or else
`account_id` in `impresspress.toml`. It prints that account before it changes
anything.

`impresspress deploy --target cloudflare secret` works in the account that the
project was built for, and prints it. If `CLOUDFLARE_ACCOUNT_ID` is another one,
it stops: build again first.

**Who has to act.** Whoever sets `account_id` in the file that
`wrangler_overrides_path` names. If it is another account than that one, the
build stops and names both.

**What to do.** Keep the account in one place: take it out of that file.

### Messages, permissions: the JSON that was sent is the JSON that is read

**What changes.** `metadata` of a context and of an entry
(`/b/messages/api/...`), and `actions` of a permission
(`/b/admin/api/iam/permissions`), are JSON in every answer. Only the answer to
the request that created the thing had JSON; every other one had a text with
JSON in it, `"{\"a\":1}"` for `{"a":1}`.

A `metadata` has at most 64 lists and objects in one another. A request with a
deeper one gets a 400 that says so.

`/openapi.json`, and with it the types of the SDK, now describe every answer
with a context or an entry, and say that a setting's `value`
(`GET /b/admin/api/settings`) is a string, which it is in every answer.

**Why.** What a program reads does not depend on which request it comes from,
nor on the database.

**Who has to act.** Whoever, in a page or a program of their own,

- parses that text,
- or sends `metadata` as a text with JSON in it.

**What to do.**

- Take the `JSON.parse` out. What is already stored needs none either.
- Send the value itself. A text with JSON in it comes back as that text from now
  on, but one that is already stored comes back as the JSON in it.

A `metadata` that is already stored and was only `true` or `false` comes back as
`1` or `0`, except on PostgreSQL, and one that is deeper than 64 as a text.

### Native: a stopped server leaves its SQLite database in one file

**What changes.** When a server is stopped with Ctrl+C or SIGTERM and no other
program has the database open, everything is in `data/impresspress.db`, and the
files `impresspress.db-wal` and `impresspress.db-shm` beside it are gone. While
the server runs, and after it was ended by force, all three belong together, as
before.

SQLite puts everything in the one file when the last program closes it. While a
backup tool, a `sqlite3` shell or a second server has the database open,
`impresspress.db-wal` stays and holds the newest rows.

A stop gives a write to the database that is still running 5 seconds. One that
takes longer is rolled back, and the writes that wait behind it are dropped. The
vector store has 5 seconds of its own. So a stop takes at most 10 seconds longer
than `IMPRESSPRESS_SHUTDOWN_GRACE_SECS`, 20 in all by default. A stop with
nothing left to do takes no longer than before.

**Who copies the file of a stopped server.** Look whether `impresspress.db-wal`
is still there. If it is, close the other program first, or copy all the files
together.

**Who has to act.** Whoever stops the server through something that ends it by
force after a time. That time has to be more than 20 seconds, or than your own
`IMPRESSPRESS_SHUTDOWN_GRACE_SECS` and 10. Docker's is 10 by default: use
`docker stop -t 30`, or `stop_grace_period: 30s` in a Compose file. systemd's
is 90, which is enough.

A server that was ended by force keeps every write it had finished: the next
start reads all three files.

### Storage: a folder's address, and a full disk

**What changes.** On a server and in the browser, `/guide` shows
`guide/index.html`. Otherwise it is answered like any address that does not exist:
with the site's home page, or 404 if there is none.

A block that calls storage gets a fixed sentence when storage fails: "the storage is
full" when the disk is full or a quota is used up, with the detail code
`storage.full`, and "internal storage error" for anything else. The detail is in
the log. Whoever uploads a file to a full storage reads "The storage is full", with
the status 507.

On a server, a link in the storage folder that leads to a file is listed with the
size of that file, and one that leads to a folder is not listed. Deleting a link
removes the link, and never what it leads to.

**Who has to act.** Whoever has written a storage service of their own. Return
`StorageError::Full` where there is no more room. The text of
`StorageError::Internal` goes to the log only.

### HTTPS: `Strict-Transport-Security` is for the site's own host

**What changes.** The header is `max-age=31536000`. It was
`max-age=31536000; includeSubDomains; preload`, which also spoke for every
subdomain of the site's domain. A browser that has seen the old one forgets the
subdomains at its next visit over https.

**Who has to act.** Whoever has the domain on the browsers' preload list, or wants
https for its subdomains too.

**What to do.** Send the longer value from the web server in front of
Impresspress. It has to replace the header, not add a second one: a browser reads
only the first. A site on Cloudflare Workers has no web server in front: use the
zone's own HSTS setting there (SSL/TLS, Edge Certificates), with "Apply HSTS
policy to subdomains" and "Preload". Look at an answer of the site afterwards.
If the header is in it twice, use a response header transform rule that sets it
instead.

### Browser: a site survives a crash of the browser

**What changes.** What an app that runs in the browser saves and stores after a
crash of the browser is there at every later start, in every Chromium too: the
database, the stored files and the folders they are in. For that, each start of
the app's worker makes and removes sixty empty files before it writes anything
else. That takes some milliseconds and leaves nothing. While the browser has no
room left for the app, this can fail. It is tried again before every write, and
what is stored before it succeeds may still be lost after a crash.

An empty file `impresspress.saved` now lies beside `impresspress.db`. It says
that a database was saved here. A start that finds it, or a stored file, but no
database does not begin with an empty one: the app stops, says what is missing,
and offers "Try again" and "Reset local data and reload". It erases nothing by
itself. A reset that was cut short, because the page was closed say, is finished
by the next start.

**Why.** Chromium up to 160 can lose what is written after a crash.

**Who has to act.** Nobody, once the new build is online: a visitor's browser
gets both at the next start of the app. Data that was lost before cannot come
back. A browser that has stored files but had lost its database shows the screen
above; the reset removes those files too, and the app starts as on a first visit.
So does a browser in which another app at the same address (protocol, host and
port) keeps files in a folder `storage`, and yours was never opened.

### Browser: a stored file holds the bytes it was given

**What changes.** An app that runs in the browser keeps its files there: what
its visitors upload, the pages of a site, the files of a development sandbox.
Such a file now holds exactly the bytes it was given, in every browser, on this
visit and on the next, also when the app needed more memory while it stored it.

**Who has to act.** Whoever has such an app with visitors in Safari. A file that
an earlier version stored there has other content than it was given. It opens as
unreadable text or as a broken picture, it is far larger than it should be, and
it can hold other data of the app from that browser. This version does not put
it right. The database is not affected: accounts, settings and messages are
there.

**What to do.** Tell those visitors to delete such files, to pass none of them
on, and to upload the originals again. A file stored again is right from then
on. In another browser, only a file that is empty has to be uploaded again.

**A development sandbox** needs nobody to act. Before it opens, publishes or
downloads a file of its site, it compares the file with what was written. Where
the two differ, it stops and names the file. Somebody who used a sandbox in Safari
with an earlier version sees one of two things on the next visit:

- The site as it was, when they had not changed it and your address still serves
  the pages it came with. The source of a block they wrote is listed under its own
  names. Only when the list of files was lost too, what this browser still has of
  that source is in `blocks/recovered/`, without the names of its files.
- Otherwise a page that says "The files of this site can no longer be read in
  this browser". "Try again" there keeps everything. The reset erases what this
  browser stores for the app, and the app then starts as on a first visit: the
  pages it comes with are there, and what was in its database is gone.

The same is true of a site that was made with a sandbox, from the next time you
download it and put it online. A visitor who opened that site in Safari before may
then be asked once, although there is nothing of theirs to keep. The reset brings
them the site as it is now.

In another browser, a page of a sandbox can be empty. Save it again, as it was or
changed. When the workspace page opens such a file without its content, or the
download names it, write the content again or delete the file.

### Site address: mailed links, checkout and provider sign-in need it

**What changes.** A site mails no links, starts no checkout that returns to it
and signs nobody in with a provider until `WAFER_RUN_SHARED__FRONTEND_URL` holds
the address people open it at, such as `https://example.com`. Only on the
server's own machine, at `http://localhost:<port>`, does all of it work without.
Behind a proxy that puts `127.0.0.1` in `Host`, the page a visitor is on says
that they are elsewhere.

- **Links.** What starts with that address is the link in a mail, the page a
  checkout returns to when the storefront names none, and the page a visitor
  lands on after signing in with a provider. Without an address the request is
  answered with a 500, `This site has no public address yet. Set
  WAFER_RUN_SHARED__FRONTEND_URL to its address, for example
  https://example.com.`, nothing is created, and the sign-in page offers no
  provider.
- **The old default is not an address.** `http://localhost:5173`, which every
  older database has stored, says where the site is for somebody on the server's
  own machine and for nobody else.
- **Cookies** are `Secure`, except on a site whose address starts with `http://`
  and, while there is no address, for a visitor on the server's own machine.
  `WAFER_RUN_SHARED__ENVIRONMENT`, which used to decide this, is gone: a row or
  an export that is left does nothing.
- **Signing in over plain http** from another machine answers a 400 that says
  what to do, until the site's address is that `http://` address. On the
  server's own machine it works whatever the address is. On a site with an https
  address, sign in on the server's own machine at `http://localhost:<port>`, not
  `http://0.0.0.0:<port>`; in Safari from version 27.
- **A page at the site's address** is the site's own, whatever a proxy puts in
  `Host`: people sign in, save, sign out and send the contact form there, over
  plain http as well.
- **An address** is `https://` with any host, or `http://` with one that is only
  reached in a home or office network: a private IP address, a name without a
  dot, or one that ends in `.local`, `.lan`, `.home`, `.corp`, `.internal`,
  `.intranet`, `.private`, `.home.arpa` or `.test`. It ends after the host and
  the port. Anything else is refused when it is saved. A site whose stored or
  exported address is something else goes on as if it had none, and its log says
  so at the start.
- **`/openapi.json`** can be read by a page of any
  origin on a site whose address starts with `http://`, and at
  `http://localhost:<port>` while there is none. On an https site, a page of
  another origin reads it when `WAFER_RUN_SHARED__CORS_ALLOWED_ORIGINS` lists
  it.
- **Sessions** name the site's address as their issuer, as browsers send it: in
  lower case, without a slash at the end, and `xn--…` for letters such as `ü`.
  Everyone signs in once more after the address is set or changed, and after this
  update where it is stored in another form or not at all.

**Why.** Links in mails and the return from a payment led to
`http://localhost:5173` on a site that had not set its address. One setting now
says where the site is, and what needs it says when it is missing.

**Who has to act.** Whoever

- has a site that people open from other machines, and has not set its address or
  has set one with a path,
- lets people sign in over plain http,
- runs a frontend on a port of its own during development,
- starts `wrangler dev` with a config that has a route,
- has a page on another origin that reads one of those two documents,
- or sends mail with `email.send_template`, or calls the changed functions in
  Rust.

**What to do.**

- On a native server, set the address in the environment or `.env`, and start
  the server again. It takes the place of the old default, and of a stored
  address that the site cannot use; the log says so. A usable address that an
  administrator has saved stays: change that one in the settings, as "Site
  address", over https or on the server's own machine at
  `http://localhost:<port>`.

  ```
  WAFER_RUN_SHARED__FRONTEND_URL=https://example.com
  ```

- On a Worker, save it in the settings, as "Site address" on
  `/b/admin/settings/variables` or with

  ```
  curl -X PATCH https://example.com/b/admin/api/settings/WAFER_RUN_SHARED__FRONTEND_URL \
    -H "Authorization: Bearer <an administrator's access token>" \
    -H "Content-Type: application/json" -d '{"value": "https://example.com"}'
  ```

- For plain http in a home or office network, set the address people type in the
  server's environment, for example `http://192.168.1.5:8090` or
  `http://nas.lan:8090`. Signing in with a provider needs https there too.
- Nobody signs in from a browser over plain http under a public name, which
  `nas.fritz.box` and the names under `.ts.net` are as well: use https, or the IP
  address.
- For a frontend on its own port, set the address to the frontend's, such as
  `http://localhost:5173`, which a new database no longer has. Otherwise signing
  in with a provider ends at the server's port, and a checkout refuses the
  frontend's pages.
- Leave the routes out of a config for `wrangler dev`, which tells the Worker the
  host of its first route: nobody could sign in at `http://localhost`.
  `impresspress serve --target cloudflare` leaves them out of the one it writes.
- List the origin of a page that reads those documents in
  `WAFER_RUN_SHARED__CORS_ALLOWED_ORIGINS`.
- `email.send_template` requires `base_url`, what the link in the mail starts
  with.
- In Rust, `site_address::link_origin`, `site_address::cookies_are_secure` and
  `site_address::is_on_https` answer for a request, and
  `config_vars::ENVIRONMENT_KEY` is gone. `csrf::request_origin` takes the
  context as well and returns a `Result`.
  `verify_access_token` compares every issuer it is given, an empty one too.

### Browser: an app starts in Chrome and Edge from version 96

**What changes.** The runtime of an app in the browser is WebAssembly 2.0. A
release build starts in Chrome and Edge from version 96; until now it took 119.
Firefox 147 and Safari 26 stay the oldest of theirs, for other reasons
("Browser requirements" in `docs/dev-sandbox.md`).

**Who has to act.** Nobody. Whoever builds a browser runtime of their own and
gives `wasm-opt` the switch `--all-features`, as `examples/minimal-browser` did,
gets the same from the list of switches that is there now.

### Contact form: a new block and table

**What changes.** Every site has a contact form under `/b/contact/`, and a table
for its messages, `impresspress__contact__messages`. Two lines of HTML show the
form on any page of the site:

```html
<impresspress-contact-form><a href="/b/contact/form">Send us a message</a></impresspress-contact-form>
<script src="/b/contact/form.js" defer></script>
```

It asks for a name, an e-mail address and a message. Without JavaScript the link
leads to a page with the same form. A visitor can send 3 messages an hour, and a
site takes 100. An administrator reads them, newest first, at
`GET /b/contact/api/messages`. A message stays until somebody deletes its row.

**Why.** A site takes messages without a service elsewhere and without a setting
of its own.

**Who has to act.** Whoever

- runs a native site behind a reverse proxy without
  `IMPRESSPRESS_TRUSTED_PROXIES`: all its visitors count as one there, so the
  fourth message within an hour is refused, whoever sends it,
- has a route of their own under `/b/contact/`, which the new block now answers,
- has a block of their own called `contact` in a development sandbox: the form
  hides it, the sandbox does not build it again, and a site exported with it is
  refused at its import,
- or does not want the form.

**What to do.**

- Set `IMPRESSPRESS_TRUSTED_PROXIES` to the proxy's address.
- Move your route to another path.
- Give your block another name.
- Switch the block `impresspress/contact` off. The script and the page with the
  form are then not found, so take the two lines out of the pages that hold
  them.

### Rate limits: mail and signalling count in the database

**What changes.** On Cloudflare and in a browser site, mail and signalling
(`/b/signal/`) keep to their limits as on a native server: by default 10 mails
an hour to one address and 100 an hour from one block
(`IMPRESSPRESS__EMAIL__RATE_LIMIT_*`), and 180 signalling requests a minute from
one client (`WAFER_RUN_SHARED__RATE_LIMIT_SIGNAL`). A mail over its limit is not
sent, and the log says so. Each mail is counted twice and each signalling
request once. On D1 a count is two rows written, and four the first time.

**Who has to act.** Nobody. A site that sends more mail than that raises the
limits, or sets them to 0 to have none.

### Rate limits: a refused request writes no count, and old counters are deleted

**What changes.** On Cloudflare and in a browser site, the limit refuses a
client without the database until its window ends (each Worker isolate asks it
once), and `Retry-After` is the time that is left. On D1 a count is one row
written, and three the first time; it was two and four. The request log keeps
its row for a refused request, as for every other, unless
`IMPRESSPRESS_REQUEST_LOG` is `errors` or `off`.

There the first counted request of an hour deletes the counters that are older
than a day, on every site. The tickets' retention pass, which older entries name
for this, does not do it any more. The update itself starts all counters anew,
once.

**Who has to act.**

- Whoever set a window longer than a day: there it is a day at most.
- Whoever reads `rate_counters_deleted` from the answer of
  `POST /b/tickets/api/admin/retention/prune`: the field is gone.
- Whoever counts with `UserRateLimiter` in Rust: `check` takes the identity and
  the category apart, and `key`, which joined them, is gone.

### Cloudflare: an update goes through with API keys and shared files

**What changes.** Auth's migration `015_api_key_expiry_canonical` and files'
`006_share_object_id` run on Cloudflare D1 whatever the database holds. Until
now an update stopped at 015 when an API key had an expiry, and at 006 when a
file was shared. This version goes on from there. Both do the same to every row
as before, in statements that D1 takes.

**Who has to act.** Nobody. A database that already ran them, on any target,
keeps them as they are and runs neither again.

**Rollback.** An earlier build refuses a database in which this version ran or
adopted one of the two ("was applied with content hash …"): a native server does
not start, a Cloudflare deploy through `impresspress deploy` stops, a browser
bundle stops without erasing. `wrangler rollback`, or promoting an older
version, serves, because the request path never plans migrations.

### Native: a server that cannot open its port ends with the reason; wafer-run #507

**What changes.** A native server opens its port as the last step of its start.
When it cannot, or when a block's `Start` fails, the program ends with exit
status 1, and its error output names each block and why:

```
start the server's blocks: 1 block(s) failed to start:
  - block `wafer-run/http-listener`: Unavailable: cannot listen on 127.0.0.1:8090: Address already in use (os error 98)
```

Before, it went on without a listener. The `listening` line in the log comes
once the port is open and holds the address that is open: for port 0 the port
the system chose, for a host name the address it stands for.

**Why.** Whatever watches the server, such as systemd or Docker, sees that it is
not running.

**Who has to act.** Whoever

- starts a server on an address that something else may hold at that moment, or
  that the machine may not have yet,
- has a WASM block of their own under `blocks/`, or adds a block through
  `AppHooks`, whose `Start` returns an error, traps or runs out of fuel,
- or boots a native runtime in Rust without `start_native`.

The blocks impresspress ships do nothing at `Start`, and a Worker or a browser
site never sends it.

**What to do.**

- Set `IMPRESSPRESS_LISTEN` or `--port` to an address that is free, and let the
  service manager start a server that ended again (`Restart=on-failure` in a
  systemd unit, `--restart on-failure` with Docker).
- An empty `IMPRESSPRESS_LISTEN` counts as not set: the address is that of the
  `.env` file, or the default one, `0.0.0.0:8090`.
- Let `Start` fail only when the block is of no use without what it did not get.
- In code, `Wafer::run_start_lifecycle()` returns a `Result`: on an error call
  `shutdown()`, and do not go on to `bind_all()`. `listen` of
  `wafer-run/http-listener` has no default any more, so set it.

### Native: stored files belong to the server's user; wafer-run #504

**What changes.** On Linux and macOS a native server with local storage writes
every file with mode `0600` and creates every folder with mode `0700`, the
storage folder (`IMPRESSPRESS_STORAGE_ROOT`) included. Only the user it runs as,
and root, can open them. A folder that is already there keeps its mode, and a
stored file keeps its own until it is written again. Storage on S3 does not
change.

**Why.** The server decides who may read a file, so everyone reads it through
the server.

**Who has to act.** Whoever has another program read or write the storage
folder itself: a web server, a backup, a job that copies a site into it.

**What to do.** Run that program as the server's user or as root, or let it use
the server's own addresses. `chmod -R u=rwX,go= <storage folder>` gives what is
already there the same modes.

### Paths: every way to write an address leads to the same page; wafer-run #503

**What changes.** A request path is put into one spelling before anything reads
it: only what an address cannot hold as it is stays escaped, empty parts are
merged, and `.` and `..` are resolved. `/b/storage/my%20files/`,
`//b/storage/my%20files/` and `/b/%73torage/my%20files/` are one page.

- A site's file is served under its own name, whatever is in it:
  `My Photo.png` at `/My%20Photo.png`, `café.html` at `/caf%C3%A9.html`.
- The paths a project writes itself work with or without escapes: the prefixes
  given to `add_route` and `add_refined_route`, and the endpoints a block
  declares. `/x/my files/` and `/x/my%20files/` are the same. Two endpoints that
  differ only in that way are one route declared twice, which ends the start
  with an error that names both.
- In a block written with `wafer_guest`, `request.param("name")` is decoded:
  `café`, not `caf%C3%A9`. `request.path` stays escaped.
- An object key that has an empty part, or a part that is `.` (`a//b.txt`), is
  asked for with its slashes escaped:
  `/b/storage/api/buckets/{bucket}/objects/a%2F%2Fb.txt`. The Files pages and
  `@impresspress/sdk` do so. A new file's key can have neither.

**Why.** Links, routes, the request log and the blocks all name the same thing
by the same text.

**Who has to act.** Whoever

- has a site file whose name itself holds an escape, such as `a%20b.png`,
- has objects with such keys, and asks for them with `@impresspress/sdk` or with
  a client of their own,
- has a block written with `wafer_guest` that decodes `request.param(..)`, or
  whose paths or parameters hold a `//`, or more than letters, digits, `-`, `.`,
  `_` and `~`,
- or has a block or a host in Rust that compares the path, takes data out of
  it, or writes `req.resource`.

**What to do.**

- That file is now asked for as `/a%2520b.png`. Renamed to `a b.png`, it keeps
  its address `/a%20b.png`.
- Update `@impresspress/sdk` together with the server: an older one sends
  `…/objects/a//b.txt` as it is, and so reads, or deletes, the object `a/b.txt`.
  A client of your own encodes a key part by part, and one with an empty part, a
  `.` or a `..` as a whole, its slashes as `%2F`.
- Remove that decoding when the block is next compiled. A compiled block has to
  be built again, with the new `wafer_guest`, only if a path it declares, or a
  parameter it does not decode, contains a `*`, `[`, `]`, `^` or `|`, a `%` that
  starts no escape, an escape that this spelling writes otherwise (`%40` is `@`,
  `%c3` is `%C3`), or a `//`.
- `msg.path()`, `req.resource` and `http.path` hold the one spelling, and
  `http.raw_path` the path as it was received: read a URL inside the path, or
  a signature over it, from there. Put a path of your own through
  `wafer_block::http_codec::canonical_path` before you compare it or write it to
  a message, and a route template through `wafer_block::canonical_pattern`.

### Blocks: a response has a status from 200 to 599; wafer-run #501

**What changes.** Any other status, from a block in the server or from a WASM
guest, is sent as a 500 on every target, and the request log's row says 500 too.
A 204, 205 or 304 is sent without a body and without a `Content-Type`.

**Why.** Those are the responses a browser and a Worker can give, so every
target now answers alike.

**Who has to act.** Whoever wrote a block that answers with another status, or
that sends a body with one of those three.

**What to do.** Answer with a status from 200 to 599, and an answer that has a
body with another one than 204, 205 or 304.

### Native: an empty folder starts a server, and an empty setting has its default

**What changes.** `impresspress serve` needs nothing in the folder it starts in:
it creates `data/`, with the database and the storage folder in it. With that,
how a native server reads its settings, keeps its database and is built:

- A setting that is there but empty (`IMPRESSPRESS_DB_PATH=`) counts as not set.
  When it is empty in the environment of the process, such as in a service file,
  the line of the `.env` file applies, and without one the setting has its
  default. Before, an empty variable kept the `.env` file from setting it, and
  most empty settings ended the start.
- `IMPRESSPRESS_PASSWORD_PEPPER_REQUIRED` is the exception. It has to be `true`
  or `false`, and an empty one still ends the start.
- A setting whose value is not UTF-8 text ends the start with an error that
  names the setting and does not show the value. What other programs keep in
  the environment does not matter.
- `IMPRESSPRESS_DB_PATH` is a plain path: one that starts with `file:` or `:` is
  refused. A server never worked with a database in memory (`:memory:`).
- A relative `IMPRESSPRESS_DB_PATH`, `IMPRESSPRESS_STORAGE_ROOT` or
  `IMPRESSPRESS_MODEL_CACHE_DIR` starts at the project's folder, and so do their
  defaults under `data/`. For `impresspress serve` that is the folder it is
  started in: its data stays where it is.
- On Linux and macOS the database and the files beside it (`-wal`, `-shm` and
  `.migrate.lock`) have mode `0600`: only the user the server runs as, and root,
  can open them. The next start gives an existing database this mode. Where it
  cannot, because the file belongs to another user or its disk has no
  permissions (FAT, exFAT), the server starts all the same, and a warning in its
  log names the file. On Windows they have the access rights of the folder they
  are in.
- `just build` puts the program in `target/release-native/`. It is built with
  the new profile `release-native`, for speed instead of size, and so are the
  packages of a release.

**Why.** A first start works in any folder, and a setting means the same
wherever it is read. The server decides who may read the data, so everyone
reads it through the server.

**Who has to act.** Whoever

- has an app in Rust that gives `impresspress_server::run` another folder than
  the one the app is started in,
- writes `file:` before the path of the database,
- exports an empty variable to keep a line of the `.env` file from applying,
- has another program read the database file itself, such as a backup,
- finds the warning "other users of this machine can open this file of the
  database" in the server's log,
- starts `target/release/impresspress` after `just build`,
- or calls `InfraConfig::from_env`, `collect_app_env_vars`,
  `ListenerEnv::from_vars` or `password_peppers_from_env`.

**What to do.**

- Move `data/` into the folder the app gives to `run`, or set absolute paths.
- Leave `file:` out: `IMPRESSPRESS_DB_PATH=/srv/site/site.db`.
- Take the line out of the `.env` file, or export the value you want.
- Run that program as the server's user or as root.
- Give the files to the server's user (`chown <user> data/impresspress.db*`), or
  keep the database on a disk with permissions. The site works without that,
  too.
- Start `target/release-native/impresspress`. The one in `target/release/` is
  from an earlier build.
- `InfraConfig::from_env` takes the project's folder. The other three return a
  `Result`, and so does the reader that the last two take. For the process
  environment that is `impresspress_native::env_value`, and for
  `password_peppers_from_env` it is `env_text`, which keeps an empty value.

### Native: a start says what to open, and the log is quiet

**What changes.** A native server logs `info` lines and above. The `debug` lines
of impresspress and wafer-run, nearly all of what a start printed, are there
when `RUST_LOG` asks for them. The last line of a start is the address to open:

```
INFO impresspress_server: open http://localhost:8090
```

It is in the JSON log too, and in the log of an app that embeds
`impresspress_server::run`. For port 0 there is no such line, and the log's
`listening` line has the port that the system chose. Besides that:

- A site without an administrator says at every start how to get one: which
  setting takes the token, the page where it is entered, and for how long. After
  that time it asks for another token.
- `impresspress serve` no longer prints "ready: run `impresspress serve`".
  `impresspress build` does.
- When a project has blocks under `blocks/`, `impresspress build` and `serve`
  for the native target say that this program does not run them, and what does.
- In a project folder whose path is not UTF-8 text, one error names the three
  settings that have to be absolute paths.

**Why.** Whoever starts a server for the first time reads what to do next.

**Who has to act.** Whoever

- reads the `debug` lines of a server,
- or has set an empty `RUST_LOG=` to keep the log short. Empty counts as not
  set, like the path and listen settings.

**What to do.**

- Set `RUST_LOG=info,wafer=debug,impresspress=debug` for the log as it was.
- Set `RUST_LOG=error` for the errors alone, or `RUST_LOG=off` for no log.

### Workers: the token secret is required

**What changes.** A Worker serves its site only when it has the secret
`WAFER_RUN__AUTH__JWT_SECRET`, of at least 32 bytes. Without one it answers
every request with a 503 that says the site is not configured yet
(`Retry-After: 60`, never cached), before it asks D1 or KV; a cron run builds
nothing; and each of them logs one line with the command that sets the secret.
Three things answer as before: the assets under `/b/static/` that come straight
from R2, the `/_deploy/` endpoints, which tell the deploy itself, and the 404
of a `workers.dev` address that has not been allowed.

The other targets check the same thing when they start, and both make a secret
themselves when none is stored. A native server already refused to start on a
stored secret that is too short; its error now names the key. A browser
install has no operator to correct one, so its boot replaces it with a new one
and logs a warning that everyone has to sign in again.

The Variables page and `/b/admin/api/settings` store only a secret that the
next start can use: fewer than 32 bytes are refused, and the answer says so.

`impresspress serve --target cloudflare` gives the local Worker a new secret
and a new deploy token for each session, and `impresspress deploy` sets both as
Worker secrets, so no project has to write them down. `build`, `serve` and
`deploy` refuse `WAFER_RUN__AUTH__JWT_SECRET` and `IMPRESSPRESS_DEPLOY_TOKEN`
under `[vars]`, or any `[env.<name>.vars]`, in the project's wrangler
overrides: a var is plain text in that file and in the Cloudflare dashboard.

`impresspress deploy` and `impresspress deploy secret` still take both from the
environment when they are exported there. A token secret of fewer than 32 bytes
now stops them before they ask the account anything.

**Why.** Sessions and form tokens all depend on the secret, so it is checked
before a site serves, instead of by each part that uses it.

**Who has to act.** Whoever

- runs a Worker without a usable secret,
- exports a shorter one for `impresspress deploy`,
- has the secret or the deploy token under `[vars]` in the wrangler overrides,
- or builds a runtime or checks tokens in code of their own.

A site deployed with `impresspress deploy` has a secret: the deploy sets one on
a Worker that has none and stops when the one it finds is too short.

**What to do.**

- For a Worker without a usable secret: `openssl rand -hex 32 | npx wrangler
  secret put WAFER_RUN__AUTH__JWT_SECRET --name <worker_name>`. The site serves
  as soon as the secret is set. Replacing a secret signs everyone out.
- With a shorter one exported: unset it, or export one of at least 32 bytes.
  When none is exported, `impresspress deploy` makes one only for a Worker that
  has none; `impresspress deploy secret` always sets a new one.
- With the secret or the deploy token under `[vars]`: remove it from the
  wrangler overrides, and stop exporting that value, which the file's history
  still holds. If the Worker is deployed with it, delete the variable in the
  Cloudflare dashboard as well, right before the next `impresspress deploy`: no
  secret can be added while a variable has its name. That deploy sets a new one
  before it builds. A new token secret signs everyone out; a new deploy token is
  printed once, to be exported for every later deploy.
- In code, the secret is an `impresspress_core::crypto::JwtSecret`, whose `new`
  refuses fewer than 32 bytes:
  - `ImpresspressBuilder::jwt_secret` takes it, and `build` refuses a builder
    without one. `jwt_secret_handle` is gone: a runtime that learns its secret
    while it boots, as the browser's does, gets the cell to fill from
    `jwt_secret_from_seeding`.
  - The builder gives the secret to the router. The profile page, the bootstrap
    page and the `auth@v1` service read it from the runtime's config, so it also
    stays in the `RuntimeConfig`, set with `both`. Without it there, they answer
    a 500.
  - `impresspress_core::handle_request`, and `verify_access_token` and
    `extract_auth_meta` of `impresspress_core::crypto`, take a `&JwtSecret`. A
    block gets one with `JwtSecret::from_ctx(ctx)`.
  - `new`, `with_extra_routes` and `with_extra_routes_arc` of
    `ImpresspressRouterBlock` take an `Arc<OnceLock<JwtSecret>>`. While the cell
    is empty the router answers every request with a 503.
  - In `impresspress-cloudflare`, `make_crypto_service` and
    `ImpresspressCryptoService::new` take a `&JwtSecret` and answer a `Result`.
  - In `impresspress-browser`, `make_crypto_service` and
    `BrowserCryptoService::set_jwt_secret` take a `&JwtSecret`, and
    `BrowserCryptoService::new` takes nothing: until the secret is set, the
    service signs and verifies no token.
  - `token`, `hidden_field` and `verify` of `impresspress_core::csrf` answer a
    `Result`: an error when the runtime has no usable secret.

### Files: a share link opens the file it was made for, and no other

A share link named its file by bucket and key and stayed when the file was
deleted, so a file uploaded later under the same name was open to anyone who
still had the old link. A share now names its file by the id of the object's
row, which a deleted file's name does not pass on. Deleting a file, or its
bucket, also deletes its share links; should that clean-up fail, the link opens
nothing and the Shares pages list it as "File deleted" until someone removes
it. Uploading a new version over a file is not a delete: its links keep working
and serve the new version.

Nor is an upload over a file that failed and could not be cleaned up. The
sweep of abandoned uploads used to delete such a file, an hour later, with the
version it still served. It now deletes only first uploads that never
completed.

**Known limit: a replacement that failed and could not be undone.** Until the
file is uploaded again or deleted:

- it is served with its old bytes, and its links work and new ones can be made;
- the file list and the object listing show the failed upload's size and date,
  and the object listing its content type and the status `pending`;
- `GET /b/storage/api/search` and the admin overview's file count and total size
  (`GET /b/storage/admin/api/stats` too) leave it out;
- it counts towards the quota of whoever started the failed upload, at that
  upload's size;
- while the next upload of it runs it answers 404, and if that upload fails as
  well, the old version and the links can be lost.

Undoing such a replacement is the next change to this block.

A file can be shared as soon as it is stored, and while it is being replaced;
sharing it during a replacement was refused with a 409. A first upload that has
not completed is not a file yet: sharing it is still a 409, and opening it a 404.

A link whose file exists, but whose bytes are missing or whose store is not
answering, answers 503 and is kept, where it answered 404. A read that storage
refuses is a 403 or a 429.

Migration `files/006_share_object_id` adds the column `object_id` to
`impresspress__files__cloud_shares`, fills it in for the links whose file is
still there, and deletes the rest: links whose file is gone, including those
whose file was deleted and uploaded again under the same name, and links for
which the stored dates cannot show that. That takes a readable `created_at` on
both rows (RFC 3339, with an offset) and a file no newer than the link. The
migration cannot be undone, and an older release run against the migrated
database makes links that open nothing once it is upgraded again. A link the
migration deletes has to be created again.

### Dev sandbox: a publish is recorded before its first file

**What changes.** The sandbox's journal names the generation being published,
and is saved, before the first file of the site is written. A service worker
that stops after that finishes the publish on its next start, for a rollback
the workspace's files included. Each publish saves the browser database one
more time.

A publish that fails puts back what it had changed, and its generation is
`failed` with the reason. That goes for a rollback whose workspace cannot be
updated too: it answers 500, the site and the workspace stay as they were, and
it can be sent again. When something cannot be put back, because the disk is
full for example, `dev_status` goes on showing the publish, with phase
`failed` and the reason. The next edit of the site, the next publish or the
next start puts it back first, and nothing new is published until that has
worked. Only a file whose content is no longer stored is not waited for: it
stays as it is, and the failed generation names it.

In the browser, a request that fails answers with its own error, also when the
database cannot be saved at its end. One that succeeded still answers 500
then, `dev_status` included. The journal on the disk goes on saying
`publishing` for a publish that fails meanwhile, so a start finishes it.

**Why.** So that a publish is always either finished or undone, and its answer
says what happened.

**Who has to act.** Only an embedder with its own `RuntimeControl`
(`impresspress_core::blocks::dev::control`), which must implement a new
method, or one that matches on `ActivationError`. A site has nothing to do.

**What to do.** Implement `RuntimeControl::persist`: make every database
write so far durable. A host whose writes are durable when they return answers
`Ok(())`; one built on `impresspress-browser` calls
`impresspress_browser::flush_scope::persist_now()`.
`ActivationError::RollbackNotAdopted` is gone: a rollback that cannot update
the workspace is an `ActivationError::Storage`.

### Dev sandbox: a seed is imported whole, and a missed one is made up for

**What changes.** The first load of a sandbox, or of an exported site, imports
the bundle its origin serves under `/seed/`. All of the bundle is now fetched
and checked before any of it is stored, so a load that cannot import it leaves
nothing behind. Its accounts, products and settings are stored in one write
with the site they belong to: a load that ends half way has brought all of
them or none, and the next load goes on from there.

A load that finds no bundle, or one it cannot fetch or has to refuse, is made
up for by the next, for as long as nobody uses the site: once the workspace
holds a file, or an account was created since the first load, nothing is
imported over them. An import that an earlier version left half done is made
up for as well. A seed that was imported and could not be started is not
imported again.

`IMPRESSPRESS__DEV__SEED_ERROR`, which `dev_status` reports as `seed_error`,
says why the bundle is not on the site, and is gone as soon as it is. That now
includes a manifest that could not be fetched, a site that is in use, and a
seed that a later load could not start.

A file whose name contains a space, `#`, `?` or `%` can be exported and
imported like any other.

**Why.** So that a visitor whose first load went wrong still gets the site,
and a site that somebody works on keeps what they made.

**Who has to act.** Only an embedder that uses `seed` or `data_snapshot` of
`impresspress_core::blocks::dev` itself. A site has nothing to do; the column
this adds comes with the first load of the new version.

**What to do.** Implement `SeedFetch::try_get`, which answers `Ok(None)` for a
file the host does not have. The address it is given is percent-encoded, so
ask for it as it is. Call `seed::on_boot` on every start, before
`activation::converge_on_boot`: it imports the seed and activates it. Who
calls `seed::import` instead hands the `ActivationIntent` it returns to
`activation::request`; the bundle's rows are in it (`ActivationIntent::Seed`
has a field `rows`). `seed::is_fresh` is now `seed::readiness`.
`data_snapshot::import` is now `data_snapshot::import_writes`, which returns
the writes, for one `db::batch`, instead of making them.

### Files: opening and downloading a file from the browser

`GET /b/storage/files/{bucket}/{key}` is the address of a file for a browser:
what the file list links to. It serves the same bytes as
`GET /b/storage/api/buckets/{bucket}/objects/{key}`, and where there are none
to serve it answers with a page, or sends a signed-out visitor to sign in,
where the API route answers JSON. Both take `?download=1`, which serves the
file as an attachment whatever its type.

`GET /b/storage/api/buckets/{bucket}/objects/{key}` answers 503, not 404, for
an object that exists and whose bytes are missing or whose store is not
answering. A read that storage refuses is a 403 or a 429.

### Builds and deploys: the app name is checked, and a stopped deploy says what is live

**What changes.** `[app] name` in `impresspress.toml` is one or more ASCII
letters, digits, `-`, `_` or `.`. Any other name stops `build` and `serve`, for
the web and the native target, before they build anything, with an error that
names the key. A bundle that is given no name takes the one its wasm-pack files
carry, which is checked in the same way. `boot_redirect` may contain a quote.
Text that looks like a placeholder of the bundler, such as `__X__`, is kept as
it is in the name, in `title` and in `boot_redirect`.

`impresspress deploy --target cloudflare` says how far it got when it stops
after the request that migrates the database:

- whether the database is migrated for this release, or may be;
- which version is live, or the command that says so;
- what to do next: run the deploy again, or, when only the cron schedule is
  missing, the one `wrangler triggers deploy` command that it prints.

Its requests to the new version follow no redirect: one is an answer like any
other, and fails the check that got it.

`build`, `serve` and `deploy` with `--target cloudflare` always suggest what the
release profile lacks and print the size of the module. A Worker is always a
release build, and `--release` changes nothing for it.

**Why.** The name stands in the scripts that start the app, so it has to be one
they can carry. And once the database is migrated, a bare "wrangler failed"
leaves open whether visitors already get the new version.

**Who has to act.** Whoever has an `[app] name` with other characters, such as a
space or an apostrophe, and whoever calls the bundler from Rust.

**What to do.**

- Rename the app in `[app] name`. Visitors see `title`, which may contain any
  character.
- In Rust, `impresspress_bundle::bundle::AppConfig::app_name` is an
  `Option<AppName>`: `Some(AppName::parse("my-app")?)`.

### Files: reserved bucket names and keys that cannot be uploaded

`POST /b/storage/api/buckets` refuses the names `admin`, `api`, `direct` and
`files` with a 400: a bucket's pages are at `/b/storage/{bucket}/`, where those
names belong to other pages. An existing bucket with one of them is not
touched. Its objects are served by the API, and its page is reachable only
where no other route has the address, so consider moving its files to a bucket
with another name.

An upload whose key ends in `/` or has an empty folder name (`a//b.txt`) is
refused with a 400. An object already stored under a key that ends in `/` is
still read and deleted through the API. One with an empty folder name can only
be deleted: storage refuses to read such a path.

### Files: the boundary of a multipart upload, and names in quotes

An upload sent as `multipart/form-data` needs a boundary in its `Content-Type`:
1 to 70 printable ASCII characters, with no space at the end. Without one,
`POST /b/storage/api/buckets/{name}/objects` answers a 400 that says so.
Browsers, `curl -F` and the usual HTTP libraries write one themselves. A client
that writes its own `Content-Type` has to name the boundary its body uses.

When such an upload has no `?key=`, the file's name in the body is its key.
Quotes now hold that name together: `filename="a;b.txt"` is stored as
`a;b.txt`. Between them, `\"` stands for `"` and `\\` for `\`. A name that no
quote ends, as in `filename="a.txt`, gets a 400 that asks for `?key=`.

**Embedders (Rust):** in `impresspress_core::multipart`, `multipart_header`
takes the place of `multipart_boundary`, and `extract_multipart_file` takes the
boundary it answers instead of the header.

### Sign-in: a return address that is a download

Signing in from a download link saves the file, and the browser stays on the
login page. After three seconds the page now says that the visitor is signed in
and offers "Continue", to where a sign-in without a return address goes. The
signup page does the same.

### First administrator: set up while the site has none

**What changes.**

- **An administrator ends the setup, not the first account.** The settings for
  the first administrator, `WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_EMAIL` with
  `..._PASSWORD`, or `..._TOKEN`, are read while the site has no administrator,
  however many visitors have signed up by then. Once there is one they are
  ignored, as before.
- **The administrator is always a new account.** When the configured address
  belongs to an account already, that account keeps its role, the site starts,
  and the log says to choose another address.
- **A token has at least 32 characters.** `/b/admin/api/settings` refuses a
  shorter one, and no start installs one.
- **Settings that create nobody**, an email without a password or a token, or a
  shorter token, stop the start or the deploy of a site without any account. A
  site that has accounts but no administrator starts, and its log says which
  setting to correct.
- **Redeeming a token** at `/b/auth/bootstrap` answers a 409 when the site has an
  administrator or the address has an account. A redemption that creates nobody
  leaves every token as it was. The one that creates the administrator ends every
  other token.
- **A token is redeemed and used for nothing else.** `require_role` of `auth@v1`
  takes the credentials of an account, and no bootstrap token.
- **Role names.** `POST /b/admin/api/iam/roles` and
  `PATCH /b/admin/api/iam/roles/{id}` drop the spaces around a name and refuse
  an empty one, or one with a comma, with a 400. A role that already has a comma
  in its name keeps it, and each part between the commas counts as a role of its
  own: rename it with `PATCH /b/admin/api/iam/roles/{id}`.

**Why.** Visitors may sign up before the administrator is set up, and a mistake
in the settings can be corrected in the same place.

**Who has to act.**

- A site that has no administrator yet and is set up with a shorter token.
- Whoever sends the token as a bearer credential (`Authorization: Bearer`).
- A site that has accounts, no administrator, and one of these settings: its next
  start or deploy creates the administrator, or installs the token. On a native
  server the values an earlier start stored count too, also when they are no
  longer in its environment.
- A project that has the token under `[vars]` in its wrangler overrides: a build
  or a deploy refuses it there, as it does the email and the password.

**What to do.**

- Set a longer token, such as the output of `openssl rand -hex 32`, and start
  the server or deploy again. A site that has its administrator needs no token:
  remove a shorter one from the environment of a native server, whose log names
  it at each start.
- Redeem the token at `/b/auth/bootstrap`, and sign in as that administrator for
  the calls that carried the token.
- A Worker whose site should have no administrator: remove the settings.
- A native server whose site has accounts but no administrator: choose one before
  the first start of this version; a site that has its administrator has nothing
  to delete. Stop the server, delete the stored values, and set the address and
  password you want, or a token, in its environment. Set none of them if the site
  should have no administrator.

  ```sql
  DELETE FROM impresspress__admin__variables
   WHERE key IN ('WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_EMAIL',
                 'WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_PASSWORD',
                 'WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_TOKEN');
  ```

  The environment alone does not always decide. An address and a password there
  replace stored ones, and a token replaces a stored token, but a stored address
  and password come before any token, and the upgrade boot of "Config: your
  `.env` applies again, and one boot decides the ties" keeps every stored value.
- Take the token out of `[vars]` and set it with `wrangler secret put
  WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_TOKEN --name <worker>`.

### Pages: which addresses answer JSON to a browser

An address is the API's when it starts `/b/{block}/api/` or
`/b/{block}/admin/api/`. An `api` further along, such as a folder of that name
in a bucket, no longer makes one: a browser gets pages there, and the login
page when signed out.

### Files: a share's `max_access_count` must be a cap

`POST /b/cloudstorage/shares` stored `max_access_count: 0` (or a negative
number) and served the link without a limit. It now refuses anything that is
not a whole number from 1 to 2147483647 with a 400 whose `code` is
`invalid_max_access_count`. A client that sent `0` for "no limit" must leave
the field out (or send `null`). Links already stored with such a value keep
working without a limit.

### Cloudflare: the network limits apply to what a Worker fetches

**What changes.** The five settings of the `wafer-run/network` block mean the
same on a Worker as on a native server. They apply to every request a block
sends out: to a payment, mail or sign-in provider, to Turnstile, or to
whatever a block of the site's own calls.

| Setting | What it limits | Default |
|---|---|---|
| `WAFER_RUN__NETWORK__MAX_RESPONSE_BYTES` | the size of a response body | 52428800 (50 MiB) |
| `WAFER_RUN__NETWORK__CONNECT_TIMEOUT_SECS` | the time to connect | 10 |
| `WAFER_RUN__NETWORK__READ_TIMEOUT_SECS` | each wait for data from the upstream | 30 |
| `WAFER_RUN__NETWORK__REQUEST_TIMEOUT_SECS` | a buffered request in total, its redirects included | 30 |
| `WAFER_RUN__NETWORK__STREAM_TIMEOUT_SECS` | a streamed request in total | none |

A site that sets none of them has the defaults now. A request that reaches a
limit ends with an error that names it, and its connection is closed. Workers
do not report when a connection is made, so a response has the connect and the
read time together to begin.

**Why.** An upstream that answers slowly, or without end, costs the site no
more than the request that called it.

**Who has to act.** A site on Cloudflare that relies on longer or larger
answers than the defaults allow: a buffered request that takes more than 30 s,
a stream that sends nothing for more than 30 s, or a body of more than 50 MiB.
Each of these ends with an error now.

**What to do.** Set the limit such a request needs, as a stored variable
(`POST /b/admin/api/settings`) or in the request config the site's Worker
passes to `impresspress_cloudflare::run_with_config`. A Worker var that is not
passed on there is not read. Every value is a whole number from 1 up. A
buffered request whose answer takes longer than 40 s to begin needs
`WAFER_RUN__NETWORK__READ_TIMEOUT_SECS` raised as well as
`WAFER_RUN__NETWORK__REQUEST_TIMEOUT_SECS`.

### Browser: a request that fails is answered, and the site goes on

**What changes.** A site that runs in the browser answers a request it cannot
read with a 400, for example the upload of a folder, or of a file that was
deleted after it was picked. A request whose response it cannot build gets a
500. Both answers are one line of plain text, and the browser's console has the
cause. Every other request is served as before, in every open tab: the page
"The app's runtime stopped" is left for a site that can answer nothing any
more.

To a block that lists stored files with a cursor the store never handed out,
the browser's storage answers `InvalidArgument`, as the local storage of a
native server does.

**Who has to act.** Nobody.

### Cloudflare: `/health` says whether D1 failed the last attempt (`backend`); wafer-run #483

**What was wrong.** Since a retry checks D1 before it rebuilds (the entry
below), a check that fails builds nothing, and the runtime the isolate has
keeps reporting the state of the build that made it. When D1 failed part-way
through that build (the variables read answered, then a block's `Init`
failed), the runtime was published `degraded`, listing that block, and stayed
so for the whole outage. That is also the body of a block whose own `Init`
keeps failing while D1 answers, a fault of the version. A deploy gate could
not tell the two apart, and wafer.run's (`health_gate_verdict`) rolled a good
version back during an outage. Before the check, the failed rebuild marked the
runtime `stale`, which the gate read as an outage.

**What changes.** On Cloudflare, a non-`ok` body carries `backend`: what the
isolate's last settled attempt (a build, a retry, or a heal) found of D1.

```json
{"status":"degraded","since":"2026-11-05T10:00:00.000Z","retry_in":4,"retries":3,
 "backend":{"status":"failing","since":"2026-11-05T10:00:00.300Z","checked":"2026-11-05T10:00:04.500Z"},
 "unavailable":[{"block":"wafer-run/auth","class":"retrying","retry_in":4,"since":"2026-11-05T10:00:00.000Z","runtimes":1}]}
```

- `backend.status` is `failing` when D1 itself could not answer the
  attempt: an outage, an overload, a reset, or a daily limit. That covers:
  - the check, the one read of the variables table every attempt starts
    with;
  - a read after the check (the settings, the grants);
  - a block whose `Init` calls met D1 failing, or whose config read did.

  The type decides, not the error text. wafer-run #483 records what each
  block `Init` attempt's own database calls saw, where the database handler
  answers them (D1's typed error), and classes the attempt by it:
  `database.unavailable`. That holds whatever error the block then
  returned: a wrapped one, or a hang that the init budget cut off with a
  call still waiting on D1. The config source classes its read from the
  read's own error.
- It is `ok` when the check answered and none of those failed that way. A
  block still failing its `Init` then failed on its own. A check that
  failed but reached D1 is `ok` too, and ends a `failing` run: D1 answered.
  That covers:
  - a statement that D1 ran and that failed, such as a missing table or
    column (the status says `failed`);
  - a busy or locked database, which is contention, not an outage. It is
    now `DatabaseError::Contended`, as on every backend (wafer-run #483),
    classed `database.contended`: still a 503, and still retried, but a
    block that fails on contention is the version's own state.
- These do not change `backend`:
  - a check refused before it was sent (the invocation's call budget, or
    the platform's per-invocation limit): D1 was not reached;
  - a config stamp in KV that cannot be read;
  - a missing binding.

  `backend` is about D1 only.
- One attempt records once, when it settles. A `/health` read while a
  rebuild runs shows the last settled attempt, never a check that answered
  before the `Init` calls it gates.
- `since` is when the current run with that outcome began: for `failing`,
  the first failed attempt. `checked` is when the last attempt settled. It
  is never before `since`, and an attempt older than `checked` changes
  nothing. The next attempt runs when the window ends (`retry_in`).
- Only the request that owns the isolate's build slot updates `backend`. A
  runtime published while it is `failing` is published degraded, whatever
  its blocks say, so whenever it is `failing`, a retry window is armed to
  check D1 again.
- A failing backend makes the status at least `degraded`. There is no new
  status value and no new HTTP status: every non-`ok` status was already a
  503 with `Retry-After`. `failed` and `stale` still outrank `degraded`.
- An `ok` body is still exactly `{"status":"ok"}`.
- Native and the browser report no `backend`.

**Limits.**

- Config reads are not attributed to the attempt: the config source reads
  D1 directly, not through the database handler. A block's config load
  before its `Init` is classed by the read's own error. A block that reads
  config inside its `Init` and wraps the error reads as failing on its own.
  On Cloudflare that read is the variables snapshot, which fails only after
  the check has, and the check failing already makes `backend` `failing`.
- The attempt record says what an attempt's D1 calls saw, not what made it
  fail. A D1 failure the block handled earlier in the attempt (a call it
  retried, a read it fell back from) still makes a later, unrelated failure
  of that attempt read `failing`.
- Only a transient failure is classed by the record. A block that turns a D1
  outage into a permanent error stays `failed`, and the deploy gate's rule 1
  reads that as a fault, as before this release.
- A block's `Init` that waits on another request's attempt at a block it
  depends on, already in flight, does not get that attempt's D1
  observations.
- A D1 call still in flight when a block's init budget runs out reads as
  `failing`, a healthy but slow call included: at the deadline a hang and an
  over-budget call cannot be told apart.
- A block that cancels its own hung D1 call before the init budget fires
  leaves no class, and reads as failing on its own.
- A D1 call started inside a nested block's `Init` still counts for the
  outer block's attempt after the nested one settles.
- A block whose own `Init` query makes D1 reset (plan I2g) gets D1's outage
  back, so it reads as `failing`, the same as an outage. One answer cannot
  tell these apart. Over minutes they differ: the block's `runtimes` keeps
  growing while the check keeps answering, and after 8 runtimes the Worker
  logs it at `error`.
- `backend` is per isolate, like `retries`. A `/health` request that
  arrives after the window has ended runs the attempt itself, so it reports
  that attempt.

**Reading it (a deploy gate).** For a 503 JSON body with `backend`:

1. `status` `failed` means a fault: rollback, whatever `backend` says.
2. Otherwise, `backend.status` `failing` means an outage: keep the version.
3. Otherwise `backend.status` is `ok`:
   - `degraded` with blocks listed is the version's own fault (rollback).
     D1 answered the check and every read, and no listed block's `Init`
     calls met D1 failing. A block failing on contention
     (`database.contended`) counts here: D1 is up.
   - `stale` is an outage, as before this release: a rebuild failed on
     something other than D1, or a new isolate serves the deploy's plan.
   - `degraded` with no block listed is an outage, as before: a config read
     failed after the runtime was published, and no attempt has looked yet.
4. With no `backend` (native, or an older version), use the rules from
   before this release.

Judge the answer you get after the retry window has ended. The site's gate
already asks once more after `Retry-After`.

**Who has to act.** Nothing breaks: the field is new and the statuses are
unchanged. A consumer that compares a non-`ok` body exactly gains the key.
wafer.run's `health_gate_verdict` should read `.runtime.backend.status` as
the rules above say. The wafer-run pin moves to #483's merge, which changes
`InitError::Transient`, `BlockInitState::Retrying` (now `{ failure:
TransientFailure, retry_in }`), `ConfigError::Transient` and the validation
report's `UnavailableBlock` (both gain `detail_code`), and adds
`DatabaseError::Contended` (see wafer-run's CHANGELOG). D1's errors now
carry the detail code `database.unavailable` or `database.contended`, and a
503 from a D1 failure shows it to clients as its body's `code`. An
embedder's code that matches `DatabaseError` exhaustively adds `Contended`.

The 503 a dispatch to a not-yet-initialized block answers (its body
`{"error":"Unavailable","message":"block `…` is temporarily unavailable
(ref: …)"}`) now also carries the class of that block's last failure as
`"code": "database.unavailable"` when that block's last `Init` met D1 down:
the one class true of this request too. It is the class only, never the
cause. A client that compares that body exactly gains the key.

### A cold build reads each block's declaration once and copies none; wafer-run #478, #479, #482

**What changes.** The wafer-run pin moves from `54683c50` to the merge of
wafer-run#482, which carries #478 and #479.

- A runtime reads each block's declaration (`BlockInfo`) once, when the block
  is registered, and every later pass uses that copy (#478). Before, it
  rebuilt every declaration about ten times per build: `impresspress/products`'
  is 605 KB of JSON. impresspress's own build now reads its prepared plan's
  block inventory, and the router's routes, from those registrations too;
  before, importing the plan and creating its exporter each constructed every
  block again, on every Cloudflare cold build. A cold prepared build of the
  Worker's block set, built and booted natively in release: 129 ms → 18 ms.
  The same build as a Worker with every block, on local workerd (Miniflare),
  cold isolate's first request: 245–263 ms → 86–88 ms (medians).
- No declaration is copied any more (#482). The runtime lends the registered
  declarations as `Arc`s, and the router, the request log, the enablement
  gate and the discovery documents read them as they are. The discovery
  documents (`/openapi.json`, the agent card, `/b/webmcp/manifest.json`)
  used to copy every enabled block's declaration on each request to drop
  the ones they do not publish; they now tell the generators which
  endpoints are unpublished. The documents are unchanged.
- A name is a block or an alias, never both, and both are fixed once the
  runtime is sealed (#479). impresspress registers every block and alias
  before it seals, so a deployment sees no difference.

**Embedder API, breaking (Rust).**

- `ImpresspressBuilder::prepared_plan_exporter`, `prepared_runtime_structure`,
  `prepare_runtime_plan` and `prepare_runtime_plan_with_config_generation` are
  gone: an exporter needs the registered blocks. Call
  `ImpresspressBuilder::build_with_plan_exporter()`, which builds the runtime
  and answers it with its exporter (error: `PreparedBuildError` —
  `InvalidInput` for what this builder would put in a plan, refused before
  the runtime is handed back, so before anything migrates or seeds; `Build`
  for a runtime that did not build).
- `apply_prepared_plan` answers an `AppliedPlanBuilder`, which builds only
  through its `build()`. That compares the application blocks it registered
  with the plan's and refuses a mismatch with
  `PreparedBuildError::Plan(PreparedPlanError::StructureMismatch(_))`, before
  the plan's block settings reach the builder's shared settings handle; a
  poisoned settings handle is `PreparedBuildError::SettingsPoisoned`. Inject
  the services before importing the plan. A runtime that serves requests
  builds without an exporter; only a build that exports a plan (the deploy
  funnel) calls `build_with_plan_exporter()`.
- `Context::registered_blocks()` returns `&[Arc<BlockInfo>]`, and
  `Wafer::block_infos()` returns `Vec<Arc<BlockInfo>>`. A `Context`
  implementation returns the `Arc`s; field access reads through them as
  before.
- `wafer_core::discovery`'s generators take `&[B]` with
  `B: Borrow<BlockInfo>`, and their `effective_auth` returns
  `Option<AuthLevel>` (`None`: the endpoint is not published). Wrap a level as
  `Some(ep.auth)`.
- `routing::routes_config`, `routing::admits_page`, `routing::publish_gate`,
  `routing::route_to_block`, `pipeline::handle_request` and
  `features::is_enabled` are generic over `B: Borrow<BlockInfo>`; an empty
  `&[]` names its element type. `ImpresspressRouterBlock`'s constructors and
  `BodyLimitBlock::new` take `impl Into<Arc<[Arc<BlockInfo>]>>`.
- The application blocks come from one table, `blocks::application_blocks`
  (the zero-arg manifest, then admin, llm and fastembed, constructed with
  `blocks::ApplicationBlockArgs`). `blocks::register_application_blocks`
  registers them and `blocks::all_block_infos` describes them;
  `blocks::register_feature_blocks`, `register_admin` and `register_llm` are
  gone.
- A block or alias an embedder registers after `Wafer::seal()` is refused
  (`RuntimeError::RegisteredAfterSeal`, `AliasError::AfterSeal`) where it
  used to be silently unreachable; impresspress's own hooks, including
  `register_post_build`, run before the seal.

No stored data changes.

### Cloudflare: a request waiting for another's runtime build gives up after 3 s

**What changes.** A cold request that finds another request building the
isolate's runtime waits for it, re-checking on a timer. It re-checked every
25 ms for up to 10 s, and each check cost about a quarter of a millisecond
of CPU on Workers, so a second of waiting spent the Free plan's whole 10 ms
budget; such waiters were a third of the requests Cloudflare killed in the
2026-11-03 outage check. It now re-checks after 25, 50, 100, then every
200 ms (about 4 ms of CPU for the longest wait), and once it has waited 3 s
with the build still running it answers **503 with `Retry-After`**: the time
left until the build slot can be taken over (its owner's 5 or 10 s lease),
and at least the retry window's remaining time.

A build still running after 3 s is usually one whose request Cloudflare
stopped (a prepared cold build takes 0.9–1.5 s), but it can also be a slow
dynamic build (one has been measured at 8.4 s) or one held up by a slow
backend. A request whose wait crosses a stopped owner's lease takes over
the slot and builds.

**Who has to act.** No one. During a cold start, a client may see a 503 +
`Retry-After` where it used to wait up to 10 s (or, on the Free plan, be cut
off by Cloudflare). On a plan with a higher CPU limit, concurrent cold
requests during a dynamic build longer than 3 s now get that 503 at about
3.2 s instead of being served when the build finishes.

### Dev sandbox: every file write states `expected_sha256`

**What was wrong.** `expected_sha256` on `POST /b/dev/api/files/write` and on
each `POST /b/dev/api/files/write-batch` entry was optional, and a missing
key meant `null` ("this file should not exist yet"). A caller that forgot the
hash of a file it meant to replace — an agent replacing the seed's
`site/index.html`, in a live test — was taken to be creating it and got a
`409`. In a batch, the whole batch was refused and had to be resent.

**What changes.** The key is required: the file's current hash to replace
it, `null` to create it. Leaving it out is a `400` whose message names each
file that left it out, with its current hash (send it only if it is the hash
you read) or as not there yet (send `null`); nothing is written. A stale
hash, or `null` over an existing file,
is still a `409` with the current hash. The Tool console pre-fills the key
as `null`.

**Dev sandbox API, breaking.** A write that sends only `{path, content}` to
create a file now gets that `400`; send `"expected_sha256": null`. In
`impresspress-js`, the generated request types make `expected_sha256`
required (`string | null`). No stored data changes.

### Cloudflare: a retry checks D1 before it rebuilds; `/health` says `retries`

**What was wrong.** During a D1 outage each isolate retried its runtime by
rebuilding it once per retry window (1 s doubling to 60 s), and a build costs
about 320 ms of CPU against the Free plan's 10 ms per request. A healthy
isolate builds once; a degraded one built again every window. On the
2026-11-03 outage check that repetition made Cloudflare enforce the 10 ms
limit strictly on those isolates, and it killed about a quarter of all
requests (Error 1102), static files included.

**What changes.** When a window ends, the isolate first reads the variables
table (the read every degraded block failed on) and builds only once it
answers; the build then reads the table through that same read, so a retry
still costs one read of it.

- While D1 stays down nothing is built: the window doubles and the runtime
  the isolate has keeps serving as it was, degraded. It is marked stale when
  the config moved (an admin change elsewhere), or when D1 failed part-way
  through a retry whose check passed (a later read of the attempt, such as
  its block settings or WRAP grants, failed). A retry costs one check of D1
  (a KV config-stamp probe and the failed read), not a build.
- A new isolate during an outage builds once, as before: a prepared one
  publishes degraded and serves the static site. A new isolate on the
  dynamic path (an admin change since the deploy) answers its first request
  503 without building, and its next request serves the deploy's packaged
  plan, stale.
- A runtime whose blocks all started, and whose only problem is a failed
  config read a later request left behind, is healed by the read alone.
- `/health`'s `rebuilds` is renamed **`retries`**: how many windows in a row
  the isolate has armed, by a build or by a failed check, the first
  included. During a database-wide outage each block's `runtimes` and
  `since` stay at the last runtime built, while `retries` counts on.
- The lasting-outage `error` log line now comes from the retry window: once,
  when it has been armed 8 times in a row (about two minutes), naming its
  cause. The per-block line after 8 runtimes still fires for a block whose
  own `Init` keeps failing while D1 answers.
- The `d1_cost` metric line says `build=gate` for an invocation that checked
  D1 and built nothing, and `Server-Timing` says `cache;desc="gated"` for
  the request that made the check.

**Who has to act.** Anything that reads `rebuilds` from `/health` (or from
a body that nests its report, such as wafer-site's `/_health` `runtime`)
reads `retries` instead.

### A degraded block's refusal no longer quotes its cause; wafer-run 54683c50

**What changes.** The wafer-run pin moves from `f9edcf43` to `54683c50`
(wafer-run#477). A request to a block whose `Init` failed — during a D1
outage on Cloudflare, a block the runtime published without — answered 503
(412 for a failure no retry cures) with the block's `Init` error in its JSON
`message`: D1's text, table names, the call budget's numbers. It now answers
``block `<name>` is temporarily unavailable (ref: <id>)`` (503), or
``block `<name>` failed to initialize (ref: <id>)`` (412). Status, error
code and `Retry-After` are unchanged. On Cloudflare a permanent `Init`
failure fails the runtime's build instead, so a Worker answers only the 503;
the 412 is native's, for an `Init` that fails lazily.

- The cause is logged at `warn` (`error` for the 412) on one line with the
  reference: `… dispatch refused: … correlation_id=<id> block=<name>
  error=<cause>`, or `last_failure=<cause>` for a block the runtime refuses
  because its `Init` has not settled. On a Worker that line is in the console
  (`wrangler tail`, Workers Logs) — the Worker installs a `tracing`
  subscriber (below); on native it is in the server's log. Search for the
  `<id>` the client was given. A degraded block's cause is also logged when
  the runtime is built (`publishing without a block whose Init failed
  transiently`).
- On a Worker, every refused request writes that line: one Workers Logs
  event per request, metered on the Free plan, so a client retrying a
  degraded route during an outage spends the allowance at one line per
  request.
- `request_logs.error_message` holds the sanitized text, with the reference.

### `/_deploy/prepare` answers 503 when every failure may clear on a retry

**What changes.** A deploy funnel whose boot failed used to answer 500
whatever the cause. It now answers **503 with `Retry-After`** when every
failure in its report is transient (D1 unreachable, or the invocation's D1
call budget ran out), and 500 when anything needs fixing. Each failed step and
block in the report carries `"transient": true` when it is one; the field is
absent otherwise, so the report's schema version is unchanged.

- `impresspress deploy` says a 503 prepare failed transiently, that nothing
  was promoted, and to run the deploy again. Migrations a prepare completed
  are recorded and not re-run, so a retry under a budget that fits each step
  gets further; a budget too small for one step (under about a dozen calls,
  the build's cold read and the boot spend it before any migration commits)
  fails the same way on every retry. Retries that make no progress mean
  `IMPRESSPRESS_D1_CALLS_PER_INVOCATION` is too low for prepare: raise it, or
  unset it.
- On a fresh database under a small `IMPRESSPRESS_D1_CALLS_PER_INVOCATION`,
  prepare used to answer `500 deploy_init: read block_settings: … no such
  table`: the cold read spent the budget and its table-existence probe was
  refused, and the probe's error was dropped. It now answers
  `503 … call budget exhausted …`. The same holds for the WRAP-grants and
  variables reads.
- Admin's `Init` failed permanently when the budget ran out in a migration
  whose ledger re-read it also refused, or in the shared-variables seed (its
  read of the table, its writes, its seed-hash stamp): each re-wrapped the
  refusal without its call-budget detail code, and `ResourceExhausted`
  without it is permanent. Every one keeps the detail code now, as do the
  config block's `config.get` and `config.get_many` errors.

### Cloudflare: framework warnings and errors reach the Worker console

**What changes.** A Worker installed no `tracing` subscriber, so every
`tracing::warn!`/`error!` from `impresspress-core` and `wafer-run` was
dropped: a runtime published without a block whose `Init` failed during an
outage, and a block whose `Init` keeps failing the same way in every runtime
built for minutes. `init_isolate` now installs
one that writes **warnings and errors** to the console (`wrangler tail`,
Workers Logs), each as `target message key=value …`. `info` and `debug`
framework events stay off: they fire on routine builds and requests, and
each console line is a metered Workers Logs event. A block's own logging is
unchanged and keeps its `IMPRESSPRESS_CF_LOG_LEVEL`.

### `/health` answers 503 when part of the runtime does not serve

**What was wrong.** `GET /health` always answered 200 `{"status":"ok"}`.
Since a Cloudflare runtime can publish without the blocks whose `Init`
failed during a backend outage, and keep serving config older than the
database's while the backend is down, a 200 from `/health` said nothing
about either.

**What changes.** `/health` reports the runtime it is served from: each
block's `Init` state and, on Cloudflare, the isolate's retry window. It
reads no database. It answers:

- 200 `{"status":"ok"}` when every block serves;
- 503 `degraded` when a block does not serve (its `Init` is retrying), or
  the runtime's stored-config read failed after it was published;
- 503 `stale` when the runtime serves config older than the database's.
  That happens only during an outage: a rebuild failed and the runtime it
  was replacing serves on, or, after an admin change since the deploy, a
  new isolate serves the deploy's packaged plan because it cannot build
  from the database. Without an outage, an admin change after a deploy
  leads to a fresh build and `ok`;
- 503 `failed` when a block's `Init` failed for good, or the last rebuild
  did.

`failed` outranks `stale`, which outranks `degraded`. A 503 carries
`Retry-After` and `Cache-Control: no-store`, and its body gives `since`,
`retry_in`, `retries` (Cloudflare; named `rebuilds` until the entry above)
and `unavailable`, the blocks that do not serve, each with its state
(`retrying`, `failed`, `initializing`, `not_initialized`). A block that has
been retrying on the same failure across rebuilds has `since` and
`runtimes`, so one whose own `Init` keeps resetting D1 shows as the lasting
failure it is; after 8 runtimes in a row it is also logged at `error`. These
runs are counted per isolate. The body never carries the failure's text.

A block that hides its database errors at `Init` still shows as serving;
only a failing `Init` is reported.

**What to do.** A monitor that treats any non-200 from `/health` as down now
also sees an outage-degraded runtime. `/health` is the default
`deploy_smoke_paths` entry, so a Cloudflare deploy made while D1 is failing
stops at the smoke, before promotion, with the live version untouched.

### The SQL dialect is `IMPRESSPRESS_DB_TYPE`, set by the runtime; a stored `WAFER_RUN_SHARED__DATABASE__BACKEND` row is no longer read

**What changes.** The dialect every block migrates in (and the admin
Database page reports) was the shared config key
`WAFER_RUN_SHARED__DATABASE__BACKEND`. Native set it from
`IMPRESSPRESS_DB_TYPE`; Cloudflare and the browser read it from the
`variables` table and fell back to `sqlite`. It is now the infrastructure key
`IMPRESSPRESS_DB_TYPE` on every target, published by the runtime from the
database it was built with (`ImpresspressBuilder::database(svc, backend)`):
D1 and sql.js are `sqlite`, native is what `IMPRESSPRESS_DB_TYPE` names.

- A `WAFER_RUN_SHARED__DATABASE__BACKEND` row is no longer read. Nothing
  needs to be done with one; it is an inert, undeclared row (a seed bundle may
  still carry it). The admin write path refuses `IMPRESSPRESS_DB_TYPE`, and a
  consumer's request config cannot carry it — or any other runtime-owned key
  (`IMPRESSPRESS_*` without `__`, or `__…__`).
- Native: `IMPRESSPRESS_DB_TYPE` accepts exactly `sqlite` (the default when
  unset) or `postgres`; any other value, a differently cased one included,
  fails the start naming the variable. One place used to read every other
  value as SQLite (the migration lock).
- **For embedders:** `ImpresspressBuilder::database` takes the dialect as a
  second argument, and is called **once, before** `RuntimeConfig::install`,
  which now returns a `Result` and refuses a builder without a database;
  `build()` refuses a database whose dialect is not the one `install`
  published (given or swapped afterwards). `RuntimeConfig::republish` returns
  a `Result` and refuses `IMPRESSPRESS_DB_TYPE`. A runtime without a dialect
  fails every migrating `Init` permanently.
- **API removed or changed:** `impresspress_core::db_backend`
  (`migration_helper::db_backend`) is now synchronous (no `.await`);
  `migration_helper::DATABASE_BACKEND_KEY` and `backend_named` are gone,
  replaced by `DATABASE_TYPE_KEY`, the strict `parse_backend` and
  `backend_name`. `impresspress_native::make_database_service` takes a
  `Backend`, and `InfraConfig::from_env` returns a `Result`.
- **Operators:** a `WAFER_RUN_SHARED__DATABASE__BACKEND` row someone saved by
  hand on an existing deployment is harmless — nothing reads it — and can be
  deleted on the admin Variables page if wanted.

**Why.** The dialect chooses which `.sql` files create the `variables` table,
so it cannot be table config; and admin's `Init` reading it from that table
made every failed `variables` read look like a transient admin failure,
hiding a real fault (D1 outage plan, IP-B0).

### Seeds and the bootstrap admin run on deploys and boots, not on every cold isolate; a failed seed fails the deploy

**What changes.** Four `Init` steps that depend on config now run only on a
**provisioning build**: every native start, every browser build, and
Cloudflare's deploy funnel (`/_deploy/prepare`, `/_deploy/init`). They also
run when the block's own migrations ran at that `Init`. On Cloudflare's
request path that happens only for a block with no recorded migration state:
a database the deploy funnel never prepared, or one whose `block_settings`
row was lost. The steps are:

- admin's shared-variable seed (`WAFER_RUN_SHARED__*` rows);
- the bootstrap admin (below);
- vector's move of legacy upper-case index names;
- email's warning that `IMPRESSPRESS__EMAIL__ALLOWED_RECIPIENT_PATTERNS` is
  unset.

Until now Cloudflare ran each of them on every cold isolate. The bootstrap's
check alone was one `SELECT COUNT(*)` over `wafer_run__auth__users` per
isolate: on one deployment about 10,200 calls a day, reading every account
each time.

**A failed shared-variable seed now fails the deploy.** The seed tries every
key. If any read or write fails, admin's `Init` fails and names the keys, and
the seed is left unrecorded so the next provisioning build runs it again:

- on Cloudflare, `/_deploy/prepare` reports the failure and the version is
  not promoted;
- a native server refuses to start;
- a browser build stops: `initialize()` fails with the error, at the same
  stage as a migration file that fails on the data (`start`), and the
  boot shell shows the cause. Any failed admin `Init` now stops a browser
  boot; before, the runtime booted on with the admin block failed for its
  lifetime.

Before, the failure was only logged, and the deploy promoted a version with
the row missing. The next Cloudflare cold isolate retried it, which is gone
now. A row the database refuses on every attempt therefore fails every
deploy until it is repaired.

**The bootstrap admin.** Auth's `Init` runs the bootstrap on a provisioning
build, after its own migrations ran, and on **any** build while a credential
that can create the first admin is configured: an email and a password
(`WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_EMAIL` and `..._PASSWORD`), or a
token (`..._TOKEN`). It asks whether an account exists with a one-row read
instead of a `COUNT(*)`. Once one does, the bootstrap does nothing, as
before.

- **No such credential configured** (an email left set after the bootstrap
  included): a Cloudflare cold isolate reads nothing from `users` or
  `bootstrap_tokens`. An email alone before the first account is still
  refused by name, at the deploy.
- **A credential still configured after the first account:** each cold
  isolate reads one `users` row (plus, on a cold isolate, the table's column
  introspection) and does nothing else. Clear it once the admin exists
  (below).
- **A token configured and no account yet:** each cold isolate also sends the
  token row's `INSERT … ON CONFLICT DO NOTHING`, until someone redeems the
  token. `bootstrap_tokens` does not change the config version, so this
  rebuilds no other isolate.

**Where a credential counts from.** Wherever the config read finds it:

- **a row in the variables table**, as the admin settings write one. This
  counts on every target;
- on Cloudflare, **a forwarding consumer's request config.** The Worker
  captures no bootstrap key of its own: a bootstrap key bound as a Worker
  secret is invisible to it. A consumer Worker that reads its secret with
  `Env::secret` and passes it in `request_config` puts the key on the
  request's config, and the next cold isolate's auth `Init` reads it. That
  is how a credential set after the first deploy still bootstraps there.

A native server or browser picks a key up at its next start, as before.

**Clearing a spent credential** means removing it where it lives:

- a stored row: clear it in the admin **Settings**. The password is
  clearable once an account exists, and the token once it is redeemed;
- a forwarded key: `wrangler secret delete` **on the consumer**, and stop
  forwarding it.

While it stays configured, every Cloudflare cold isolate pays the read
above.

**What to do.**
- Nothing, if your deploys succeed.
- If a deploy now fails naming `seed the shared variables`, the message names
  the keys whose write failed and the database's error. Fix the cause (often
  a transient D1 error; deploy again), or repair the row.
- Clear bootstrap credentials once the first admin exists.

### Cloudflare: the D1 budget counts calls; wafer-run f9edcf43

**What changes.** The wafer-run pin moves from `96860baa` to `f9edcf43`, and
the Worker's D1 budget is counted the way D1 limits it: in **calls**, a
`db.batch()` counting once (D1's limits page; measured on a Free account,
2,998 statements in 1,000 calls).

- A `create_many` or `batch` of any size, and every migration file with its
  ledger row, is one call. Nothing is admitted ahead of a call any more: a
  call is refused only when the invocation has no call left. A large batch is
  bounded by D1's own limits instead — 30 s for the batch, and each
  statement's size and parameter limits.
- The Worker var is renamed `IMPRESSPRESS_D1_QUERIES_PER_INVOCATION` →
  **`IMPRESSPRESS_D1_CALLS_PER_INVOCATION`**, and the `impresspress.toml` key
  `[cloudflare].d1_queries_per_invocation` → **`d1_calls_per_invocation`**.
  The default stays 1000.
- `[cloudflare]`, `[cloudflare.d1]` and `[cloudflare.r2]` now refuse a key
  they do not declare, by name, so a stale `d1_queries_per_invocation` fails
  the build instead of deploying under the default.
- The refusal's detail code is renamed `database.statement_budget_exhausted`
  → **`database.call_budget_exhausted`** (still a 429, still "do not retry
  as it stands"), and `database.statement_budget_exceeds_limit` (the 400) is
  gone: no single call can exceed a fresh invocation's limit.
- D1's own refusal of the limit ("Too many API requests by single Worker
  invocation", which KV and R2 operations may share) is now that same 429 /
  `call_budget_exhausted`, and a transient failure for a block's `Init`,
  where it was an internal error (500).
- The `d1_cost` line gains `calls=`:
  `metric=d1_cost build=prepared calls=5 statements=7 rows_read=44 rows_written=1 unmetered=0`.
  Rows stay per statement. `unmetered` now counts only failed statements and
  the admin SQL explorer's queries: the admin **Database** page's table list,
  row counts and column info read through typed catalog operations that D1
  meters.
- The admin Database page shows each column's declared type, `NOT NULL` and
  default as the catalog declares them, marks every column of a composite
  primary key (it marked only the first), and opens tables whose names are
  not plain identifiers (`Foo`, `a-b`).
- **`@impresspress/sdk` 2.0.0** (breaking): `isStatementBudgetError` →
  `isCallBudgetError`, `STATEMENT_BUDGET_DETAIL_CODES` →
  `CALL_BUDGET_DETAIL_CODE` (one string).

A fresh Worker database's migrations make 172 calls (534 statements), and the
whole `/_deploy/prepare` 220 calls (591 statements), measured at this
release. The tests hold the migrations to half the default limit
(`tests/migration_history.rs`) and the whole prepare to the limit
(`tests/d1_read_cost.rs`).

**What to do.**
- Rename `d1_queries_per_invocation` in your `impresspress.toml`, if you set
  it, to `d1_calls_per_invocation`; the build refuses the old key.
- Rename `IMPRESSPRESS_D1_QUERIES_PER_INVOCATION` in any
  `wrangler_overrides_path` file to `IMPRESSPRESS_D1_CALLS_PER_INVOCATION`.
  Nothing can refuse a stale var there: the Worker ignores it and runs at
  the default, 1000.
- Below about 220 calls a fresh database cannot provision; leave the limit at
  its default unless the Worker's `limits.subrequests` is lower.
- A client keying on the old detail code, or on the impresspress-js exports,
  moves to the new names.

### Cloudflare: each invocation can log the D1 rows it read and wrote

**What changes.** The Worker now adds up, per invocation, the rows D1 reports
each query read and wrote (`meta.rows_read` and `meta.rows_written`, the
figures D1 bills by). When the invocation's D1 work is over, it logs one
line if it built a runtime, or if it read more rows than
`IMPRESSPRESS_D1_ROWS_LOG_THRESHOLD` (default 1000):

```
metric=d1_cost build=prepared statements=7 rows_read=44 rows_written=1 unmetered=0
```

- `build` is `prepared`, `dynamic` or `none`;
- `statements` counts every D1 query the invocation sent, the
  post-response work included (the request's audit row, deferred tasks,
  a streamed body's final writes);
- `unmetered` counts the queries whose rows D1 did not report: a failed
  query, and every query the admin **Database** pages send — the SQL
  explorer's, and also the table list, each table's row count and a
  table's column info — which D1 answers without row counts. A line whose
  `unmetered` is not 0 reports a floor.

Read the lines with `wrangler tail <worker> --format json` and filter on
`d1_cost`.

**What the line cannot tell you.** It does not separate schema
introspection (`pragma_table_info`) from other reads, and an invocation that
built no runtime and read no more than the threshold logs nothing, so small
warm reads — first-touch introspection among them — never appear at the
default threshold. To measure those, also run D1's
`d1AnalyticsAdaptiveGroups` query filtered to `pragma_table_info`, and a
test deploy with `IMPRESSPRESS_D1_ROWS_LOG_THRESHOLD=0`.

**Also changes.** Every D1 read except the admin Database pages' now goes
through D1's `all()`, the call whose answer carries the row counts, instead
of `raw()` or `first()`. The rows a read returns are the same.

**What to do.** Nothing. To log more invocations, set
`IMPRESSPRESS_D1_ROWS_LOG_THRESHOLD` as a Worker var (`0` logs every
invocation that read a row). A value that is not a whole number is logged
as a warning on every invocation (`metric=d1_rows_log_threshold_invalid`),
and the default applies.

### Cloudflare budget: counted statement by statement

Superseded by "Cloudflare: the D1 budget counts calls; wafer-run f9edcf43"
above, which counts the budget in calls; the figures below are history.

**What changes.** The fresh-install budget is now counted as the Worker's D1
adapter admits statements against `IMPRESSPRESS_D1_QUERIES_PER_INVOCATION`:
every statement, each statement of a batch included, and the executor's
introspection of each table it touches. (D1 itself counts a batch as one
call, so this over-counts what D1 limits.) The figures in the entries below
came from an older count: each migration statement, plus one per other
database call, without the introspection those calls send. Counted in adapter
statements, a fresh Worker database sends 534 for its migrations (362 in the
files, 69 ledger rows, 103 of the runner's own), and the whole
`/_deploy/prepare` 585 with every block a Worker can compile: within the
default 1000, but no longer within half of it.

The half-budget line was the ledger plan's headroom, and its decision
(U-IP5-2) was that crossing it schedules batch accounting rather than a higher
line. It had in fact been crossed already, so batch accounting is the next
change (PR267-review M1): the adapter will count a batch as the one call D1
counts, and the budget re-derives in D1 calls (172 for the migrations and
214 for the whole prepare, measured today). Until then the tests hold the migrations
(`tests/migration_history.rs`) and the whole `/_deploy/prepare`
(`tests/d1_read_cost.rs`) to the limit itself, the point at which the adapter
refuses.

**What to do.** If you lowered `[cloudflare].d1_queries_per_invocation`
(`IMPRESSPRESS_D1_QUERIES_PER_INVOCATION`) below about 585, a fresh database's
`/_deploy/prepare` stops at the limit, and always has: the adapter has always
counted in statements. Raise it, or leave it at its default. The figures the
entries below gave (487, "within half") made 500–584 look safe; they were
not. Otherwise nothing.

### Admin: the system roles come from a migration (admin 010)

**What changes.** Admin's new migration `010_default_roles` seeds the two
system roles, `admin` and `user`, which admin's `Init` seeded until now.
`Init` decided by counting the roles table on every boot, and Cloudflare
runs every block's `Init` on every cold isolate, so each cold isolate sent
one `COUNT(*)` over the table: on one deployment about 10,500 calls a day.
The count was also read as 0 when it failed, so a failed read went on to
write. `Init` now reads nothing from the table, on every target.

**What 010 writes,** into an empty table only: `admin` ("Full access to all
resources") and `user` ("Standard user access"), both system roles with no
permissions, under the ids `seed-admin` and `seed-user`. A table holding any
role, system or not, gets nothing, so a database that already has the roles
gets no second set (as before: the guard is the whole table, as `Init`'s
count was).

**Behaviour change: an emptied roles table stays empty.** Until now,
emptying the table made the next boot (on Cloudflare, the next cold isolate)
seed both roles again. Once 010 has run, nothing does. The system roles
cannot be deleted from the IAM page, so only a delete through the SQL
explorer reaches this. With the table empty, the IAM page cannot grant a
role; to recover, create `admin` and `user` again from the IAM page (they
come back as ordinary roles, which can be renamed and deleted). The two
roles are now also written together, in one transaction: `Init` created them
one at a time, and a failure between the two left one role that no later
boot completed, because the table was no longer empty.

**Deploying it.** One file runs, in one transaction with its record, on
every target; on Cloudflare it is one D1 batch of two statements in
`/_deploy/prepare`. A database with roles keeps exactly the rows it had. A
database whose roles table is empty at the upgrade gets the two roles, as
its next boot's `Init` would have seeded them.

**Rollback.** A build from before 010 sees a record it does not know and
refuses it as "migrated by a newer build": a native server does not start, a
Cloudflare deploy through `impresspress deploy` stops, a browser bundle stops
without erasing. `wrangler rollback`, or promoting an older version, serves,
because the request path never plans migrations; that version's `Init`
counts the roles table on every cold isolate again, and seeds the roles
only into an empty table.

**Cloudflare budget.** A fresh Worker database sent 487 statements for its
migrations at this release, by the older count, within half of the default 1000:
two more than the 485 before it (010's statement and its ledger row). Counted
per statement since the D1 cost harness it is 534 (above).

### Legalpages: the default documents come from a migration (legalpages 003)

**What changes.** Legalpages' new migration `003_default_documents`
publishes the default Terms of service and Privacy policy, which the block's
`Init` published until now. `Init` decided by counting the documents table on
every boot, and Cloudflare runs every block's `Init` on every cold isolate,
so each cold isolate read every stored document version, archived ones
included: on one deployment that was 305 rows on about 10,800 cold isolates
a day, 57% of its account's daily D1 reads. `Init` now reads nothing from the
table, on every target.

**What 003 writes,** into an empty table only: both documents published as
version 1 by `system`, with the titles and text `Init` used, under the ids
`seed-terms` and `seed-privacy`. A table holding any document, in any status,
gets nothing, so a database that already has the defaults gets no second set,
and a type an admin deleted while the other remains is not seeded again
(as before).

**Behaviour change: deleting every document is final.** Until now, deleting
every document made the next boot (on Cloudflare, the next cold isolate)
publish both defaults again. Once 003 has run, nothing does. Publish them
from the editor to have them back. This also ends a race: two isolates
that found the table empty together both published, the second publish of
each type taking version 2, which left an archived duplicate of each
default behind the live one.

**Deploying it.** One file runs, in one transaction with its record, on
every target; on Cloudflare it is one D1 batch of two statements in
`/_deploy/prepare`. A database with documents keeps exactly the rows it had.
A database whose table is empty at the upgrade gets the two defaults, as its
next boot's `Init` would have published them.

**Rollback.** A build from before 003 sees a record it does not know and
refuses it as "migrated by a newer build": a native server does not start, a
Cloudflare deploy through `impresspress deploy` stops, a browser bundle stops
without erasing. `wrangler rollback`, or promoting an older version, serves,
because the request path never plans migrations; that version's `Init`
counts the table on every cold isolate again, and publishes the defaults
only into an empty table.

**Cloudflare budget.** A fresh Worker database sent 485 statements for its
migrations at this release, two more than the 483 before it (003's statement
and its ledger row), by the older count, within half of the default 1000. It was
487 since admin 010, and 534 counted per statement since the D1 cost harness
(both above).

### Cloudflare: D1's daily limits and resets are reported as temporary

**What was wrong.** D1 reports a failed query only as text, and impresspress
decides from that text whether the failure is temporary (`Unavailable`) or a
fault (`Internal`). Its list of temporary texts was short. On the Free plan,
once the account passes its daily row read or row write limit, every query
fails with `D1_ERROR: Your account has exceeded D1's free tier daily row read
limit. …` until 00:00 UTC. That text, and D1's reset and unreachable-database
texts from Cloudflare's D1 error list, were not on impresspress's list, and
the list was matched case-sensitively. All of them were reported as faults.

**What changes.** These D1 texts are now classified `Unavailable`:

- the daily row read and row write limits;
- `D1 DB reset because its code was updated`;
- `Internal error while starting up D1 DB storage caused object to be
  reset` and `Internal error in D1 DB storage caused object to be reset`;
- `Replica disconnected from primary`;
- `Cannot resolve D1 DB due to transient issue on remote node`;
- `D1 DB's isolate exceeded its memory limit and was reset` and `D1 DB
  exceeded its CPU time limit and was reset`.

The texts now match in any letter case. A full database (`Exceeded maximum
DB size.`), a full account (`…maximum account storage limit…`) and a result
over D1's 50 MB limit stay faults.

What you see today, when a request's query fails with one of these texts:

- the error is logged as a warning (`database temporarily unavailable`), not
  as an error (`database internal error`);
- where a block passes the error code through, the answer is a 503 instead
  of a 500. Auth does: a signed-in request whose credential check hits one
  answers 503 `Authentication is temporarily unavailable`;
- elsewhere, the shared database-error handling still answers 500. That
  changes in a later release.

How a block's `Init` failure is treated does not change yet. On Cloudflare,
any `Init` failure still fails the runtime build, and the next request builds
again. The classification starts to matter when a later release keeps
serving with a degraded block, which then retries that block's `Init`
instead of failing it for good.

**What to do.** Nothing.

### wafer-run 96860baa: Admin → Database opens on Cloudflare

**What changes.** The wafer-run pin moves from `1272fd63` to `96860baa`
(wafer-run #463 and #470, nothing else). Admin → Database
(`GET /b/admin/api/database/tables` and the SSR page) answered 500 whenever
the database held a table whose name is not a plain identifier (lowercase
letters, digits and `_`): the listing returned it, and the row count then
refused the name before any query ran. Every Cloudflare D1 database holds
one, D1's internal `_cf_KV`, so on Cloudflare the page failed on every
load; natively and in the browser it failed once anything created a table
such as `Foo` or `a-b` outside the migrations. Now:

- a table under any name is listed with its row count, its name quoted as
  the catalog spells it;
- the internal tables of the engine are not listed at all: D1's `_cf_KV`
  and `_cf_METADATA` (which D1 refuses to read) and SQLite's `sqlite_…`
  tables. A table whose name merely resembles the `sqlite_` prefix
  (`sqlite1`, `sqlitex_data`) is listed again; the old filter read `_` as a
  wildcard and hid it.

Opening such a table's schema still takes a plain identifier, as before:
`/b/admin/api/database/tables/{name}/columns` answers 400 and the page says
the name is not a valid table name.

**What to do.** Nothing.

### Cloudflare: the site is served at `/`, as on native

**What changes.** `impresspress build/deploy --target cloudflare` stages the
site directory (`frontend/build/`, else `public/` — the same one the native
flows copy) under the storage folder `wafer-run/web/site`, the folder
`wafer-run/web` serves `/**` from. Before, it staged `public/` under logical
keys `public/…`, which nothing reads, so a Cloudflare deploy answered `/` and
every site path with a 404 while native served the site. `frontend/build/`
was not staged at all. `dist/` and `content/` are still staged under their
own names. The deploy log now names the site directory it staged.

**Who notices.**

- **A consumer with a `public/` (or `frontend/build/`) site:** the site is
  served after the next deploy. `/` itself serves it only with
  `WAFER_RUN_SHARED__HAS_LANDING_PAGE=true` (default `false` on every server
  target; see the README's "Serving your own site").
- **A repo with both `frontend/build/` and `public/`** now serves
  `frontend/build/` on Cloudflare, as native always did, and no longer
  uploads `public/` at all.
- **A consumer that worked around this with `cloudflare.r2.release_assets_dir
  = "public"` + `release_assets_prefix = "wafer-run/web/site"`:** every
  deploy now fails with an `R2 release asset key collision`, because the same
  files are staged twice. Remove both lines; the site is staged there
  without them. A workaround that pointed `release_assets_dir` at a directory
  other than the site directory keeps working as long as no file in it has
  the same path as one in the site.
- **`cloudflare.r2.release_assets_exclude` patterns written for site files**
  must now match `wafer-run/web/site/…` instead of `public/…`; a `public/…`
  pattern matches nothing any more.
- **A consumer block that read the storage folder `public`** (none in this
  repository or its known consumers) no longer finds those keys. Ship that
  directory explicitly: `release_assets_dir = "public"` +
  `release_assets_prefix = "public"`.

### Auth: the retired JWT blocklist table is dropped (auth 018)

**What changes.** Auth's new migration `018_drop_jwt_blocklist` drops
`wafer_run__auth__jwt_blocklist` and its index. Nothing has read or written
the table since "Auth: the JWT blocklist is retired" (below): an access token
authenticates only while its device's session row is live. Its rows name
tokens whose sign-in had already ended, so dropping them un-revokes nothing.

**Deploying it.** One file runs, in one transaction with its record, on
every target; on Cloudflare it is one D1 batch of two statements.
**Nobody is signed out**: no session, refresh-token, API-key or account row
changes. The admin's Database page lists one table fewer.

**A database without the table** was adopted from a wrong record or edited
by hand outside the app (`wrangler d1 execute`, `sqlite3`, the browser's
developer tools on its storage); every database this release upgrades
otherwise holds it. There 018 fails, not as a refusal: nothing of it
applies, it stays unrecorded, and the message names `wafer-run/auth`,
`018_drop_jwt_blocklist` and the database's own error (`no such table:
wafer_run__auth__jwt_blocklist` on SQLite and D1, `table
"wafer_run__auth__jwt_blocklist" does not exist` on PostgreSQL; D1 does not
say which statement failed). A native server refuses to start and a
Cloudflare deploy stops before promotion. In the browser it is the
`start` stage, as for any migration that fails ("Migrations: recorded per
file", below): the app does not start, its page says why, and what is stored is
kept. The remedy is that entry's: restore a backup
taken before the upgrade, or recreate the database.

**Rollback.** A build from before 018 sees a record it does not know and
refuses it as "migrated by a newer build": a native server does not start, a
Cloudflare deploy through `impresspress deploy` stops, a browser bundle stops
without erasing. `wrangler rollback`, or promoting an older version, serves,
because the request path never plans migrations, and no build since the
blocklist was retired reads the table. A build from before that read it on
every authenticated request and fails those requests; downgrading across
migrations is not supported.

**Cloudflare budget.** A fresh Worker database sent 483 statements for its
migrations at this release, two more than the 481 before it (018's statement
and its ledger row), by the older count, within half of the default 1000. It was
485 since legalpages 003, 487 since admin 010, and 534 counted per statement
since the D1 cost harness (all above).

### Native: an env file that cannot be loaded stops the boot; `serve --port` works

**What changes.**

- **A native server refuses to start when its `.env` cannot be loaded.**
  Before, a line it could not parse — typically an unquoted value with a
  space, `SITE_NAME=My Site` — silently ended the load there: every variable
  on and after that line was missing (in the reported run, the bootstrap
  admin was never created) and nothing was logged. Now the boot fails with
  the file and line number, e.g. `refusing to start: the env file cannot be
  loaded: /srv/site/.env:4: env file line cannot be parsed, …`. An unreadable
  `.env` fails the same way. No `.env` at all is still fine.
- **`IMPRESSPRESS_ENV_FILE` must name an existing file** (set but empty
  counts as unset), read relative to the process cwd as documented. A missing one used to print a warning and boot
  without it, and a relative name was also searched for in parent
  directories; now it stops the boot.
- **`impresspress serve --port N` now sets a sealed native server's port**,
  keeping the host of `IMPRESSPRESS_LISTEN` (`0.0.0.0` by default). It used
  to be ignored. For an embedded native app (your own binary) the flag is
  refused: that binary chooses its own address.
- **Embedders:** `impresspress_server::run` takes a fourth argument, the port
  override (`None` keeps `IMPRESSPRESS_LISTEN`), and
  `impresspress_native::load_dotenv` returns a `Result` the caller must not
  boot past.

**What to do.** Quote any `.env` value that contains spaces
(`KEY="two words"`) and check that a configured `IMPRESSPRESS_ENV_FILE`
exists, then restart.

### A bootstrap admin token survives a restart

**What was wrong.** With `WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_TOKEN` set
and no account yet, only the first runtime build started. Auth's `Init`
runs on every build (each native start, each Cloudflare isolate and
prepared plan, each browser rebuild), and each one inserted the token's
`bootstrap_tokens` row again. Its `token_hash` is UNIQUE, so every later
`Init` failed: a native restart refused to start, a Cloudflare deploy's
`/_deploy/verify` answered 5xx and the deploy was not promoted, and a
browser rebuild left auth failed. This lasted until someone redeemed the
token.

**What changes.** The first build that sees the token installs its row, and
every later build finds that row and leaves it as it is. The install is one
`INSERT … ON CONFLICT (token_hash) DO NOTHING`, so two isolates or processes
installing it at once leave one row, and neither fails.

- **The token's 24 hours run from that first install.** A rebuild does not
  restart them.
- **A token that expired unredeemed stays expired.** Configure a different
  token and restart or redeploy. The new token gets its own row. The old
  row stays in the table but can no longer be redeemed.
- **Configuring a different token does not revoke the old one.** If the old
  token has not expired, it stays redeemable until its 24 hours run out,
  even after the new one has created the admin, and it still grants admin as
  a bearer token. Do not rotate a token to shut out someone who has the old
  one; wait for it to expire. Making redemption spend every outstanding token
  is tracked as its own fix.
- **Upgrading needs no action.** A deployment stuck on this, with the token
  set and no account, starts on the new build. Its row is the one the first
  boot wrote, so if that boot was more than 24 hours ago the token has
  expired. Configure a different one.

### wafer-run 1272fd63: strict schema is the only behaviour, on every target

**What changes.** The wafer-run pin moves from `f0ca9c79` to `1272fd63`
(wafer-run #462). The database layer trusts the migrated schema on a native
server, in the browser (the demo, a dev sandbox) and on Cloudflare alike,
and there is no switch any more:

- **A write naming a column no migration declared fails**, and adds
  nothing. The backend answers `no such column` (or `table … has no column
  named …`), which a block reports as an internal database error, a 500.
  Before this release native and browser databases added the column on the
  first write that named it; Cloudflare already refused it.
- **A read, count or delete against a table no migration created fails**
  with the backend's `no such table`, instead of answering empty. One such
  read is on every fresh install: the runner reads admin's
  `block_settings` before admin's migrations have created it, and on that
  failure asks whether the table exists (`schema_table_exists`) before it
  takes the table as absent. So a fresh Worker database sends one statement
  more for its migrations than before, 481 rather than 480.
- **A filter, sort or guard naming a column the table lacks** is refused
  before it is sent, naming the column, on every target. Cloudflare used to
  skip that check, and SQLite then read the unknown name as a string
  literal: a filter matched nothing, a sort did not sort.
- **`WAFER_RUN__DATABASE__STRICT_SCHEMA` and
  `WAFER_RUN__POSTGRES__STRICT_SCHEMA` are gone.** `impresspress build
  --target cloudflare` no longer writes the Worker var. A
  `wrangler_overrides_path` file or a process export that still sets either
  does nothing; remove it. On native and in the browser the admin's
  Variables page listed the key under `wafer-run/database`; a row an admin
  saved for it there is now listed under **Unowned variables** (declared by
  no block) and does nothing. Delete it there with its delete button.
- **A sandbox (guest) block whose table does not declare `updated_at` is
  refused when it is activated.** The host refuses `database.ensure_table`
  for it, an `InvalidArgument` naming the table and the column, whatever
  SDK the block was compiled with, so a block compiled before the SDK check
  of "Schema: every column a write names is declared" (below) is caught
  too. The fix is the same: add
  `.column(Column::datetime("updated_at"))` to its `TableDef` and build the
  block again. A block that creates rows needs `created_at` as well, or its
  first create fails.
- **Cloudflare's audit row reserves 3 D1 statements, not 4**, because no
  write introspects for a lazy column any more: the id policy probe, the
  column list and the insert. So the lowest
  `IMPRESSPRESS_D1_QUERIES_PER_INVOCATION` a deploy may state is now 4. A
  D1 `count`, `sum`, `aggregate`, counted delete or increment on a table
  that nothing else in the isolate has read sends one more statement than
  before, the column list the name check reads; it is cached per isolate.
  Two cases read it twice, because the check re-reads an uncached list
  before it refuses: a checked operation (a filter, sort or guard, or one
  of those just named) against a table that does not exist, whose empty
  list is never cached, and one naming a column the table lacks on a cold
  cache. Both fail anyway; they cost one more statement first.

**Who notices.** Nobody, where every write path is declared: "Schema: every
column a write names is declared" (below) declared every one the test suites
and the strict-mode survey before it found. Code of your own (an application block, a sandbox block) that writes
a column its migrations do not declare now fails that write on native and in
the browser too. Declare the column in a migration; on a database where an
earlier build already created it lazily, see "Adding a column a write may
already have created" in `migration_helper`'s module docs. Cloudflare
behaves as before apart from the checks and counts above.

### Schema: every column a write names is declared (auth 017, dev 005, tickets 002, vector 002)

**What was wrong.** The database layer stamps `created_at` on every typed
insert and `updated_at` on every typed write. Some tables never declared
the columns a write names. Native and browser databases created such a
column on the first write that named it (lazy column-add, which ran
wherever strict schema was off, until the entry above made strict the only
behaviour). Cloudflare ran strict schema, so there the write failed:

- **Password reset, on every Cloudflare deployment.** No migration declared
  `users.reset_token` or `reset_token_expires`. Forgot-password stored
  nothing, sent no mail, and still gave its generic success answer (an
  address must not be told apart by the answer): the visitor saw no
  failure, and only the Worker's error log recorded one.
- **Tickets, on a Cloudflare build that enables `block-tickets`** (the
  `full` preset). Every audit event failed, and so did the "audit
  degraded" flag that is meant to record such a failure. A public
  submission answered 201 with no audit trail and no error anywhere. A note,
  an analysis, a status change's expiry and the maintenance pass's status
  row failed too.
- **Vector, on a Cloudflare build that enables `block-vector`.** Renaming a
  legacy mixed-case index wrote `registry.updated_at`.
- **The dev sandbox** (browser only) and the sandbox's `table` block
  template relied on lazy column-add for `updated_at`.

**What changes.**

- Four new migrations declare the columns: auth 017 (`reset_token`,
  `reset_token_expires`), dev 005 (`updated_at` on `generations`, `builds`
  and `seed_info`), tickets 002 (`updated_at` on `events` and `analyses`,
  `created_at` and `updated_at` on `maintenance`) and vector 002
  (`updated_at` on `registry`). Password reset, the tickets audit trail and
  the vector rename work on Cloudflare from this release on.
- **Tickets: a failed audit write still degrades, and a failure to record
  that now fails.** An audit event that cannot be written still leaves the
  ticket saved and sets the "audit degraded" flag. If the flag itself cannot
  be written, nothing would record the gap, so the request now fails with
  the database error instead of answering success. A maintenance pass that
  cannot write its status row reports `"status"` among its errors and
  answers 503, so a scheduler retries. Neither falls back to creating the
  singleton row any more; tickets' 001 creates it.
- **Sandbox blocks: `db::ensure_table` refuses a table without
  `updated_at`.** The guest SDK refuses it with `InvalidArgument`, naming
  the column, so a block fails when it is activated instead of on its
  first write. The `table` template and the reference page declare
  `created_at` and `updated_at`. A block that is already compiled keeps its
  old SDK until it is compiled again (since the entry above, the host
  refuses it at activation too); then add
  `.column(Column::datetime("updated_at"))` to its `TableDef`.
  `ensure_table` adds a declared column that an existing table lacks.
- The test fixtures run with strict schema (every `TestContext`, and every
  database the browser crate's `test_support::fresh_db` hands out), so a
  tested write naming an undeclared column fails its test. Native and
  browser deployments ran without it until the entry above.

**Two populations, one end state.** On native and in the browser, a
database that exercised these paths already holds lazily created stamp
columns. Examples: every sandbox that built or published, and every
profile with a ticket note or a maintenance pass. A database that did not
exercise them has no such columns. Both have the same record, so each
file is written to leave both the same:

- **SQLite, D1 and the browser:** dev 005, tickets 002 and vector 002
  rebuild their tables. Each creates a `_v2` table with the declared
  columns, copies the rows by column name, drops the old table and renames
  the new one. No foreign key references these tables. This has two effects
  nobody asked for, both silent:
  - Any other column that a write created lazily on those seven tables is
    dropped with its values. A column no migration declares is not schema.
  - `updated_at` on existing rows is set from the row's own data:
    `created_at` for generations, builds, events and analyses;
    `imported_at` for the seed record; the last pass's time for the
    maintenance row; and NULL for registry rows, which have no time of
    their own. This replaces any value a lazy write stamped. The
    maintenance row's `created_at` is NULL.
- **PostgreSQL:** the same columns are added with `ADD COLUMN IF NOT
  EXISTS`, and an `UPDATE` then writes the values listed above. Lazy
  column-add created exactly `<column> TEXT`, nullable with no default, so
  the declared column and the lazily created one are the same column. A
  test pins the type, nullability and default on a lazily created
  database.
- **The vector `model` index is renamed** to
  `idx_impresspress__vector__registry_model` on both dialects. On a vector
  database created before 2026-07-13, 001's name was already taken by the
  registry's earlier table, so that database now has the index too (see
  the ledger entry's "Upgraded but not equal to a fresh install").
- A fresh install runs the rebuilds over empty tables.

**Refused: a native or browser database that ever served a password
reset.** `users` cannot be rebuilt. Six foreign keys reference it with `ON
DELETE CASCADE`, so dropping the table would delete every credential,
session and grant. Auth 017 is therefore a plain `ADD COLUMN`. A database
that served a reset request while strict schema was off already holds both
columns. There 017 fails as one transaction, nothing of it runs, and auth
is refused by name: "its schema drifted: migration `017_reset_token_columns`
adds a column the database already has…". Every other block upgrades.

- **Who:** a native server's SQLite or PostgreSQL database, **including a
  `local-run` development database**, and a browser profile (the demo, a
  dev sandbox) on which anyone requested a password reset.
- **Cloudflare is not affected.** It has run strict schema since
  2026-07-17, so a D1 database created since then never stored a reset. An
  older D1 database that served a reset before then would be refused by
  `/_deploy/prepare`, and the current version keeps serving.
- **What you see:** a native server refuses to start with the message. A
  browser shows the stopped screen with the cause and **Reset local data
  and reload**, which erases only when chosen.
- **Remedy:** recreate the database (in the browser, Reset). To keep the
  data instead, drop the two columns and start again; 017 then adds them
  back empty:
  `ALTER TABLE wafer_run__auth__users DROP COLUMN reset_token;` and
  `ALTER TABLE wafer_run__auth__users DROP COLUMN reset_token_expires;`.
  Any outstanding reset link stops working either way.

**Cloudflare.** The next deploy's prepare runs the four files: two `ADD
COLUMN`s on `users`, and the rebuilds of the tickets and vector tables on
a Worker that compiles those blocks. Dev never runs on a Worker. The
fresh-install budget test now counts only the blocks
`impresspress-cloudflare` can compile, read from its `Cargo.toml`: a fresh
Worker database sent 480 statements at that release, by the older count,
within half of the default 1000 (481 since wafer-run 1272fd63, 483 since auth
018, 485 since legalpages 003 and 487 since admin 010; 534 counted per
statement since the D1 cost harness; all above).

### Cloudflare: workers-rs 0.8.7

**What changes.** The Worker crates build on `worker` 0.8.7 and
`worker-build` 0.8.7, which bring wasm-bindgen 0.2.129, js-sys and web-sys
0.3.106. The CLI pins `worker-build` 0.8.7 and CI's `wasm-bindgen-cli` is
0.2.129. The js-sys fork that keeps the executor alive after a CPU kill (the
entry below) is rebased onto 0.3.106: the published crate plus
wasm-bindgen/wasm-bindgen#5379 at its head `555c2586`, pinned by commit in the
workspace `Cargo.toml`.

- **A second reset path.** worker-build 0.8 compiles in wasm-bindgen's call
  guard: an exception that escapes any call into the wasm, a trap inside a
  poll included, makes the next call re-instantiate the module. Only an
  error the Rust code throws itself (a wrapped JS exception) is exempt; a JS
  exception from an imported function the Rust code does not catch becomes
  a "Critical error" and resets the instance too. It logs
  nothing; worker-build's shim still logs `Reinitializing Wasm application`
  for its own resets. A CPU kill throws nothing, so neither path sees one,
  and the fork stays.
- **The entry module imports `build/index.js`,** and so does the hasher's
  config. worker-build 0.8 still writes `build/worker/shim.mjs`, as an alias
  for configs written against 0.7.
- **`strip` is set by the Worker build.** wasm-bindgen 0.2.129 cannot build a
  `strip = true` profile for worker-build 0.8 (cloudflare/workers-rs#1014):
  the stripped module has lost the section that says it uses reference types.
  Every Worker build the CLI runs, and the `wrangler dev` build hook it
  generates, overrides it with `CARGO_PROFILE_RELEASE_STRIP=debuginfo`, and
  the CLI then removes the function-names section that keeps, so the upload
  stays the size it was (webmcp-demo: 2203.6 KiB gzip on 0.7.5, 2211.8 KiB on
  0.8.7). The release profile check no longer asks for `strip`. A
  `wrangler dev` build keeps the names.
- **Errors.** `worker::Error` is no longer `Send + Sync`, and a JS error that
  is not D1's prints as `"{name} [{code}]: {message}"`. Nothing in this
  workspace matches on either.
- **Tooling.** Node 22 refuses a worker-build 0.8 module (its catch wrappers
  use `try_table`) unless run with `--experimental-wasm-exnref`. Workers and
  `wrangler dev` run it as is.

**Who has to act.**
- **A consumer with its own `worker` dependency** must move it to
  `worker = "0.8"`: worker-build 0.8.7 refuses `worker` 0.7. A consumer that
  depends on `impresspress-cloudflare` by path (site) resolves two
  incompatible `worker` crates until it does, and stops type-checking.
- **The js-sys `[patch]` does not reach another workspace.** A Worker built
  outside this one uses stock js-sys unless it carries the same `[patch]`.
- **The first deploy after this release** builds and deploys a 0.8.7
  password-hasher Worker, and no 0.8.7 hasher has run on Cloudflare before
  it. It was checked locally (`wrangler dev --local`: bootstrap, sign-up and
  sign-in through its Durable Object). Deploy it with the default
  `--password-hasher deploy`, so `/_deploy/verify`'s hasher probe checks the
  new hasher before promotion, and sign in once afterwards.

### Migrations: recorded per file; a release runs only the files it adds

**What changes.**

- What a database has applied is recorded per file, in
  `impresspress__admin__applied_migrations`: the block, the file, the hash of
  its statements, when, whether it ran or was adopted, and for an adopted
  file the record it was adopted from. A release runs only the files that
  table does not record. The table is created by the runner the first time a
  block migrates.
- **Every file runs in one transaction with its record**, on every backend:
  all of it applies, or none of it does, and a file that fails stays
  unrecorded and is run again, whole, next time. On Cloudflare that is one
  D1 `batch()`. Nothing is tolerated: a statement that fails fails its file.
- Adding a migration no longer re-runs a block's earlier ones, so it signs
  nobody out and needs no one-off D1 budget. A migrating run of a block costs
  the pending files' statements, one ledger row per file, and the block's
  own few calls (creating the ledger table if missing, reading the ledger,
  writing the record); the first run of a block from before this release
  also writes one `adopted` row per file its record names, in one
  transaction.
- A settled deployment reads nothing new: a block whose recorded list matches
  the build's returns before touching the database, as before.
- The browser applies every block's pending migrations before it builds its
  runtime (the native server does so for admin's), so any block's refusal
  stops the boot by name.

**Two shipped files change in this release, before any record exists.**
Both had been written for the old runner, which re-ran whole lists and took
a duplicate `ADD COLUMN` as applied; neither can run as one transaction as
shipped. No database records a hash for either yet, so this is the one
moment they can change.

- **Auth 016** loses its leading `ADD COLUMN role`, which recreated the
  column for a re-run and was a duplicate on every database 016 had not run
  on, a fresh one included. It is now the copy into `user_roles` and the
  `DROP COLUMN`. A database that ran the old text has the same result and is
  adopted (below); nothing runs for it.
- **Admin 009** retires `block_settings.blessed_hash` instead of emptying it.
  Databases created before 2026-10-07 have the column and ones created since
  do not, under the same record, so the file must not depend on which it
  meets: on SQLite and D1 it rebuilds the table from the columns every
  database has, copied by name (five statements, one transaction); on
  PostgreSQL it is `DROP COLUMN IF EXISTS`. Every database ends with no
  `blessed_hash` column and every row's other values as they were. A
  database that ran the old text (which added and emptied the column) runs
  the new one too, and the column goes.

**Never edit a shipped migration's statements.** A build whose copy of an
applied file has a different hash refuses, naming the block, the file and
both hashes. Put the change in a new file. Only a file that a supported
database cannot run changes itself, as `migration_helper::earlier_texts` in
`impresspress-core` says. That crate's `migration-content-hashes.txt` records
every shipped file's hash, and a test fails at PR time when one moves. Comment
lines are not hashed, but a database from before this release is matched by the
hash of its files' whole text, so a comment edit needs the history table
regenerated (below) and its diff reviewed.

**Upgrading a database from before this release.** Each block's first
migrating run after the upgrade decides from what the block recorded:

- **Nothing recorded:** a fresh block; every file runs.
- **A list main carried** (every one since 2026-07-13, the exceptions below
  aside): it is looked up in the reviewed history table
  (`impresspress_core::migration_history`, generated from main's git
  history), which names the files that list had applied. Those are recorded
  as `adopted` without running, and the rest run. In practice: every such
  deployment runs admin's 009 (its first text is not counted as applied);
  one last migrated before 2026-10-22 also runs auth's 016; and any block
  further behind runs the files it lacks.
- **Unsupported, refused by name with nothing changed:** any list from
  before 2026-07-13 (tables were `solobase__*`); auth before 2026-09-06
  (its sessions table predates 012); products before 2026-07-21 (001's
  bodies were corrected); dev's 2026-10-03 first text; signal's 2026-09-13
  first text; admin's 2026-10-06 first 007; on PostgreSQL, legalpages' 002
  and products' 015 first texts. The message names the block, the stored
  hash, the state's date and the reason.
- **Unknown, refused by name with nothing changed:** a record main never
  carried — `applying` (left by a run that crashed before 2026-10-07), a
  branch build's list, a corrupt row.
- **Upgraded but not equal to a fresh install.** A database that reached a
  supported list straight from one before its block's horizon carries that
  list's record over a schema the list never fully built. The runner decides
  from the record alone, and these databases share their record with
  databases that are whole, so they are adopted with the gap
  (`migration-history-crossing.txt` records each case):
  - **auth, the one that breaks sign-in:** a browser profile last opened on
    an auth list from before 2026-09-06 and next opened on 2026-10-22's list
    or later (`e73b4cc2`; PostgreSQL `43907ff1`) keeps the sessions table
    keyed on the access token. It is adopted, nothing runs, and no device can
    stay signed in on it.
  - files, messages and legalpages databases created before 2026-07-13
    lack indexes their `001` names (the names were taken by the
    `solobase__` tables then). Queries are slower; nothing fails. Vector
    databases of that age lacked one too, until vector's 002 recreated it
    under a new name.
  - a signal database created on signal's 2026-09-13 first text and next
    migrated on today's list lacks `rooms.id` and `rooms.updated_at`. Writes
    to rooms fail.
  - on PostgreSQL, a products database from before 2026-07-21 keeps
    `disputes.livemode` in an older declaration.
  The remedy is to recreate the database. In the browser these profiles
  start, so the boot shell's **Reset** is not offered: clear the site's data
  in the browser's settings.
- **Drifted:** a file that meets a column a typed write already created (a
  browser profile that wrote with newer code before it migrated, possible
  on native and in the browser until strict schema became the only
  behaviour) is refused as drifted, its file rolled back.

**Remedy for a refusal.** Nothing is ever erased by the runner.

- **Native:** the server refuses to start with the message. Restore a backup
  taken before the upgrade, or recreate the database.
- **Cloudflare:** `/_deploy/prepare` fails, the deploy stops before
  promotion and the current version keeps serving; the message is in the
  deploy report. Remedy as native.
- **Browser:** `initialize()` rejects with an error named
  `MigrationRefused`; the boot shell shows the cause and **Reset local data
  and reload**, which erases only when the person chooses it.

A migration that **fails** rather than being refused — a statement the
database rejects on the data it holds — is the ordinary error it always was:
the file rolls back and runs again next time. In the browser it is the
`start` stage, and the boot shell offers the same as for a refusal; every
block's list now runs before the runtime is built, so this applies to every
block, not only admin.

**Rollback.**

- **Native:** an older binary that records migrations per file refuses to
  start ("migrated by a newer build", naming the files it does not ship). A
  binary from before this release ignores the record and re-runs its own
  list over the schema it finds: its old 016 fails its `DROP COLUMN role`
  on a database that already dropped it, and its old 009 adds
  `blessed_hash` back, so such a rollback fails on auth and is not
  supported.
- **Cloudflare:** `wrangler rollback`, or promoting an older version, serves:
  the request path never plans migrations, it logs `schema drift` and runs
  on the schema it finds. A version from before 2026-10-07 fails its
  `Init` without `blessed_hash` (its upsert names the column). Redeploying an
  older build through `impresspress deploy` runs its prepare: one that
  records per file fails the deploy as "migrated by a newer build" and the
  current version keeps serving; one from before this release re-runs its
  list, as natively.
- **Browser:** an older bundle that records per file refuses and stops
  without erasing; one from before this release re-runs its list, as
  natively.
- **Remedy for "migrated by a newer build":** downgrading across migrations
  is not supported. Run the newer build again, or restore a backup taken
  before the upgrade. Deleting ledger rows is not a remedy: the next newer
  build would run those files again, or refuse the record as having a gap.

**Tracking lost.** A block whose `block_settings` row was lost on its own
recovers: its files are still recorded, nothing runs, and the row is written
again. If both its row and its ledger rows are gone while its schema is
still there, the block looks fresh, its first file meets the existing schema
and is refused as "its tracking was lost", rolled back. Restore
`impresspress__admin__block_settings` and
`impresspress__admin__applied_migrations` from a backup taken before the
loss, or recreate the database.

**Cloudflare budget.** A fresh database's `/_deploy/prepare` sent 454
statements for its migrations at this release, 480 since the
stamped-column migrations, 481 since wafer-run 1272fd63, 483 since auth
018, 485 since legalpages 003 and 487 since admin 010, each by the older count
by a test that kept it within half of the default budget of 1000; counted per
statement since the D1 cost harness it is 534, and the whole prepare 585
(above). Leave `[cloudflare].d1_queries_per_invocation` at its default; 50 is
too low for a
fresh install.

**Older entries this makes false** say so where they stand: the JWT
blocklist entry's whole-list cost, the "a revoked device stays revoked"
entry's "D1 budget of 1000", the 016 entry's "Cloudflare: this deploy needs
a D1 budget of 1000" and its 016 text, the 009 entry (the column is now
dropped, not emptied, and the next deploy re-runs nothing), the native
auto-migration entry's "Recovery" and "Auth caveat", and the browser entry's
"any edit to the auth migration SQL still re-runs the auth set".

### Auth: the JWT blocklist is retired

**What changes.** Logout and revoking the device you are on no longer write
the access token's id (`jti`) to `wafer_run__auth__jwt_blocklist`, and no
request reads it. The blocklist had become a second record of the same end:
both of its writers delete the device's row first, and an access token
authenticates only while its device's row is live (the entry below), so a
signed-out token is refused without it. Signing out, revoking a device and
changing a password end access tokens exactly as before. Access tokens no
longer carry a `jti`; one issued before this release still has one, and it is
ignored. The retention sweep stops pruning the table, and its result (and the
Cloudflare cron's log line) no longer reports `jwt_blocklist_deleted`.

**Cost.** Every request carrying an access token sends D1 one statement fewer:
its device row, plus its account's sign-in version when that is not cached.
With the entry below, which added the device read, the two together add
nothing per request.

**The table stays, unused.** Dropping it is an auth migration, and any change
to the auth migration list re-runs the whole list at the D1 budget of 1000
(see the 016 entry). The drop waits until migrations are recorded per file.
Until then the table keeps whatever rows it had; nothing reads them, they
name tokens rather than hold them, and they stay out of every data export.
*Since "Migrations: recorded per file"* (above), adding an auth migration
runs only that file, so dropping the table no longer costs the whole list.
*Since auth 018* (above), the table is dropped.

**Deploying this release** adds no migration, re-runs nothing and signs
nobody out.

### Auth: revoking a device ends its access token; a password change ends every device and API key

**What changes.**

- **Revoking a device ends its access token at once.** An access token now
  authenticates only while its device, the row on **Account → Sessions**, is
  signed in. Before, revoking a device stopped its refresh token, but the
  access token it already held kept working until it expired: 30 minutes by
  default (`WAFER_RUN__AUTH__ACCESS_TOKEN_LIFETIME_SECS`, at most 24 hours).
  The same holds for every other way a device ends: logout, detected reuse of
  a stolen refresh token, a password change, and expiry.
- **Changing or resetting a password signs out every device and revokes the
  account's API keys.** Before, the devices' refresh tokens were revoked and
  their access tokens retired, but the devices stayed listed as signed in,
  and API keys kept working. A key is checked against its own row and its
  owner's status, not the account's devices or sign-in version, so a key
  minted by whoever held the old password survived a password reset. A key
  revoked this way keeps its row, marked revoked (`revoked_at`) exactly as a
  key revoked by hand is; create new keys after the change. A key-creation
  request that was already under way when the password changed is refused,
  and the key it wrote is revoked, as is one made on a session someone signed
  in with the old password while the change ran: creating a key checks the
  session (its device and its sign-in version) or key that asked for it again
  once the key exists. The change ends the devices, then retires every token
  issued before it, then revokes the keys, which is the order that makes
  that check sufficient. An admin changing a user's
  roles still leaves that user's keys alone.
- **A change or reset that could not sign the devices out or revoke the keys
  answers an error,** not success. A reset gives the link back, so retrying it
  finishes the job. A change is retried by signing in with the new password
  and changing it again.

**Cost.** Every request carrying an access token reads its device row: one
more D1 statement per request, read in the same round trip as the token's
other checks, so it adds no latency. It is not cached, because a revocation
must take effect on the next request. The JWT blocklist's retirement (the entry above)
takes one statement away again.

**Deploying this release** adds no migration and signs nobody out, with one
exception: a device whose row an earlier auth upgrade emptied, and which has
not refreshed since (see the previous entry), is now signed out at its next
request rather than at its next refresh.

### Auth: a revoked device stays revoked, even mid-refresh

**What changes.** A signed-in device is a row in `wafer_run__auth__sessions`,
the list at **Account → Sessions**, and that row is now what keeps the device
signed in.

- **Revoking a device while it refreshes its tokens ends it.** Before, a
  refresh that was in flight when the device was revoked could finish
  afterwards, hand the device a working refresh token and put it back on the
  list. Now a refresh whose device was revoked meanwhile is refused (`401`,
  "Refresh token has been revoked"), and any token it had already minted is
  revoked with the rest of the device's tokens. Logout follows the same rule
  for every device at once.
- **A device that has lost its row is signed out at its next refresh**
  instead of being silently listed again. Rows go when a device is revoked,
  when the user logs out, when reuse of a stolen refresh token is detected,
  and when they expire, all of which end the device anyway. An auth schema
  change no longer removes them (below).
- **A sign-in writes its refresh token and its device row in one write.** If
  either cannot be written, the sign-in fails with a `500` and leaves nothing
  behind. Before, a failed device row was logged and the sign-in succeeded
  with a device missing from the list. On Cloudflare this also takes one D1
  round trip off every sign-in (four, from five).

**An auth schema change no longer empties the device list.** The auth
migrations re-run as a set whenever any of them changes, and migration 012
opened by dropping and recreating `wafer_run__auth__sessions`, so every such
change emptied the list. Until now the list refilled as devices refreshed;
with the row now keeping the device signed in, it would have signed every
device out. The table's layout is now declared by migration 001, and 012 no
longer drops it, so device rows survive, as refresh tokens already do.

**Deploying this release re-runs the auth migrations once,** because 001 and
012 changed. On a deployment already on this layout (every one that applied
012, from September 2026) the re-run changes no data and signs nobody out.

- **One exception:** a device whose row an earlier auth upgrade emptied (016
  is the latest) and that has not refreshed since. Its row was never
  re-created, so it is signed out at its next refresh and signs in again.
- **A database last migrated before 012** (last booted before September
  2026) still has the old `sha256(access_token)`-keyed table, which is no
  longer converted. Every sign-in on it fails with a `500` (before strict
  schema became the only behaviour, SQLite and the browser added the
  missing columns on first write instead, leaving the sessions table with
  no key on `family`). Recreate that database (pre-1.0 upgrades may require
  wiping local data).
- **Cloudflare: this deploy needs a D1 budget of 1000,** for the same reason
  as the 016 upgrade below. Re-running the auth list is 60 statements for
  001–016, more than a budget of 50.
  *Since "Migrations: recorded per file"* (above), a later auth migration runs
  only its own file.

Access tokens already issued still work until they expire, as before; ending
them at revocation is a separate change.

### Auth: only this site's own pages can sign a browser in

**What changes.** The requests that hand out a session — `POST
/b/auth/api/login`, `/b/auth/api/signup`, `/b/auth/api/refresh` and
bootstrap-token redemption (`/b/auth/api/bootstrap`) — refuse a request a
browser reports as coming from another origin, with the same `403` ("This
request couldn't be verified as coming from this site…") a cross-site
mutation already gets. Before this, a page on any other site could post the
attacker's own credentials to the login route from a hidden `<form>` and
sign the visitor's browser into the attacker's account: the cookie check that
guards signed-in requests does not apply to a request that carries no
session yet.

- **"Another origin" includes origins listed in
  `WAFER_RUN_SHARED__CORS_ALLOWED_ORIGINS`.** CORS still lets such a page
  read this site's API responses, but it can no longer sign users in at
  all: the login, signup or refresh is refused outright, so it gets neither
  the session cookie nor the tokens in the response body. A separate front end that signed users in cross-origin
  must now sign them in on this site's own origin. No client in this
  repository did; the storefront widget only reads products.
- **A request with no browser headers at all is unaffected** (no
  `Sec-Fetch-Site`, `Origin` or `Referer`): API clients, `impresspress-js`
  outside a browser, scripts, `curl`. There is no visitor's browser to forge
  such a request from.
- **The OAuth callback is unaffected.** The provider sends the browser back
  with a cross-site navigation by design; the single-use OAuth state is what
  protects it, as before.
- **Login, signup and refresh now require `Content-Type:
  application/json`**, and answer `415` otherwise. Every in-repo client
  (the sign-in pages, `impresspress-js`, the dev sandbox's entry page)
  already sends it. A script that posted JSON without the header needs to
  add it.
- A refused refresh does not spend the refresh token it presented, and a
  refused signup creates no account.

### Auth: a role is a grant row; the upgrade ends every session

**What changes.** An account's role lived in two places: the inline
`wafer_run__auth__users.role` column, written once when the account was
created, and the `impresspress__admin__user_roles` grant rows admin's IAM
manages. Every role check read both, but IAM could change only the rows, so
the first admin — whose `admin` was the inline column — could not be demoted,
and the Users page showed them with no role at all.

Now a role is a `user_roles` row and nothing else:

- Auth migration 016 copies every account's inline role into a grant (unless
  the account already holds it) and drops the column. Every existing admin
  keeps admin, as a grant.
- An account is created holding its first grant, in the same write as the
  account: `user` at signup (password or OAuth), `admin` for the admin
  created at first boot or by redeeming the bootstrap token. A later change
  to anyone's roles, the first admin's included, is an IAM assign or removal.
  The last admin still cannot lose it: an admin cannot remove their own
  `admin`, and the `admin` role cannot be deleted.
- The Users page and the admin users API now list every role an account
  holds, `user` included.
- An access token without a `roles` claim carries no role. Nothing in this
  codebase mints the older single `role` claim, and it is no longer read.

**Upgrading ends every session, once.** Adding 016 changes the auth
migration list, so the deploy or boot that applies it re-runs the whole list,
and its earlier migrations drop the refresh-token and session tables. No
refresh token issued before the upgrade works afterwards, so every user signs
in again once their access token runs out. The access tokens themselves are
not revoked: they are self-contained, and 016 does not bump the
`auth_version` they are checked against. One issued before the upgrade keeps
authenticating, with the roles it was minted with, until it expires: 30
minutes after it was issued by default
(`WAFER_RUN__AUTH__ACCESS_TOKEN_LIFETIME_SECS`, at most 24 hours). Nothing
else is lost.

**Correction: the paragraph above is wrong about the mechanism and the
outcome.**

- **Refresh tokens survive the re-run.** Migration 004 has not dropped
  `wafer_run__auth__tokens` since the 015 release.
- **The re-run emptied the device list.** At this release, migration 012
  still dropped and recreated `wafer_run__auth__sessions`. Issuance re-created
  a device's row at its next refresh, so applying 016 signed nobody out.
- **What happens now.** The release "a revoked device stays revoked, even
  mid-refresh" (above) makes that row what keeps a device signed in. It also
  moves the table's layout into 001, so 012 no longer drops it.
  - Applying 016 with that release or later keeps every device row and signs
    nobody out.
  - A deployment that applied 016 earlier keeps one effect: a device that has
    not refreshed since is signed out at its next refresh after upgrading.

**Cloudflare: this deploy needs a D1 budget of 1000.** `/_deploy/prepare`
applies a block's pending migrations in one Worker invocation, and every D1
statement counts against `[cloudflare].d1_queries_per_invocation`, a refused
duplicate `ADD COLUMN` included. A change to the auth list re-runs all of it,
not only the new file: 64 statements for 001–016, before prepare's own
reads. A site that set the budget to 50 is refused partway through the auth
list (around 010), prepare fails before 016 runs, and the deploy is not
promoted; the live version keeps serving. Deploy this release with the
budget unset (the default, 1000) or set to 1000. A site that wants 50 for
day-to-day traffic can redeploy with it afterwards: that deploy re-runs
nothing, because every migration list's hash then matches. Until migrations
are recorded per file rather than per list, any later change to the auth
list costs the whole list again.
*Since "Migrations: recorded per file"* (above), they are: a later change to
the auth list costs only its new file.

**API change.** `GET /b/admin/api/users` no longer returns `role` on each
user. Read `roles`, which lists every role the account holds — the same list
its session carries. The `@impresspress/sdk` types are regenerated without it.

**Dev data snapshots are version 2.** A `seed/data.json` exported before this
release (version 1) is refused on import: its users rows carry the dropped
column. Export the sandbox again from a build that has applied 016.

*Since "Migrations: recorded per file"* (above), 016 no longer opens with
`ADD COLUMN role`: it is the copy and the `DROP COLUMN`, one transaction. A
database that ran the earlier text is adopted and runs nothing.

**Database support.** 016 needs `ALTER TABLE … DROP COLUMN`: SQLite 3.35 or
later, which the native server, the browser build and Cloudflare D1 all are,
or any supported PostgreSQL.

### Auth: the bootstrap admin email grants nothing at sign-in

**What changes.** `WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_EMAIL` no longer
makes anyone an admin when they sign in. Before, an account with that address
was created as `admin` by password signup and by OAuth signup, and was granted
`admin` again at every password login, token refresh and OAuth sign-in. With
email verification off, whoever registered an unclaimed bootstrap address
first was admin. An IAM removal of that admin was undone at their next
sign-in.

Now every signup creates a `user`, and login, refresh and OAuth sign-in only
read the roles already stored. The first admin comes only from first-boot
provisioning (email + password on an empty users table) or from redeeming the
bootstrap token. Every later admin comes from an admin's IAM assign, and an
IAM removal stays removed.

**Who has to act.** An operator who set the email, and then signed up with it
to become admin, now gets a `user` account. Provision the first admin at first
boot with the email and password together, as every documented setup does, or
redeem a bootstrap token. An existing admin keeps their role: nothing is
removed by this change.

### Auth: the bootstrap email is first-boot only, and a bootstrapped admin can use OAuth

**What changes.**

- **An email-only first boot is refused.** On a first boot (no accounts yet),
  `WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_EMAIL` set without
  `..._BOOTSTRAP_ADMIN_PASSWORD` or `..._BOOTSTRAP_ADMIN_TOKEN` now fails the
  auth block's `Init`, so the server refuses to start and names the missing
  keys. Before, that boot created nobody, and the email was granted admin at its
  first sign-in, which no longer happens (entry above). Once any account
  exists, the bootstrap values are ignored, as before: a later settings edit
  cannot stop a running site from booting.
- **The email may be cleared after provisioning.** After the first boot only
  the dev sandbox reads it: its one-click entry, which falls back to the login
  page when it is empty, and its site export, whose README then names "the
  account you signed in with" instead.
- **A bootstrapped admin's address counts as proven.** The admin created at
  first boot (email + password) or by redeeming a bootstrap token is recorded
  as proven by the bootstrap (`email_verified_by = "bootstrap"`), in the same
  write as the account. So it can later sign in with Google or GitHub when the
  provider asserts that address: the OAuth callback joins the existing admin
  account instead of refusing it as one that never confirmed its address. A
  provider that does not assert the address is still refused.

**Who has to act.**

- **Configure an address you own.** The bootstrap trusts the address the
  operator configured, or the one the token's holder typed. If it is someone
  else's (a typo, say), that address's owner can sign in to the admin account
  through any provider that asserts it. Changing that admin's password does
  not stop this, and an account's address cannot be changed. If your
  bootstrapped admin has an address you do not control, retire it before
  OAuth is on (`WAFER_RUN_SHARED__ENABLE_OAUTH`, off by default; turn it off
  first if it is on):
  1. sign in as the bootstrapped admin with its password;
  2. grant `admin` to an account at an address you control:
     `POST /b/admin/api/iam/user-roles` with
     `{"user_id": "<its id>", "role": "admin"}`;
  3. sign in as that account and delete, or disable, the bootstrapped admin
     on the **Users** page (an admin may delete or disable any account but
     their own);
  4. only then turn OAuth on. A deleted or disabled account is refused at
     every OAuth sign-in, and a deleted one keeps its address, so the
     address's owner cannot sign up with it either.
- **An operator whose first boot set only the email** must also set the
  password, or a bootstrap token.
- **Existing bootstrapped admins** stay unproven: there is no data migration.
  An admin who wants to link a provider proves the address once with a
  verification link or a password reset (see the OAuth adoption entry below).

### Browser: an unreadable database stops with its cause

**What changes.** A browser install whose stored database cannot be read (OPFS
unavailable, or the file's read fails) stops with a visible error at the new
stage `open`, keeps the file, and offers "Try again".

**Who has to act.** Nobody. The runtime and its `sw.js` must come from the same
release, which `impresspress build` guarantees: an older `sw.js` reports the
new error as a failed `initialize()`.

### Cloudflare: `--password-hasher keep`, and verify probes the hasher

**What changes.**
- `impresspress deploy --target cloudflare --password-hasher keep` deploys the
  main Worker only. The password-hasher Worker is neither built nor deployed.
  The deploy reads the hasher's current deployment
  (`wrangler deployments status --json`). It refuses when no hasher is
  deployed, or when the deployment splits traffic across versions. It then
  reads that version's vars (`wrangler versions view --json`) and refuses
  unless they are exactly the ones this release would deploy: a
  `[cloudflare.password_hasher]` change such as `pepper_required = true`
  takes a hasher deploy, and `keep` says so instead of reporting it applied.
  It prints the version it keeps. The default, `--password-hasher deploy`, behaves as
  before: the hasher is built and deployed first.
- In both modes, the final candidate's `/_deploy/verify` now sends the
  deployed hasher one probe: a `verify` request in the candidate's protocol
  version, against a stored hash that names no scheme. A passing hasher
  answers `malformed_hash` in the version it was asked in. That costs no
  argon2 work, and nothing is written. The answer is reported as the
  response's `password_hasher` field, e.g.
  `{"protocol": 1, "answer": "malformed_hash"}`. Any other answer makes
  verify return a 503 that names the reason, and the version is not
  promoted. So `/_deploy/verify` now calls another Worker.
- The `/_deploy/*` response schema (`DEPLOY_RESPONSE_SCHEMA_VERSION`) is now
  2.

**Who has to act.** Use a CLI and a Worker from the same release. A CLI from
before this release refuses a Worker from this one, and the reverse, with an
"unsupported … response schema" error. A deploy from this workspace builds
both, so it needs nothing.

### Cloudflare: a request stopped at its CPU limit no longer stops the isolate's later requests

**What changes.** Every request and every `wait_until` task in the Worker is
polled by one task queue per wasm instance, js-sys's. With js-sys 0.3.99, a
request that Cloudflare stopped in the middle of a poll for exceeding its CPU
limit could leave that queue never polling anything again: every later request
in the isolate then failed at once with error 1101 ("code had hung") at about
0 ms of CPU, until Cloudflare retired the isolate. This build links an interim
fork of js-sys 0.3.99 that carries the upstream fix,
wasm-bindgen/wasm-bindgen#5379 (`[patch.crates-io]` in the workspace
`Cargo.toml`).

Now the stopped request fails on its own. Two costs remain:
- A request in flight in the same isolate whose wake was pending when the stop
  landed waits for the next wake of any task. If none comes first, Cloudflare
  may report it as hung.
- Each stop leaks the stopped request's task, and the part of the wasm shadow
  stack it was using, for the rest of the instance's life.

The fix does not make the Free plan's 10 ms CPU limit fit. When Cloudflare
enforces that limit strictly, cold requests that build a runtime (300–700 ms)
are still stopped.

**Who has to act.** Nobody who deploys from this workspace: the next
`impresspress deploy --target cloudflare` picks it up. The password-hasher
Worker is built from the same `Cargo.lock` and ships in the same deploy. A
Worker built outside this repository's workspace does not inherit the
`[patch]`. It needs the same entry until a wasm-bindgen release includes the
fix.

### Cloudflare: concurrent cold requests share one runtime build; new 503s, and a deploy step

**What changes.** A cold request on Cloudflare that finds another request in
the same isolate building the runtime now waits for that build and serves it,
instead of building a runtime of its own (each one is 13–20 MB of Wasm memory
against the 128 MB isolate limit; enough of them at once killed the isolate).
The wait lasts at most one build lease (10 s). Two cases that used to build or
answer 500 now answer **503 with `Retry-After: 1`**:

- the build the request waited for failed (the build's own request still
  answers the 500; the next cold request retries the build), and
- the request waited once, re-checked, and found another build in progress.

A scheduled (cron) run that lands in either case logs the error and skips
that run's sweep until the next schedule.

`impresspress deploy --target cloudflare` now reads the final candidate's
per-isolate memory from Cloudflare's Workers analytics after the concurrency
smoke and prints it (peak `wasmMemoryBytes` and `memoryUsageBytes` by request
status, against the 128 MB limit). It runs `wrangler auth token --json` for
the credential and polls the analytics for up to about 3 minutes while the
smoke's requests arrive. The step is informational: an unreadable token or
an analytics error prints a note and the deploy continues.

**Who has to act.** Nobody. A client or monitor that treats any 503 from a
cold isolate as an outage should honour `Retry-After`. A deploy run under a
credential with no bearer token (an API-key login) skips the memory report.

### Migrations: an older version still serving no longer re-applies its migrations (admin migration 009)

**What changes.** Admin migration 009 empties `blessed_hash` on every row of
`impresspress__admin__block_settings`, adding the column first on a database
created since it was retired. Nothing in this build reads it. A version built
before the native auto-migration release (2026-10-07) gated each block's
migrations on that column: on Cloudflare, while it kept serving during a
deploy — or for good, after a failed one — its next cold build after the new
version recorded a list re-applied its own whole list for every block it had
blessed. That overwrote the new version's records of what is applied, bumped
the KV config stamp (so the candidate's prepared plan went stale before
promotion) and re-ran old data repairs; had auth's list changed, it would have
signed every user out. It happened once each time the versions diverged, and
on every cold build while the re-apply kept failing part way (as it does when
it runs out of D1 statements). With the column empty, such a version logs
`schema drift` and serves on the schema it finds.

**When it takes effect.** Once a build carrying it has applied admin's list:
on Cloudflare at that deploy's `/_deploy/prepare`, natively at the next boot.
An older version serving before then still re-applies. Adding 009 changes
admin's list, so that deploy or boot re-runs admin's whole list (001-009);
every file in it is re-runnable. Rolling back to an older version with its
migrations applied blesses its rows again; the next deploy of this build
re-runs admin's list, because the older one re-recorded it, and empties them
again. One narrow case is not covered: an older version that receives its
first traffic while the deploy is applying 009 can read the rows from before
009 ran (D1 mid-deploy, or a stale KV copy in another location) and bless a
block other than admin again; nothing then re-runs 009 until admin's list
next changes.
*Since "Migrations: recorded per file"* (above), 009 is a different file:
it drops `blessed_hash` instead of emptying it (a table rebuild on SQLite and
D1), so a version from before 2026-10-07 can no longer write the column at
all — its `Init` fails instead of re-applying. 009 is recorded once applied
and never runs again.

**Who has to act.** Nobody. The guarantee that a still-serving older version
cannot change the schema holds only between versions on the same migration
protocol: keep traffic off an older version during a deploy where you can,
which also closes the case above.

### Branding: the built-in mark is the clay character — no action required

The square mark and favicon are now the clay character impresspress.org
uses, replacing the pixel-art crab: `impresspress-logo.png` (32px),
`impresspress-logo-2x.png` (64px) and `favicon.ico` (16/32/48), all
downscaled from one master by `scripts/brand/make-clay-mark.py`. Brand text
stays text; there is still no raster wordmark (see "the built-in raster
wordmark is gone" below).

**Stored URLs repair themselves.** The built-in URLs carry a content hash,
and a deployment holds the old ones in `WAFER_RUN_SHARED__LOGO_ICON_URL` and
`WAFER_RUN_SHARED__FAVICON_URL`. `seed_defaults` rewrites a row naming a
`/b/static/` file this build does not serve to the current default on the
first boot after the upgrade, and logs a warning with both values. A URL of
your own is never touched.

**The mark is no longer pixel art,** so the `.pixel-art` class
(nearest-neighbour scaling) is gone from the stylesheet, and the built-in
icon renders as one `<img>` with the 64px file as its `2x` `srcset`
candidate rather than a `<picture>`. The sign-in panel's icon gets that
candidate too. A white-labelled `LOGO_ICON_URL` renders as before.

**SDK (`@impresspress/sdk`):** `static/logo.png` and `static/favicon.ico` carry
the new art, byte-identical to the server's.

**`impresspress-web`:** its web app manifest's icon pointed at
`/b/system/api/favicon`, which nothing serves; it now lists `icon-192.png`
and `icon-512.png`, shipped beside the manifest.

### Browser: every page loads the model engines; `EMBEDDED_SCRIPTS` is the operator's alone

**What changes.** The browser runtime's pages load all three page-side model
engines (`/webllm-engine.js`, `/embed-engine.js`, `/t2i-engine.js`), from the
list the bundle ships them with (`impresspress-bundle`'s `PAGE_ENGINES`,
handed to the runtime as `initialize({ pageEngines })`). Before, they loaded
only the LLM engine, through a `WAFER_RUN_SHARED__EMBEDDED_SCRIPTS` value the
browser seeded, so an embedding or image request from a page under the
service worker was never answered. A model request now goes to the open page
that holds its model, and is refused at once, with a reason, when no page can
run it.

**Leftover row.** A browser database seeded by an earlier version still holds
`WAFER_RUN_SHARED__EMBEDDED_SCRIPTS = /webllm-engine.js`. It is harmless — a
script the runtime already loads is not rendered twice — but it is no longer
needed: unless it also lists scripts of your own, edit it to an empty value on
the Variables page (a shared variable cannot be deleted; empty means unset).

**Bundle and runtime together.** A `sw.js` built by an earlier
`impresspress-bundle` does not pass `pageEngines`; a runtime booted by one
logs a warning and its pages load no engine, so every model request is
refused. Rebuild the bundle with the matching CLI.

### Content types: one table, and the dev sandbox no longer stores them

**What changes.** Every server path types a file by its extension through
one table, `wafer_core::mime`, and every textual type there declares
`charset=utf-8`. That covers the native and browser runtimes, the dev
sandbox publisher and its export, `impresspress serve --target web` and the
Cloudflare release-asset upload. Types that change: `.md` is `text/markdown;
charset=utf-8` (the sandbox published it as `text/plain`), `.json`, `.map`
and `.svg` gain the charset, `.xml` and `.csv` are typed (they were
`application/octet-stream`), and `impresspress serve --target web` no longer
sends `.txt`, `.md` and other text files as `application/octet-stream`.

**Dev sandbox API, breaking.** A file's type is no longer stored: it follows
from its path. `GET /b/dev/api/files`, `POST /b/dev/api/files/write-batch`
and `POST /b/dev/api/blocks` no longer carry `content_type` on each file,
and the generations API's manifests do not either. A seed bundle's
`manifest.json` declares no `content_type`. One that a bundle exported by an
earlier version still declares is ignored: the file gets the type its path
derives.

**Dev sandbox data, one-way.** The first boot of this version rewrites what
an existing browser sandbox stored. `workspace.json` and every generation
lose the `content_type` on each file, and the live site is published again
so each file carries its new type. Until then a stored type is read and
ignored. An older runtime cannot read the rewritten data, so rolling the
runtime back breaks a sandbox this version has booted. The recovery is a
fresh sandbox: clear the site's data in the browser, or open it in a new
profile. If the republish fails, the browser console says so. The sandbox
keeps working, with its active site and blocks, and the next boot tries
again.

### Storage: the object listing's `prefix` is case-sensitive everywhere

**What changes.** `GET /b/storage/api/buckets/{name}/objects?prefix=` lists
the objects whose key starts with the prefix, with letter case significant
on every backend: object keys are case-sensitive, so `a/B` no longer lists
`a/b.txt` on SQLite and Cloudflare (D1), as it did before. PostgreSQL
deployments already matched case. Every character of the prefix is literal
(`%`, `_`, `*`, `?`, `[` and `\` match only themselves).

**Blocks.** A block's filter can use the new `starts_with` operator for the
same prefix match.

### Files API: listings publish views, not stored rows — a breaking change for API clients

**What changes.** The files block's record listings answered the stored
row, so its bookkeeping stamps went out with it. They now answer a view of
what the record means to the caller. The `{ records: [{ id, data }],
total_count, page, page_size }` envelope is unchanged, and so is every field
the SDK reads. These fields are no longer in `data`:

- `GET /b/storage/api/search`: `created_at` and `updated_at` (`uploaded_at`
  already says when).
- `GET /b/storage/api/recent`: `created_at` and `updated_at` (`viewed_at`
  is the instant; an entry is never modified).
- `GET /b/cloudstorage/shares` and `GET /b/cloudstorage/admin/shares`:
  `updated_at` (a share is never modified; `created_at` stays).
- `GET /b/cloudstorage/admin/access-logs`: `created_at` and `updated_at`
  (`accessed_at` is the instant).

The quota listings and the quota update answer the same fields as before.
The SDK's `FileViewRecord` no longer has `created_at` or `updated_at`. Drop
those fields from anything that reads them. No migration is involved.

### Search: the text is literal and ASCII case is ignored everywhere

**What changes.** The admin user search, the audit-log resource filter, the
request-log path search, product search and file search keep a row when the
field contains the typed text. `%` and `_` used to act as wildcards in the
admin and log searches (`a_b` matched `axb`); they now match only
themselves, as does `\`. ASCII letters match in either case on every
backend; PostgreSQL deployments used to need the exact case. The storage
object listing's `prefix` filter is not a search; see "Storage: the object
listing's `prefix` is case-sensitive everywhere".

**Blocks.** A block's filter can use the new `contains_ignore_case`
operator for the same search; `like` still takes a pattern.

### Native: pending migrations apply at every boot; `--run-migrations` is gone

**What changes.** `impresspress serve` (and any server built on
`impresspress_server::run`) applies every block's pending migrations before
it binds its socket, and refuses to start if any block fails to initialize —
a failed migration names the block, the file and the statement. A list whose
hash is recorded in `impresspress__admin__block_settings` is not run again.
Two processes booting against one database take turns (a PostgreSQL advisory
lock; on SQLite an OS file lock on `<database>.migrate.lock`). A
native PostgreSQL server migrates in the PostgreSQL dialect, chosen by
`IMPRESSPRESS_DB_TYPE`. Drop `--run-migrations` from scripts: it is now an
unknown-argument error.

**Recovery.** Fix the cause and start again: the failed list re-runs from its
first file. To roll back instead, start the previous binary; it re-runs its
own list.
*Since "Migrations: recorded per file"* (above): a failed boot runs again
from the file that failed, not from the list's first; and a previous binary
that records migrations per file refuses to start on a database a newer one
migrated. Only a binary from before that release re-runs its own list.

**Auth caveat.** Any change to auth's migration list re-runs it on the first
boot that applies it. When this was written, that was said to sign every user
out. It did not: refresh tokens had survived a re-run since the 015 release,
and the device list that migration 012 emptied refilled as devices refreshed.
Since the release "a revoked device stays revoked, even mid-refresh", 012 no
longer empties it either, so a re-run signs nobody out.
*Since "Migrations: recorded per file"* (above), a change to auth's list
runs only its new files.

### Browser builds: request log defaults to errors only

**What changes.** A browser build (a bundle's service worker, the dev
sandbox, an exported site) now keeps `request_logs` rows for server errors
(5xx) only — `IMPRESSPRESS_REQUEST_LOG=errors` — where it used to keep a row
for every request. The row a request does keep is written after its response
has gone out, as on Cloudflare, rather than on the way to it.

**Why.** The browser database persists by exporting the whole file to OPFS on
every flush. A row for every request grew that file, and so every later flush,
without bound, and each row cost an export of its own. A browser install is
one person's local instance: the error rows are what its log is for.

**Overriding it.** There is nothing to set in the browser. The policy is
infrastructure config written by the browser runtime factory
(`crates/impresspress-web/src/runtime_factory.rs`), not a variable: no admin
setting reaches it, and the rows an older bundle wrote stay until they are
deleted.

### Refresh tokens end at every `auth_version` bump

**What changes.** A refresh token now carries the account's `auth_version`
from when its sign-in began, and `/b/auth/api/refresh` refuses (and revokes)
one the account has moved past. Every bump therefore signs the account's
devices out at their next refresh, not only a password change or reset: a
role grant or removal, a role rename or delete that touches the account, a
disable followed by an enable, and a soft-delete. Before, those bumps retired
access tokens only and the next refresh minted a fresh one. This closes a
race: a sign-in that checked the OLD password while a password change ran
could write its refresh row after the change revoked every row, and that token
kept refreshing.

No migration. A refresh token issued before this release has no version claim
and reads as `0`, so it keeps working for an account whose `auth_version` has
never been bumped; on any other account the next refresh is refused and the
user signs in again, once.

**Who has to act.** Nobody. Expect users who have had a role, lifecycle or
password change at any point to be asked to sign in once after the upgrade,
and users whose role an admin changes to be asked to sign in again.

### Cloudflare: a new site deploys in one command

**What changes.**

- `impresspress deploy --target cloudflare` creates a site's main Worker
  itself. Before it builds, it asks Cloudflare whether the Worker exists
  (`wrangler deployments status`). When it does not, then after deploying the
  password-hasher Worker it deploys a placeholder under the main Worker's name
  that answers every request with a 503, sets `IMPRESSPRESS_DEPLOY_TOKEN` and
  `WAFER_RUN__AUTH__JWT_SECRET` on it (each from the same-named environment
  variable when set, otherwise generated), prints a generated deploy token
  once with the `export` line later deploys need, and continues through
  `/_deploy/prepare`, verification and promotion, which replaces the
  placeholder. No plain `wrangler deploy` of either Worker and no
  `impresspress deploy secret` is needed first any more.
- A deploy to a Worker that exists first sets whichever of those two secrets
  the Worker does not hold (it lists secret names, never values), so a first
  deploy that stopped part-way is finished by running it again. A generated
  deploy token is printed as soon as it is set; if that output is a CI log
  others can read, rotate it, or export the token before the first deploy.
- A deploy to a Worker that holds its deploy token still needs
  `IMPRESSPRESS_DEPLOY_TOKEN`, and without it now stops before the build,
  naming the command that sets a new one (`npx wrangler secret put
  IMPRESSPRESS_DEPLOY_TOKEN --name <worker_name>`).
- D1 runs 1,000 queries per invocation on Workers Free, not 50: a Free-plan
  Worker runs a fresh database's `/_deploy/prepare`, over 250 D1 queries, in
  one invocation, and the Workers limits page caps subrequests to internal
  services (D1, KV, R2) at 1,000 on Free. D1's own limits page still says 50.
  `/_deploy/prepare` applies every pending migration in one invocation, so a
  new site whose `[cloudflare].d1_queries_per_invocation` was 50 could never
  finish its first deploy.

**Who has to act.** A Cloudflare deploy that set
`d1_queries_per_invocation = 50` on the advice of the D1 statement budget
note below: remove the line, so the Worker runs on the default 1000. Keep a
lower value only if the Worker's `limits.subrequests` is below 1,000, and
then no lower than a fresh database's migrations need. Nobody else.

### API: a request with no identity is 401, not 403

**What changes.** An API call (any `Accept` that is not an HTML page) to a
protected route without a working credential — none at all, or one that did
not verify: expired, signed out, issued before a password change or a
disable, an API key that matches no row — is now answered `401` with
`WWW-Authenticate: Bearer realm="impresspress", ApiKey realm="impresspress"`
and the JSON body `{"code":"not_authenticated","error":"Unauthenticated",
"message":"authentication required"}`. It was `403` with `"error":"PermissionDenied"`. The handlers'
own identity checks behind the router (`/b/auth/api/me`, change-password,
API keys, products, files, the shared owner check, the user portal's profile
form, the sessions and linked-accounts buttons) answer `401` too, with the
same challenge; the profile form's was a `403`. A `401` about a credential
that is not an `Authorization` scheme (a wrong password at login, a
bootstrap or refresh token, a webhook signature) carries no challenge.

- `403` now means only "identified, but not allowed": a signed-in user
  without the admin role on an admin route, a CSRF origin refusal, a WRAP
  denial. A credential the server could not check because its database read
  failed keeps its `503` (or the `403`/`429` a WRAP refusal or quota gives
  it); that is not "signed out".
- Browser pages are unchanged: a page request with no session is still
  redirected to `/b/auth/login?redirect=…`.
- The JS SDK already treated `401` as "signed out" (`getUser()` resolves
  `null`); against earlier servers it threw on an anonymous call instead. A
  client of your own that read `403` as "sign in again" should read `401`.

### Cloudflare: passwords are hashed by a password-hasher Worker

**What changes.** The main Worker no longer hashes or verifies passwords.
`impresspress build --target cloudflare` now builds a second, small Worker —
the **password-hasher Worker**, named `<worker_name>-password-hasher` unless
`[cloudflare.password_hasher].worker_name` says otherwise — that exports one
stateless, SQLite-backed Durable Object class, `ImpresspressPasswordHasher`.
The main Worker binds it (`[[durable_objects.bindings]]`, binding
`IMPRESSPRESS_PASSWORD_HASHER`, `script_name` = the hasher) and sends every
password hash and verification there, spread across
`[cloudflare.password_hasher].shards` instances (default 8, 1-64; written into
the main Worker's `[vars]` as `IMPRESSPRESS_PASSWORD_HASHER_SHARDS`).

- New hashes are argon2id at OWASP's recommended cost, `m=19456,t=2,p=1` —
  what native writes — instead of the 4 MiB preset the Worker wrote before.
  A Free-plan Worker request is documented at 10 ms of CPU and this cost
  takes about 50-130 ms in wasm32; a Durable Object request is allowed far
  more. Stored hashes keep verifying (the cost comes from the stored string);
  nothing re-hashes them on sign-in.
- Why a separate Worker: Cloudflare generates no version preview URLs for a
  Worker that implements a Durable Object, and `impresspress deploy` prepares
  and verifies each version through one; and a Durable Object migration
  cannot ride `wrangler versions upload`. A Worker that only binds another
  Worker's class keeps its preview URLs.
- `impresspress deploy` deploys the hasher FIRST, with plain `wrangler
  deploy` (which applies its migration, tag `v1`, `new_sqlite_classes`), then
  takes the main Worker through the usual prepare/verify/promote funnel.
  (`--password-hasher keep` leaves the deployed hasher in place instead; see
  "Cloudflare: `--password-hasher keep`, and verify probes the hasher".)
  Every main Worker version — previews included — calls whichever hasher is
  live, so the call is versioned: a hasher answers the protocol version of
  the main Worker release before it as well as its own
  (`impresspress_password::protocol`). `impresspress serve` runs both Workers
  in one `wrangler dev` session.
- **Deploy every release in turn.** The hasher answers the protocol version
  of the release before its own, not older ones. Deploying a release that is
  two protocol versions ahead of the live main Worker makes every password
  operation on the live site answer 503 from the moment the hasher deploys
  until the new main Worker is promoted.
- If the hasher cannot answer (missing binding, Durable Object error or
  non-200 status, an answer that does not parse or is in a protocol version
  the main Worker does not speak), the operation fails with a retryable 503
  "Authentication is temporarily unavailable": sign-in, sign-up, password
  change, password reset and bootstrap-token redemption alike, and nothing is
  written — a reset link or bootstrap token still works on the retry. If the
  hasher answers readably but wrongly (a hash weaker than it is meant to
  write, an outcome for another operation), a sign-in answers 503 and the
  others a 500. The main Worker never hashes a password itself instead.
- Each password operation adds a round trip to the Durable Object, about
  60-100 ms of wall time, on top of the hash itself. An instance runs one
  request at a time; shards spread a burst across instances.
- Durable Object requests count against the Workers Free plan's daily
  Durable Object allowance: 100,000 requests and 13,000 GB-s of duration a
  day, reset at 00:00 UTC. Every sign-in, sign-up and password change is one
  request, and so is a failed sign-in for an unknown email: it burns a
  verification on purpose, so that it takes as long as a wrong password for
  a real account, and skipping the call would tell an attacker which emails
  have accounts. Past either allowance, password operations fail
  with a 503 until the reset. **The login rate limit does not protect this
  allowance**: it is 30 requests a minute per IP (`WAFER_RUN_SHARED__RATE_LIMIT_AUTH`), about
  43,000 a day from one address, so three addresses can spend the whole
  day's allowance and lock every user out until 00:00 UTC. On a public
  Free-plan site, add a Cloudflare WAF rate-limiting rule on
  `/b/auth/api/login` and `/b/auth/api/signup`, or move to Workers Paid,
  where Durable Object requests are billed rather than capped.
- The hasher answers any Worker in the same Cloudflare account that binds
  its class by script name; see `impresspress_password::protocol` ("Who can
  call it").
- The main Worker's wasm is about 11 KB smaller (cargo's output, before
  wasm-opt); the hasher Worker is about 470 KB (185 KB gzipped) after
  `worker-build`.
- `impresspress_cloudflare::make_jwt_crypto_service(jwt_secret, peppers)` is
  now `make_crypto_service(jwt_secret, PasswordHasher::from_env(&env, shards))`
  (`impresspress_cloudflare::crypto_service::PasswordHasher`). The password
  pepper module moved from `impresspress_core::password_pepper` to
  `impresspress_password::pepper`.

**The pepper moves to the hasher.** The main Worker no longer reads
`IMPRESSPRESS_PASSWORD_PEPPER_KEY`, `…_PREVIOUS_KEYS` or `…_REQUIRED`, and the
build refuses them in its `[vars]`. They are the hasher's:

- keys: `openssl rand -base64 32 | npx wrangler secret put
  IMPRESSPRESS_PASSWORD_PEPPER_KEY --name <hasher worker name>` (and
  `IMPRESSPRESS_PASSWORD_PEPPER_PREVIOUS_KEYS` the same way). Secrets survive
  every deploy of the hasher.
- `REQUIRED`: `[cloudflare.password_hasher].pepper_required = true` in
  `impresspress.toml` (a hasher deploy replaces its vars, so it is written
  from there).

**Who has to act.**

- *A new site:* nothing; `impresspress deploy` creates the hasher, then the
  main Worker (see "Cloudflare: a new site deploys in one command").
- *An existing site without a pepper:* nothing; `impresspress deploy` creates
  the hasher on its first run.
- *An existing site with a pepper:* the hasher must hold the keys before the
  main Worker starts calling it, or every sign-in to a peppered account
  answers 503 (a pepper fault) and new hashes are written unpeppered.
  `impresspress deploy` checks this: after deploying the hasher it lists
  both Workers' secret NAMES (never values), and if the main Worker holds
  `IMPRESSPRESS_PASSWORD_PEPPER_KEY` or `…_PREVIOUS_KEYS` that the hasher
  does not, it stops before uploading any main Worker version and prints the
  `wrangler secret put … --name <hasher>` commands to run. The next deploy
  prints the `wrangler secret delete … --name <worker_name>` ones, for when it
  is live. To do it ahead of time, after
  `impresspress build --target cloudflare`:
  1. `npx wrangler deploy --config
     target/impresspress-cloudflare/wrangler-password-hasher.toml` (creates
     the hasher; the live main Worker still hashes on its own meanwhile);
  2. put the same key(s) on it with `wrangler secret put … --name <hasher>`,
     and set `pepper_required` if you had `REQUIRED` on;
  3. `impresspress deploy --target cloudflare`;
  4. then delete the now-unread secrets from the main Worker (`npx wrangler
     secret delete IMPRESSPRESS_PASSWORD_PEPPER_KEY --name <worker_name>`, and
     the previous keys) and drop any `REQUIRED` entry from your
     `wrangler.overrides.toml`, which the build now refuses.
- *Rolling the main Worker back* to a release before this one puts hashing
  back in the main Worker, at the old cost and with the main Worker's own
  secrets: keep the pepper secrets on it until you no longer need that
  rollback.

### wafer-run abecd3f3: a password hasher that is down is a 503

**What changes.** Setting a password — sign-up, change-password,
reset-password, bootstrap-token redemption — answers `503` "Authentication
is temporarily unavailable" when the crypto service reports that the backend
doing the hashing cannot be reached (`CryptoError::Unavailable`, which the
crypto block answers `ErrorCode::Unavailable`). It was a sanitized `500`.
Any other hashing failure is still a `500`; sign-in's `503` is unchanged.
Nothing is written first, so a retry succeeds: the reset link is not spent,
and a bootstrap token is now checked and the password hashed before the token
is consumed, so an outage no longer burns it.

- On Cloudflare the password-hasher Worker's client reports a missing
  binding, a failed Durable Object call, a non-200 status, an unparseable
  answer and a protocol-version mismatch as `Unavailable`. A readable answer
  it must not act on (a hash weaker than the hasher writes, an outcome for
  another operation, the hasher refusing to read the request) is a fault,
  a `500` outside sign-in.
- Native and browser hash in process and never report `Unavailable`, so
  nothing changes there.
- `CryptoError` gained the `Unavailable` variant and is not
  `#[non_exhaustive]`: an embedder with its own `CryptoService` or an
  exhaustive `match` on `CryptoError` needs an arm for it.

**Who has to act.** No one; a client that retries on `503` now retries
these requests too.

### WRAP grants: append-only has a column of its own (admin migration 005)

**What changes.** A custom WRAP grant stores append-only access in a new
`append` column of `impresspress__admin__wrap_grants` (`write = 0, append =
1`) instead of as `write = 2`. Migration 005 adds the column and moves any
`write = 2` row onto it. A row that sets both `write` and `append` is refused
and left out of the runtime's grants, as is a leftover `write = 2`.

**Why.** Releases from before append-only grants existed read `write` as a
flag, where any non-zero value means read-write. Rolling back to one after an
append-only row had been written would have turned that grant into a
read-write one. Such a release ignores the new column, so it now reads an
append-only row as read-only: a rollback narrows access instead of widening
it.

**What to expect.** The permissions form offers read-only and read-write, so
no deployment should hold a `write = 2` row and the repair should find nothing.
Native applies admin's DDL, 005 included, on every start, before the runtime
is built. A browser install applies it on the first boot of this bundle, and a
Cloudflare deploy in its `/_deploy/prepare` funnel before the new version is
promoted. The only window without the column is while `/_deploy/init` or
`/_deploy/prepare` builds its runtime, before the funnel migrates: grants
loaded then still decode (a missing `append` reads as unset), and the funnel
reloads them after migrating. This is an admin migration, not an auth one:
nobody is signed out.

### Browser: migrations run once per change, not on every boot

**What changes.** A browser install now runs a block's migrations when their
hash differs from the one recorded in its database — once, on the first boot
of a bundle that changes them — and skips them otherwise.

**Why.** The browser built its runtime before reading the recorded migration
state, so the gate treated every boot (every service-worker start, and every
dev-sandbox rebuild) as a fresh install and re-ran every block's full
migration set. That is where the "duplicate column name" warnings in the
worker console came from. For the auth block the set includes
`004_refresh_tokens`, which begins by dropping the refresh-token table.

**What to expect.** The first boot of this release re-runs nothing new: every
block's recorded hash already matches. From then on a browser install behaves
like a native one started with `--run-migrations`: loading a new bundle is its
deploy, so a changed migration applies once, with the same consequences it has
anywhere else: any edit to the auth migration SQL still re-runs the auth set
and signs every user out, once.
*Since "Migrations: recorded per file"* (above), a new migration runs only
its own file, and an edit to an applied one is refused rather than re-run.

### wafer-run fa059808: password pepper, statement-budget codes, error headers

**What changes.**

- Password hashes can be **peppered** (optional, off until a key is set):
  the argon2id output is keyed with HMAC-SHA-256 by a secret held outside
  the database, so a stolen credential table cannot be cracked offline
  without the key too. New hashes are written as
  `$argon2id-hmac-sha256$…,pepper=<key id>$…`; stored hashes keep verifying
  (see *Who has to act*). The key is read from the process environment on
  native and from Worker secrets on Cloudflare, straight into the crypto
  service: it is never a `variables` row, never on either config surface, so
  no block and no admin page can read it. The browser target holds no pepper
  (nothing in a visitor's browser is secret), so a peppered hash carried into
  the dev sandbox cannot be verified there; its sign-in answers 503, not a
  wrong password.
- A request refused by the database's statement budget now says so in the
  error body's `code`: `database.statement_budget_exhausted` on the 429,
  `database.statement_budget_exceeds_limit` on a write larger than a whole
  invocation's limit, which is now a 400 (it was a sanitized 500). Neither
  can succeed if sent again unchanged, so a client must not auto-retry it;
  `/openapi.json`'s `info.description` says so, and the JS SDK has
  `isStatementBudgetError`. A page whose read the budget refused no longer
  says "try again later".
- On Cloudflare and in the browser, a streamed response whose headers cannot
  be sent is still answered with a 500, which now keeps the handler's
  security and CORS headers (`Content-Security-Policy`, `X-Frame-Options`,
  `X-Content-Type-Options`, …) and is sent `Cache-Control: no-store`.
- Blocks may declare an init time budget. impresspress declares none and
  sets no cap, so every Init — which runs the block's migrations — still runs
  as long as it takes.

**Who has to act.** Nobody, unless you turn the pepper on. To turn it on:

1. Generate a key: `openssl rand -base64 32`. **Back it up outside the
   deployment**: losing it locks out every account whose hash it peppered.
2. Set it as `IMPRESSPRESS_PASSWORD_PEPPER_KEY`:
   - native: in the process environment (a systemd `EnvironmentFile` with
     mode 0600, the orchestrator's secret store, or `.env`), then restart;
   - Cloudflare: a secret of the password-hasher Worker, which does the
     hashing (see *Cloudflare: passwords are hashed by a password-hasher
     Worker* above): `openssl rand -base64 32 | npx wrangler secret put
     IMPRESSPRESS_PASSWORD_PEPPER_KEY --name <hasher worker name>`. **Never
     under `[vars]`**: a var is plain text in the committed override file and
     in the dashboard, and the build refuses a pepper key there.
3. From then on, new and changed passwords are peppered. Existing hashes stay
   as they are (nothing re-hashes them on sign-in) and keep verifying.
4. Only once every stored hash is peppered, set
   `IMPRESSPRESS_PASSWORD_PEPPER_REQUIRED=true` (native env, or on Cloudflare
   `[cloudflare.password_hasher].pepper_required = true`); an unpeppered hash is
   then refused, so nobody who can write the credential table can plant a
   hash of a password they know. Check first — any user this lists is locked
   out once it is on (single quotes, so the shell leaves `$argon2id…` alone):

   ```sh
   # native SQLite
   sqlite3 data/impresspress.db 'SELECT user_id FROM wafer_run__auth__local_credentials WHERE password_hash NOT LIKE '"'"'$argon2id-hmac-sha256$%'"'"';'
   # Cloudflare D1
   npx wrangler d1 execute <database> --remote --command 'SELECT user_id FROM wafer_run__auth__local_credentials WHERE password_hash NOT LIKE '"'"'$argon2id-hmac-sha256$%'"'"';'
   ```

   Reset or recreate those accounts first. While `REQUIRED` is on, a sign-in
   to an account whose hash is still unpeppered answers 503 rather than a
   wrong-password 401 (and is logged as a configuration fault with its user
   id), so someone who knows such an account's password can tell it apart —
   one more reason to run the scan first. The value must be exactly `true`
   or `false`; anything else fails the boot (native) or every password
   operation (Cloudflare) with an error naming the variable.
5. To rotate: move the current key into
   `IMPRESSPRESS_PASSWORD_PEPPER_PREVIOUS_KEYS` (comma-separated, a secret of
   the password-hasher Worker on Cloudflare) and set a new current key. Old hashes keep verifying with the
   key they name, and a hash naming a key the deployment no longer holds
   fails sign-in with a 503. The boot log names each key by its id
   (`password pepper <id> (previous: [<id>, …])`); before dropping an old
   key, check no stored hash names its id:

   ```sh
   sqlite3 data/impresspress.db 'SELECT user_id FROM wafer_run__auth__local_credentials WHERE password_hash LIKE '"'"'%,pepper=<id>$%'"'"';'
   ```

   (the same query through `npx wrangler d1 execute … --command '…'` on D1).

A malformed key fails the boot the same way, naming the variable and never
printing the value.

### wafer-run e17debe4: D1 statement budget, argon2 ceiling, vector store

**What changes.**

- On Cloudflare, every request now tracks the D1 queries it sends against
  D1's per-invocation limit, and a `create_many` or `batch` that would not
  fit what the request has left is refused before it runs, as a 429 whose
  message gives the numbers, instead of failing part-way inside D1. The limit
  is the new Worker var `IMPRESSPRESS_D1_QUERIES_PER_INVOCATION`, default
  `1000`, which Workers Free and Paid both allow (see "Cloudflare: a new site
  deploys in one command" above). A value that is not a whole number from 5 (one more
  than the audit-row reservation below) to 1000, D1's maximum, fails every
  request with an error naming the var, however it was set. That 429 means the
  request did too much: retrying it does the same work and is refused again.
- Of that limit, each request holds 4 queries back for its own
  `request_logs` row, written after the response, so the row is written
  however much of the budget the request spent: a request's handlers can run
  996 of the default 1000. With `IMPRESSPRESS_REQUEST_LOG=off`
  nothing is held back. The row, and then any mail the request sends after
  its response (on everything the row left), run under that request's own
  budget. Before, a
  request wrote the rows and ran the deferred mail of whichever concurrent
  requests had finished before it, charged to its own budget, and lost them
  when that budget was spent.
- Native SQLite and Postgres have no such limit, and now take a
  `create_many` or `batch` of any size (the old fixed cap of 1000 is gone).
- A dev-sandbox data import (`seed/data.json`) is one transaction: an import
  that fails leaves every table, the users and their passwords included, as
  it was. Before, a failure after the users table was replaced could leave
  the instance with no account that can sign in.
- A stored argon2 password hash whose memory cost is above 46 MiB can no
  longer be used to sign in, on any target: it is refused before any
  derivation runs. Nothing
  impresspress writes comes near it (19 MiB native, 4 MiB Cloudflare); a hash
  imported from elsewhere at argon2-cffi's or RFC 9106's 64 MiB default is.
- A native build with `native-embedding` registers the `wafer-run/vector`
  store without loading an embedding model, so the vector store is there
  even when the model cannot be downloaded (embedding stays with
  `impresspress/fastembed`, which loads its model on first use).
- The browser registers an injected vector service and an injected
  embedding service each on its own. A build with `block-fastembed` refuses
  an injected embedding service, since `impresspress/fastembed` already
  serves embeddings there.

**Who has to act.** Nobody on Cloudflare: leave
`d1_queries_per_invocation` unset. An earlier version of this note told
Workers Free deploys to set it to `50`; that makes a fresh database's first
deploy fail, and is corrected in "Cloudflare: a new site deploys in one
command" above. The generated `wrangler.toml` writes the limit into `[vars]`
as `IMPRESSPRESS_D1_QUERIES_PER_INVOCATION` (`"1000"` when unset); a value
set through a `wrangler_overrides_path` file still wins, since overrides are
merged over the generated config. A value outside 5 to 1000 fails the build,
and the Worker refuses one set through an overrides file too. The budget
counts D1 queries only, not KV or R2 operations
(<https://developers.cloudflare.com/d1/platform/limits/>,
<https://developers.cloudflare.com/workers/platform/limits/#subrequests>). A user
whose password hash was imported from another system at more than 46 MiB:
reset the password. Nobody else.

### wafer-run 11723941: cut-off streams, Postgres settings, security headers

**What changes.**

- A response whose producer stops without finishing (it panicked, was
  cancelled, or returned early mid-body) is an error, not a success carrying a
  truncated body. On the native server that is a 500; on Cloudflare and in the
  browser, where the status is already sent when a streamed body fails, the
  body is aborted instead of ending cleanly, so a client sees a failed
  download rather than a short file that looks whole.
- A handler can no longer loosen a security header the site-wide
  `wafer-run/security-headers` step set; a stricter one is combined with it.
  A file download's sandboxing `Content-Security-Policy` is now sent beside
  the site policy (a browser enforces both) instead of replacing it.
- Postgres connects through sqlx 0.9, which reads two connection settings
  differently: a password taken from a `.pgpass` file (or the file
  `PGPASSFILE` names) is backslash-unescaped as libpq does, and an
  `options[key]=value` parameter in `IMPRESSPRESS_DB_URL` is escaped for you.
- Session tokens are signed over key-sorted claims. Tokens already issued
  keep verifying; nobody is signed out.

**Who has to act.** A Postgres deployment whose `.pgpass` password contains a
backslash: write each literal `\` as `\\`. One whose `IMPRESSPRESS_DB_URL`
hand-escapes an `options[...]` value (such as `my\ app`): write the plain
value, URL-encoded (`my%20app`). Nobody else.

### wafer-run 01239cf3: block config at Init, model cache, discovery

**What changes.**

- The strict-schema switch (removed since; see "wafer-run 1272fd63" above)
  and the network limits (`WAFER_RUN__NETWORK__MAX_RESPONSE_BYTES`,
  `…__CONNECT_TIMEOUT_SECS`, `…__READ_TIMEOUT_SECS`,
  `…__REQUEST_TIMEOUT_SECS`, `…__STREAM_TIMEOUT_SECS`) reach their blocks
  through each block's start config. Native resolves them from the process
  environment beneath the variables table; Cloudflare read the switch from
  its Worker var as before. An invalid network limit now fails the `wafer-run/network` block's
  start, naming the key, instead of the process's boot.
- `/openapi.json` and `/.well-known/agent.json` leave out every block the
  admin toggle has turned off, as `/b/webmcp/manifest.json` already did, and
  an operation the router gates above its declared level carries
  `bearerAuth`.
- The runtime refuses to start when two endpoints declare the same method on
  the same route (`{id}` and `{item_id}` count as the same).
- `WAFER_RUN__FASTEMBED__CACHE_DIR` is no longer read. A build with
  `block-fastembed` or `native-embedding` passes the model cache directory to
  `ImpresspressBuilder::model_cache_dir` and is refused without one. The
  `impresspress` binary passes `IMPRESSPRESS_MODEL_CACHE_DIR` (default
  `data/models`, the directory the old variable defaulted to); both features
  are off in its default build.

**Who has to act.** A native deployment built with `native-embedding` that
set `WAFER_RUN__FASTEMBED__CACHE_DIR`: set `IMPRESSPRESS_MODEL_CACHE_DIR` to
the same directory. A consumer calling `ImpresspressBuilder` with either
feature: call `.model_cache_dir(...)`. Nobody else: the other variables keep
their names and meaning.

### Config: a read that fails is an error, not the default

**What changes.** Every config read in impresspress now fails closed. A key
that is not set still reads as its declared default, but a read the config
block refuses (a missing grant, an undecodable request, a config block that is
not registered) is answered as the error it is: the page or API call shows the
403 or 500 instead of rendering with a default. Before, such a failure read as
the default — an unreadable `ALLOW_SIGNUP` read as "on", an unreadable
`__IMPRESSPRESS_RUNTIME_KIND__` read as "server", an unreadable Mailgun key as
"email not configured".

**Who has to act.** Nobody on a working deployment: every impresspress block
may read the keys it reads. A 403 that names no obvious cause after the upgrade
is a grant that was missing all along; the log line carries the key.

### Security headers: the CSP override is checked where it is saved

**What changes.** `WAFER_RUN_SHARED__CSP_DIRECTIVES` must be a policy the
security-headers block takes whole. The admin Variables page, the settings
forms and `config.set` refuse a value holding a character outside visible
ASCII (a smart quote or NBSP pasted from a document), a host wildcard or an
`http://` host in a script directive (`script-src https://*.js.stripe.com`
included — name `https://js.stripe.com`), a `report-uri` off this site,
`frame-ancestors`, or a repeated directive. The same check runs when a boot
seeds the variables table from the process environment: a value that fails it
is not stored, and the boot logs it at ERROR.

**Who has to act.** Check the stored value and the process environment before
upgrading: a character outside visible ASCII now fails the security-headers
block's start, so the runtime does not boot until it is corrected. Wildcards, `http://` script hosts and
off-site `report-uri` are no longer sent; the start logs each one as
`CSP config refused`. The shipped default is unaffected.

### Runtime: a missing block answers 501, and `requires` is checked at start

**What changes.** A request dispatched to a block that is not registered
answers 501 (`Unimplemented`) instead of 404, and so does an `OPTIONS`,
`TRACE` or `CONNECT` request routed to a block that serves only
`http-handler@v1` actions (it was a 400). A deployment whose blocks `require` a
block it does not register now refuses to start, naming both. impresspress's
own blocks list their soft dependencies separately, so no default build is
affected; a consumer's own block may need its `requires` corrected.

### LLM providers: a `/` in a provider name is refused

A provider's name is its backend id, and the llm service refuses a backend id
holding a `/`. Creating or renaming a provider to such a name is refused; a
stored provider row with one is skipped at load with a warning naming it.
Rename it to use the provider.

### Native: request bodies stream to the handler

The native listener now streams a request body instead of reading it whole
first. The 10 MiB cap and the body read timeout still apply; the timeout now
also counts the time the handler takes between reads. An upload that fails
part-way (dropped connection, cap, timeout) stores nothing, and the client gets
413, 408 or 400.

### CORS: no `Access-Control-Allow-Origin` without `Origin`

With `WAFER_RUN_SHARED__CORS_ALLOWED_ORIGINS` set, a request that carries no
`Origin` no longer gets the configured list back as
`Access-Control-Allow-Origin`, and every response carries `Vary: Origin`.

### Rate limits: counters are stamped in RFC 3339

**What changes.** The rate-counter rows (`wafer_run__auth__rate_limits`,
written by the Cloudflare rate limiter) now record
`created_at` / `updated_at` as RFC 3339 text on SQLite/D1, and the tickets
retention prune compares them against an RFC 3339 cutoff. On Postgres the
prune's cutoff was refused by the `TIMESTAMPTZ` binding, so every retention
pass listed `rate-counters` among its errors; that step now runs.

**Your data.** Nothing to migrate. A row written before the upgrade keeps the
`YYYY-MM-DD HH:MM:SS` spelling until its key is hit again; the prune sorts
such a row below any cutoff on its own calendar date, so an idle counter can
be swept up to a day early (after 48 hours rather than 72). Sweeping only
resets a counter, and the built-in windows are a minute or an hour.

The comment in `auth/migrations/008_rate_limits.postgres.sql` still says the
timestamps come from SQL `CURRENT_TIMESTAMP`; they are now bound by the
executor. It is left as written: any edit to the auth migration SQL re-runs
the auth migrations and signs every user out.

### Rate limits: an IPv6 client is one /64

**What changes.** Every IP-keyed rate-limit bucket (login, signup, password
reset, verify, token refresh, OAuth start, auth mail, share downloads, signal
rooms, anonymous commerce, and the tickets per-identity limit) now charges an
IPv6 client per /64 network instead of per address, and an IPv4-mapped IPv6
address (`::ffff:a.b.c.d`) as the IPv4 address it carries. IPv4 clients are
unchanged: one address, one bucket.

**Why.** A host picks the low 64 bits of its IPv6 address itself, so a client
keyed per address could rotate within its /64 and never reach a limit.

**Who has to act.** Nobody, usually. A /64 is one subscriber's network, so
users sharing one only share a budget when they are already one site (a home,
an office LAN); a deployment where that is common raises the category by key,
as for a shared IPv4 egress (`WAFER_RUN_SHARED__RATE_LIMIT_{NAME}`).

**Your data.** Nothing to migrate. Buckets are windowed counters, and no
request produces a full-address IPv6 key any more, so the old ones are never
charged again. On native they live in memory and go with the next restart or
eviction. On Cloudflare they are rows in the `rate_limits` table; a row is read
only by its own key, so a leftover one is harmless — it limits nobody and costs
only its storage. Nothing deletes them automatically: the tickets retention
prune (`POST /b/tickets/api/admin/retention/prune`, or a `tickets.maintenance`
message if the deployment schedules one) removes them along with every other
stale counter, and without it they stay.

### Dev sandbox: a hyphenated block spells its collections with `_`

**What changes.** A sandbox block whose name has a hyphen (`blocks/my-shop`,
registered as `site/my-shop`) now claims `site__my_shop__*` collections and
`SITE__MY_SHOP__*` config keys — the spelling the runtime derives for the block
id. The hyphenated spelling (`site__my-shop__*`, `SITE__MY-SHOP__*`) is refused
at staging with `cap-collection` / `cap-config`, and so is any collection name
that is not lowercase letters, digits and `_`. Blocks without a hyphen in their
name (`site__newsletter__*`) are unaffected.

**Why.** The database strips a hyphen from a table name before building SQL.
A `site/my-shop` block that claimed `site__my-shop__notes` had its table created
under that name, but every `create`, `list`, `update` and `count` ran against
`site__myshop__notes`: with no such table they failed or came back empty, and
when a block named `myshop` existed they read and wrote *its* rows.

**Your data.** Nothing to migrate. A hyphenated block's own tables
(`site__my-shop__*`) were created empty and no write could reach them, so no
rows live there. Rows in `site__myshop__*` belong to a block named `myshop`
(where one exists) and stay with it; a row a hyphenated block wrote there
carries no record of which block wrote it and is not moved. Once rebuilt, the
hyphenated block creates its table under the new name on `init` and starts
empty. The empty `site__my-shop__*` tables are left behind unused.

**An already-active hyphenated block stops working until it is rebuilt.** The
database now refuses a table name that is not lowercase letters, digits and `_`
instead of stripping it, so every request of a block accepted under the old
spelling that touches a `site__my-shop__*` collection fails with
`InvalidArgument` — it no longer reaches `site__myshop__*`, another block's
table. A block that also declares a `SITE__MY-SHOP__*` config key is refused
when the runtime registers it, so its generation does not load at all: on the
next boot the browser console reports that the dev sandbox could not load its
active blocks, and the site's pages keep serving without them.

**What to do.** Rename the block's collections and config keys to the `_`
spelling (a freshly scaffolded block already uses it), rebuild, stage. A seed
bundle exported with a hyphenated block under the old spelling is refused on
import with the same diagnostic; re-export it after the rebuild.

### Dev sandbox: a block never sees the session cookie, and cannot set one

**What changes.** A sandbox block no longer receives the request's `Cookie`,
`Authorization` or `Proxy-Authorization` header. The service worker attaches
the admin's session cookie to every same-origin request, `/b/<name>/` included,
and until now it reached the block. A block also cannot set `Set-Cookie`,
`Location`, `Refresh`, `Clear-Site-Data`, CORS, HSTS, `X-Frame-Options` or CSP
headers on any answer, an error included; before, an error's headers were
passed through as the block set them. The block reference (`reference.md`,
"Headers") states the contract.

**What to do.** Nothing, unless a block read the cookie or authorization
header: it must identify the caller through `request.user_id` /
`request.roles`, which the host fills in. Staging already refused a block that
declared either header (`cap-headers`), so no accepted block was granted them.

### Dev sandbox: blocks depend on the `wafer_guest` crate

**What changes.** The guest SDK is a crate, `crates/wafer-guest`, instead of a
module copied into every block. A scaffolded block is two files: `Cargo.toml`,
whose one dependency is `wafer_guest = { path = "../../wafer_guest" }`, and
`src/lib.rs`, which says `use wafer_guest::*;` and
`wafer_guest::export!(block, init);`. The compiler builds the crate once when
its session starts (about 30 seconds) and then rebuilds only the block, so a
compile takes a few seconds instead of about 20. `GET /b/dev/api/guest` serves
the crate; the reference no longer carries `wafer_guest_module`. An export
archive now carries `seed/wafer_guest/` beside `seed/blocks/` whenever it has a
block. The compiler dist moves to `807ace9e.2`.

**Your blocks.** Nothing breaks. The guest ABI version is unchanged at 2, so a
block already compiled keeps serving, and a seed archive that carries one
still imports. A block scaffolded before this release — three files, with its
own `src/wafer_guest.rs` and `mod wafer_guest;` — still compiles, just slower:
it rebuilds its copy of the module on every compile, and staging still checks
it against the version its own vendored copy states, so a copy older than
version 2 is refused with `wafer-guest-version` as before.

**What to do.** Nothing is required. To get the fast compile for an existing
block, either scaffold it again and move your code across, or edit it in
place: in `Cargo.toml`, add `wafer_guest = { path = "../../wafer_guest" }`
under `[dependencies]` and set `lto = false` in `[profile.release]` (cargo
builds the guest crate with the block's profile, so a block whose profile
differs from the scaffolded one pays a guest rebuild of about 30 seconds); in
`src/lib.rs`, replace `mod wafer_guest;` (with its `#[cfg]` line) and
`use crate::wafer_guest::*;` with
`use wafer_guest::*;` and `wafer_guest::export!(block, init);`; then delete
`src/wafer_guest.rs` and compile again. Re-export any seed bundle afterwards
if you want it to carry the new layout.

### Dev sandbox: blocks built before this release must be recompiled (guest ABI 2)

**What changes.** The host refuses a list query with a page size of `0`, and the
vendored `src/wafer_guest.rs` sent exactly that for every `db::list` without a
`.limit(n)`. The module now leaves the limit out (every matching row), which
changes what a compiled block sends, so its `WAFER_GUEST_VERSION` is 2.

**Your blocks.** A block compiled against version 1 keeps serving, but each of
its `db::list` calls without a `.limit(n)` now fails with `InvalidArgument`.
Staging refuses a version-1 build with the `wafer-guest-version` diagnostic,
and so does importing a seed bundle that carries one.

**What to do.** For each block: replace `blocks/<name>/src/wafer_guest.rs` with
the current module — `GET /b/dev/api/reference` returns it as
`wafer_guest_module`, and a newly scaffolded block has it (superseded by the
entry above: the module is now a crate the sandbox serves, and a block depends
on it by path) — then compile and stage again. The block's own files are
unchanged. Re-export any seed bundle afterwards.

### Native: proxy and connection settings for the HTTP listener

**What changes.** Six infrastructure variables configure the native HTTP
listener; each is unset by default, which keeps the listener's own default.

- `IMPRESSPRESS_TRUSTED_PROXIES` — comma-separated IPs or CIDR ranges of
  reverse proxies whose `X-Forwarded-For` is honored. Unset trusts none, so
  behind a proxy every client shares the proxy's address, and one rate-limit
  bucket. Set it when you run behind one.
- `IMPRESSPRESS_HEADER_READ_TIMEOUT_SECS`, `IMPRESSPRESS_BODY_READ_TIMEOUT_SECS`,
  `IMPRESSPRESS_WRITE_TIMEOUT_SECS` — how long a client may take to send its
  headers, to send its body (a slower body is answered `408`), and to read the
  response. Slow clients that used to hold a connection open indefinitely are
  now cut off; raise these if yours are legitimately slow.
- `IMPRESSPRESS_MAX_CONNECTIONS` — connections open at once; further clients
  wait in the accept backlog.
- `IMPRESSPRESS_SHUTDOWN_GRACE_SECS` — how long a stopping server lets open
  requests finish, 10 by default. Shutdown may now wait up to this long, and
  after it up to 10 seconds more for SQLite: 5 for the database, 5 for the
  vector store. A write that takes longer is rolled back, and those that wait
  behind it are dropped. Whatever stops the server by force after a time of its own has
  to allow more than the sum, 20 seconds by default. Docker allows 10
  (`docker stop -t`, `stop_grace_period` in a Compose file), systemd 90.

A value the listener cannot use stops the server at boot, with a message naming
the setting.

### Cloudflare: outbound redirects are followed, hop by hop

**What changes.** An outbound request from a block used to fail when the far
end answered with a redirect. The Worker now hands the redirect back to the
network service, which follows it as a new request: each hop is checked
against the calling block's network grant and the internal-address filter,
so a redirect to an address the block may not reach, or to an internal one,
is refused before it is contacted. The browser still refuses redirects.

### Logs: a block's log line names the block that wrote it

**What changes.** A line a block writes through the logger now leads with the
registered name of the block that wrote it, and carries the block's text as a
quoted `msg` field: `caller=site/shop msg="order placed" order=o_1`. Control
characters in the text are escaped, so one call is one line. Native logs
carry the same fields; a JSON log collector finds the block's text under
`msg` rather than `message`. Adjust any log query that matched on it.

### Vector: index names are lowercase, and existing mixed-case indexes move at start

**What changes.** An index name is 1 to 33 characters of lowercase letters,
digits and `_`. The database layer now refuses any other table name rather
than rewriting it, and an index's tables are named after it
(`impresspress__vector__{name}_meta` and its siblings), so an uppercase name
(`Docs`) can no longer be created, and a name longer than 33 characters would
give a table name longer than the 63 bytes PostgreSQL keeps.

**Your data.** Nothing to run. Each time the vector block starts, it moves every
index whose name has an uppercase letter to its lowercase name — the index's
tables, its entries and its keyword search (`vector.rename_index`, one
transaction per index on native SQLite and in the browser) — whether the
registry names it or only the vector store does. `Docs` becomes `docs` and
answers under that name with everything it held, and its registry row is
renamed with it. The move is logged at info level, and a start that finds
nothing to move does nothing.

**Two registry rows that differ only by case** (`Docs` beside `docs`) name one
index: SQLite compares table names without case, so the data exists once.
Rows that agree are duplicates, and the `Docs` row is removed. Rows that
disagree only on keyword search are told apart by the index itself, and the
row that matches it is kept under the lowercase name. Rows that disagree on
the model or the dimensions cannot be told apart — no vector store reports
them — so both rows are left, the index is not moved, and an error log names
both: delete the row that is wrong, and the next start moves the index. An
index that cannot be moved for any other reason is named in an error log and
tried again on the next start; the rest of the vector block keeps working.

**Until the move has run**, an index whose name has an uppercase letter makes
the vector admin's index list answer an error and cannot be opened, queried
or deleted. An index named with more than 33 characters cannot be opened,
queried or deleted under this release at all: delete it before upgrading.

### Config: your `.env` applies again, and one boot decides the ties

**What changes.** A `WAFER_RUN_SHARED__*` / `{ORG}__{BLOCK}__*` environment
variable used to be silently ignored from the second boot onward. It was seeded
with `INSERT OR IGNORE`, so it only ever landed on a virgin database; afterwards
a row existed, the insert was discarded, and nothing said so. From this release
the environment sets a key on every boot — **unless an admin has edited that key
through the admin UI**, in which case the stored row wins permanently and the
boot log says which key and why.

**The one-time upgrade boot.** Rows written before this release carry no record
of who wrote them, so an admin's settings-form edit and an earlier boot's env
seed look identical. On the first boot after upgrading, any key whose stored
value **differs** from a value you export is **kept as it is**, pinned, and
named in a WARN. Nothing is reverted, and no export is lost — it simply does not
apply until you say so. A key whose stored value already matches its export is
left alone silently.

**What to do.** Read the boot log. For each `NO EFFECT` line, decide which value
you want:

- *the environment's* — open **Admin → Settings → Variables**, find the key, and
  use **Reset to environment** (or `POST
  /b/admin/api/settings/{key}/reset-to-environment`), then restart. The export
  applies from then on, with no further intervention.
- *the stored one* — do nothing. The line stops once you remove the export.

**If the answer is "the environment, for all of them".** The upgrade boot pins
exactly the keys you had configured, so several keys is the ordinary case rather
than the rare one. **Reset all keys pinned at upgrade**, at the top of Admin →
Settings → Variables, releases every one of them in a single confirm, then one
restart. It is scoped to the keys *that boot* pinned and cannot touch a key an
admin edited in the UI — those stay, whether the edit was before the upgrade or
after it. The button only appears while at least one such key is pinned, and only
on a deployment that boots from a process environment, so on Cloudflare and in
the browser it is never shown.

After that boot the rule is simply: the environment sets a key until an admin
edits it in the UI.

**What this does not protect.** The upgrade boot can only resolve conflicts it
can actually see. This applies to changes made on a **block settings page**
(Products, Legal pages, User portal, Email, Auth) — a change made on **Admin →
Variables** records who made it and is protected outright, whatever your
deployment config says. Such a settings-page change is kept **only if, on that
boot, your deployment config exported that same key with a non-empty value that
differed from the stored one.** If any of those is not
true — the key is not in your config, or it is set to an empty value, or it is
set to the value already stored — the boot passes over it silently and the key
is ordinary from then on. **A later change to your deployment config then wins,
including over that pre-upgrade UI change.**

Concretely: you disabled OAuth in the UI, your compose file said nothing about
it at upgrade time, and months later you add
`WAFER_RUN_SHARED__ENABLE_OAUTH=true`. OAuth comes back on. Same for
`WAFER_RUN_SHARED__ALLOW_SIGNUP`.

The remedy is one action, and it is worth doing now rather than later:
**re-apply in the admin UI any setting you care about that you changed there
before upgrading.** That records it for good — an admin edit made *after* the
upgrade is always safe, whatever your deployment config says.

**Keys worth checking first**, because they decide who can get in:

- `WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_EMAIL` — read only on the first
  boot, to provision the admin together with the password. No sign-in grants
  a role from it (see "the bootstrap admin email grants nothing at sign-in"),
  so a stale value is not a back door; you may clear it once you have your
  admin account.
- `WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_PASSWORD` and
  `..._BOOTSTRAP_ADMIN_TOKEN` — plaintext credentials; a cleared one now stays
  cleared across a restart even with the export still present.
- `WAFER_RUN_SHARED__ALLOW_SIGNUP` and `WAFER_RUN_SHARED__ENABLE_OAUTH` — if you
  turned either off in the UI during an incident, it stays off.
- `WAFER_RUN_SHARED__ENVIRONMENT` — if this deployment first booted as
  `development` and your deployment config later said `production`, the stored
  value is the **less secure** one (session cookies without `Secure`, and a
  wildcard `Access-Control-Allow-Origin` on discovery documents). Reset this key
  to the environment before anything else.
- Block-scoped credentials such as `IMPRESSPRESS__PRODUCTS__STRIPE_SECRET_KEY` —
  if you rotated one in the UI and your deployment config still carries the old
  one, the rotated value is what is kept. Neither value is printed in the log;
  compare the stored one where you issued it.

**Break glass — if a pin locks you out.** Every route above needs a working admin
login, and the keys most able to deny you one are pinnable. The case to know
about: a deployment with no admin user yet, whose stored
`WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_EMAIL` / `..._PASSWORD` are wrong, and
whose corrected values are in the deployment config. The upgrade boot keeps the
stored pair, and `auth::bootstrap` creates the first admin from **those** — so
signing in to fix it needs the credentials you were replacing. They are still
in the database, in plaintext; read them there and sign in with them, then
change the password at **Account → Security**:

```sql
SELECT key, value FROM impresspress__admin__variables
 WHERE key IN ('WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_EMAIL',
               'WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_PASSWORD');
```

If the stored email is an address you do not control, the password change is
not enough: that admin's address counts as proven (see "the bootstrap email is
first-boot only" above), so the address's owner can sign in to it through any
OAuth provider that asserts the address. Before OAuth is on, grant `admin` to
an account at an address you control, sign in as it, delete or disable the
bootstrapped admin, and only then turn OAuth on.

Releasing the email key does not help here: once the admin exists, the
bootstrap values are never read again, and no sign-in grants admin from the
email.

Release any other key without logging in by writing the released marker
directly in the database (`impresspress__admin__variables`), then restarting:

```sql
UPDATE impresspress__admin__variables
   SET updated_by = 'released-to-environment'
 WHERE key = 'WAFER_RUN_SHARED__ENABLE_OAUTH';
```

`updated_by` is the whole mechanism, and `released-to-environment` is exactly
what the **Reset to environment** button writes. **Do not blank the column
instead.** An empty `updated_by` means "nothing has ever claimed this row",
which is the state the one-time upgrade pass looks for — so on a deployment that
has not recorded that pass yet, blanking the column can get the key pinned
straight back on the next boot, with no UI to tell you. The sentinel above reads
as "the environment owns this" and is correct either way.

Only native deployments can be in this position — Cloudflare and the browser
never seed from a process environment, so nothing there is ever pinned against
one.

**No migration.** Nothing to opt into, and the transition runs once per database
whether or not you pass `--run-migrations`. Cloudflare and browser deployments
are unaffected: neither seeds from a process environment, so neither has a tie
to break, and the **Reset to environment** control does not render there.

### Routing: the `/api` prefix is gone (Cloudflare deployments only)

**What changes.** A Cloudflare deployment used to accept an `/api`-prefixed
copy of every route: the Worker adapter stripped the prefix before dispatch, so
`POST /api/b/storage/api/buckets/photos/objects` reached the same handler as
`POST /b/storage/api/buckets/photos/objects`. That stripping is removed, and
`/api/...` now falls through to the SPA like any other unclaimed path.

**Why.** The prefix only ever worked on Cloudflare. The site-main flow's router
matches the path as received — `/`, `/b/**`, `/health`, `/openapi.json`,
`/.well-known/agent.json`, everything else to `wafer-run/web` — so on the
native and browser transports an `/api/...` request was served the SPA, and the
pipeline's own `/api` strip (which ran after routing) could never see one.
Neither strip was segment-bounded either: `/apiary/hives` became `ary/hives` on
every transport, and `/api/api/x` reached `/x` on Cloudflare and `/api/x`
elsewhere. One transport honouring a prefix the others do not is a routing
difference between deployments of the same app, which is worse than not having
the prefix.

**Who is affected.** Only a Cloudflare deployment with a client that calls
`/api/...` by hand. Nothing in this repository or in the TypeScript SDK does —
the SDK's README states there is no `/api/*` surface, and every block route
already carries its own `/b/<block>/api/...` path, which is untouched.

**What to do.** Drop the `/api` prefix from any such caller: `/api/b/x` →
`/b/x`. There is no migration and no config toggle.

Routing alone does not bring it back, either: adding `{ "path": "/api/**",
"block": "impresspress/router" }` to the flow's routes hands the router a
`req.resource` of `/api/b/x`, and `routing::route_to_block` matches prefixes
like `/b/storage/` against that string, so every such request answers 404. A
consumer who genuinely needs the prefix has to strip it before the router sees
it — a flow step of their own ahead of `wafer-run/router` that rewrites
`req.resource` — which is the piece this release removes.

### Files: bucket names are unique (migration 002) — upgrade with `--run-migrations`

**What changes.** A storage bucket's name is also its folder name in the object
store, and the `buckets` table had no unique index on it. A second user could
therefore create a bucket under a name someone else already held — every
backend's `create_folder` is idempotent, so nothing refused it — and the row
they got granted them read, overwrite and delete access to the first owner's
objects. Bucket names are now unique, and creating one that is taken answers
`409` with "A bucket with the name "…" already exists. Choose a different
name."

**The repair.** Migration `002_bucket_name_unique` deletes duplicate bucket rows
before creating the index, keeping the **earliest** row for each name (by
`created_at`, `id` as the tie-break). That is the access the later rows should
never have had; the folder and its objects stay with the one remaining owner,
and the object-metadata rows of whoever else uploaded into it are left alone —
those blobs are real and still charged to whoever uploaded them.

**Review your collisions before upgrading.** That last sentence has a
user-visible edge: an object the losing user uploaded stays in the winner's
bucket, so they lose access to their own file while their quota keeps being
charged for its bytes. In the case this fixes — a takeover — that is the
correct outcome. If a collision turns out to be two people who each meant to
have their own bucket, sort it out *before* you run the migration: have the
later user download what they need, or rename their bucket (create a new one
and re-upload), because afterwards only the winner can reach the folder.

**Upgrade with `--run-migrations`.** Without it the index is not created, and
the code half alone does not close the hole: the refusal comes from the
database, so a duplicate name is admitted exactly as before. The only signal is
the generic `schema drift; redeploy with --run-migrations to apply` warning each
boot logs for the files block.

**To see what will be deleted**, list the collisions from the admin SQL
explorer before upgrading. This runs on every backend — the per-owner rows come
back one per line rather than through a backend-specific aggregate
(SQLite/D1 has `GROUP_CONCAT`, Postgres has `string_agg`, and neither has the
other):

```sql
SELECT b.name, b.created_by, b.created_at, b.id
FROM impresspress__files__buckets AS b
WHERE EXISTS (
    SELECT 1 FROM impresspress__files__buckets AS other
    WHERE other.name = b.name AND other.id <> b.id
)
ORDER BY b.name, b.created_at, b.id;
```

The first row of each `name` group is the one that survives; the rest are what
the migration deletes.

### Files: uploaded objects download instead of rendering

**What changes.** `GET /b/storage/api/buckets/{bucket}/objects/{key}` and the
public share link `GET /b/storage/direct/{token}` serve bytes and a content type
an uploader chose, from the application's own origin. They now send
`X-Content-Type-Options: nosniff` on every object, and `Content-Disposition:
inline` only for types that cannot carry script — images (not SVG), audio,
video, PDF and plain text. Everything else, `text/html` and `image/svg+xml`
included, is served as an `attachment` with a sandbox `Content-Security-Policy`.

Image and PDF previews are unaffected. What changes for a user is that opening
an uploaded `.html` or `.svg` link downloads the file rather than displaying it.
**No migration.**

### Files: legacy share links (migration 003) — upgrade with `--run-migrations`

A public share link's token used to be a JWT, and the link handler verified
it before it read the share row — so a link stopped working when its JWT
aged out, whatever expiry its owner had picked. From this release a token
is opaque entropy addressing one row, and the row's `expires_at` is the
only thing that ends a link.

That matters on upgrade because the share dialog used to post its expiry
under a field name the server did not read, so almost every share created
through the UI has **no expiry on the row at all**. Reading those tokens as
opaque strings would make every one of those links live again —
permanently, and pointing at files whose owners believe the link is long
gone.

**The JWT's life changed once, so the repair has two arms.** Until
2026-05-14 the share JWT was signed for 365 days; SEC-055 shortened it to
30. Migration `003_legacy_share_token_expiry` gives a legacy row (a
JWT-shaped token, no expiry) 365 days from when it was minted if it
predates that change and 30 days if it does not — reproducing the lifetime
its token actually imposed. A link that is dead today stays dead; a link
minted in the one-year era and still working keeps working to its original
date.

The cutoff is the instant the code changed, not the instant your deployment
adopted it. If you upgraded past 2026-05-14 some time later, shares minted
in that gap really ran the one-year code and will be given 30 days here —
i.e. they expire. That arm errs toward "a dead link stays dead"; re-share
the file if one of them mattered.

**Upgrade with `--run-migrations`.** The code half refuses to serve a share
row that records no end, so without the migration every historical share
link answers "Share link is unavailable" — an outage for every link your
users have already sent, not a leak. The migration is what gives each of
them its correct remaining life back. Until it runs, the only other signal
is the generic `schema drift; redeploy with --run-migrations to apply`
warning each boot logs for the files block.

### Files: every share link now expires

**What changes.** A public share link is an unauthenticated bearer
credential: it is pasted into a chat or a document and never looked at
again. From this release every one of them has an end. The share dialog no
longer offers "Never", and a `POST /b/cloudstorage/shares` that names no
`expires_in_hours` gets the configured maximum rather than an unexpiring
link. A share row that somehow carries no expiry — an import, a restore, a
hand-written row — is refused by the public link rather than served.

**The maximum is yours to set.** `IMPRESSPRESS__FILES__MAX_SHARE_EXPIRY_HOURS`
(Admin → Settings → Variables) defaults to `8760` — one year, the ceiling
explicitly-supplied expiries were already held to. It is read per request,
so raising it for a deployment that genuinely needs long-lived public links
takes effect without a redeploy, and lowering it binds the next share
immediately. Links already issued keep the expiry they were given. An
expiry longer than the maximum is refused with a 400, as before.

**Who is affected.** Anyone who picked "Never" in the share dialog: those
links now get the configured maximum instead. Existing links are unchanged
by this — what bounds them is the repair above, which reproduces the
lifetime their token already had.

### Files: the file-count quota is per bucket, both caps are exact, and `reset_period_days` is gone

**The file-count cap is per bucket, as its name says.** `max_files_per_bucket`
(default `10000`, shown as "Max Files/Bucket" on the storage admin's Quotas tab)
used to be checked against a user's files summed over **all** their buckets,
so filling one bucket blocked uploads everywhere. It is now checked against
the files that user holds in the bucket being uploaded to. This **loosens**
enforcement: a user with several buckets can now store up to
`max_files_per_bucket` files in each. Nothing caps how many files a user holds
across buckets: `max_storage_bytes` is still over everything a user stores,
but it counts bytes, not files, so it bounds that total only by size. No
migration is involved.

**Both caps are exact.** An upload is held to `max_storage_bytes` and
`max_files_per_bucket` by the write that reserves it, as one atomic step, so
uploads running at the same time can no longer each pass against the same
usage and together exceed a cap. A refused upload answers as before: a 400
with `Storage quota exceeded` or `File count limit reached for this bucket
(max N)`. One case still leaves a user over `max_storage_bytes`: an admin's
upload replaces one of their objects, they use the room that frees, and the
admin's upload then fails — their object is put back, and their next upload
is refused until they are under the cap again.

**`reset_period_days` is removed — a breaking change for API clients.** It
was stored and published, but nothing ever enforced a reset period. It is no
longer in `GET /b/cloudstorage/quota`, `GET /b/cloudstorage/admin/quotas` or
the `PATCH /b/cloudstorage/admin/quotas/{id}` response, and a PATCH that names
it is refused with a 400 (`Unknown quota field`) instead of being stored. The
SDK's `getQuota()` type no longer has it. Drop the field from anything that
sends or reads it. The database column is left in place, unused; there is
nothing to do about it.

### Files: an upload's claim on a key is exact (migration 004) — upgrade with `--run-migrations`

**What changes.** An upload claims its `(bucket, key)` row before it stores
the bytes, and a replacement takes over the existing row. That take-over was
conditional on the row's `updated_at` timestamp, so two uploads of one key
whose stamps landed in the same millisecond (or on two Workers isolates whose
clocks disagreed) could both take the row: one row describing one upload while
the blob held the other. Migration `004_object_claim_id` adds a nullable
`claim_id` column to `impresspress__files__objects`; each reservation writes a
random token there, and the take-over, the completion and the rollback of a
failed upload each act only on the reservation the row still carries.
While a rollout is part-way, isolates still running the previous release take
rows over on the old `updated_at` check and leave `claim_id` unchanged, so the
token check cannot catch those take-overs; the gap is transient and closes once
every isolate runs this release.

**When the object is deleted mid-upload.** An upload whose object or bucket is
deleted while its bytes are being stored now answers `409` saying so (not that
another upload took the key), and the bytes it stored are deleted rather than
left recorded and charged nowhere.

**A retry after "Upload stored but could not be recorded" says what holds the
key.** Such an upload leaves its reservation in place for up to an hour, and
the user's retry used to be told "Another upload of this key is in progress".
It now answers `409` with "Your earlier upload of this key, started at …, has
not been recorded", saying when the key is released. The key is still held
for that hour: the row cannot tell a failed upload from one still running.

**Re-running the files migrations is safe for live data.** Adding 004 changes
the hash of the files block's migration set, so the next `--run-migrations`
boot (on Cloudflare, the first deploy of this release) re-runs **all** of them, 001 onwards, over
the existing tables — the way a new auth migration re-runs the auth set. For
files nothing is dropped and nothing live changes: 001 is `CREATE … IF NOT
EXISTS` throughout, 002's duplicate-bucket `DELETE` finds nothing once its
unique index exists, 003 only touches legacy share rows with no expiry, which
its first run already dated, and 004 is an `ADD COLUMN` that PostgreSQL skips
(`IF NOT EXISTS`) and SQLite/D1 answers with a duplicate-column error the
runner treats as done. Share links, buckets, stored objects and uploads in
flight come through byte-identical — pinned on SQLite by `replay_tests` and on
PostgreSQL by the CI step that replays the set over seeded rows. Existing rows
keep a `NULL` `claim_id`, which a take-over matches as it matches a token;
nothing is backfilled, and nobody is signed out.

**Without the migration.** Cloudflare deploys always run it. A native
deployment that skips `--run-migrations` logs the generic `schema drift;
redeploy with --run-migrations to apply` warning for the files block on each
boot. On that release an upload of a new key still worked there and added the
column (strict schema was off by default on native). Replacing an object
answered `500` until the column existed — the take-over checks the row's
`claim_id`, and a condition never adds a column. Since strict schema became
the only behaviour (see "wafer-run 1272fd63" above), every upload fails on the
missing column until the migration runs, and every target runs it before it
serves.

### Files: each upload stores its bytes under a key of its own (migration 005) — upgrade with `--run-migrations`

**What was wrong.** Every upload wrote its bytes at the object key, so every
upload of one key wrote the same blob. The claim token (migration 004) kept the
metadata row exact, but not the bytes: an upload whose reservation outlived its
hour and was taken over could still store its bytes after the upload that took
over had finished — and overwrite them. That upload's row, complete and
describing its own upload, then served the first upload's content to everyone
who can read the file.

**What changes.** Each upload stores its bytes under a storage key derived from
the object key and its reservation (`reports/{claim}~q3.pdf` for
`reports/q3.pdf`), and migration `005_object_blob_key` adds a nullable
`blob_key` column to `impresspress__files__objects` naming the blob the row
serves. Downloads, share links and `GET /b/storage/api/buckets/{name}/objects`
resolve an object's bytes through its row. A replacement deletes the blob it
supersedes only after the row points at the new one; an upload that lost its
key, or whose object was deleted, deletes only its own blob. The hourly-TTL
sweep of abandoned uploads now deletes their blobs as well as their rows.

**Existing objects.** Nothing is copied or rewritten. Rows from before 005 keep
a `NULL` `blob_key`, which means their bytes are at the object key — where they
are — and they are served from there until a replacement supersedes them.

**Visible differences.**
- The object listing reads the metadata rows instead of listing storage. It
  names the same object keys, now includes uploads still in flight (as the
  object browser page already did), and its `prefix` filter follows the
  database's `LIKE`: case-insensitive for ASCII on SQLite and D1,
  case-sensitive on PostgreSQL.
- An upload that loses its key to another upload answers `409` "Another upload
  now holds this key, so this upload was not recorded; retry" (it used to say
  it "took too long", which was false when the object had been deleted and the
  key claimed again).
- A blob in storage that no row names is no longer downloadable by its key.
  Such blobs were already charged to nobody and absent from the object browser.

**Re-running the files migrations is safe for live data.** Adding 005 changes
the hash of the files block's migration set, so the next `--run-migrations`
boot (on Cloudflare, the first deploy of this release) re-runs **all** of them,
001 onwards, over the existing tables. As for 004, nothing is dropped and no
live row changes: 005 is an `ADD COLUMN` that PostgreSQL skips (`IF NOT
EXISTS`) and SQLite/D1 answer with a duplicate-column error the runner treats
as done. Pinned on SQLite by `replay_tests` and on PostgreSQL by the CI step
that replays the set over seeded rows. Nobody is signed out; files migrations
touch no auth table.

**Without the migration, and during a rollout.** As for 004: on that release a
native deployment added the column on the first upload; since strict schema
became the only behaviour every upload fails until 005 runs, and every target
runs it before it serves. While a rollout is part-way, an isolate still
on the previous release writes a replacement's bytes at the object key and
leaves `blob_key` as it was, so that row keeps serving the blob it named before
rather than the replacement, until the next upload of the key. The bytes that
isolate wrote at the object key are deleted when the object is next replaced,
deleted or swept; the gap closes once every isolate runs this release.

**Blobs that are logged, not reclaimed.** An upload whose bytes were stored but
whose row could not be recorded, and whose reservation another upload has since
taken over, leaves a blob no row names; the sweep cannot find it without
listing storage. It is logged at error level ("upload stored but not recorded")
with its blob key, as is any blob whose delete fails after its row is gone.

### Products: `PLATFORM_COUNTRY` no longer defaults to `US` — set it if you ship

**What changes.** `IMPRESSPRESS__PRODUCTS__PLATFORM_COUNTRY` now has one
default, and it is the empty one its setting has always declared. Checkout and
Payment Links used to default it to `US`, and to fall back to `US` for a value
they could not read, while seller onboarding defaulted it to empty and refused
an unreadable value. There is now one reader, and blank means "not configured"
everywhere.

**Who is affected.** Only a deployment that (a) has never set
`IMPRESSPRESS__PRODUCTS__PLATFORM_COUNTRY`, and (b) sells an offer whose
"collect shipping address" is on and whose "allowed shipping countries" list is
empty. Until now that combination silently produced a Checkout that would
accept a United States address and nothing else — including for a platform
that is not in the United States. It now refuses the checkout with
`this offer collects a shipping address but names no allowed countries`, and
the refusal is recorded against the order so it shows up in the seller
dashboard's recent failures.

Offers that list their own allowed shipping countries are unaffected; that
list always won and still does. Offers that do not collect a shipping address
are unaffected. Seller onboarding is unaffected: it already treated blank as
"no country" and let Stripe infer it.

**What to set.** In Admin → Settings → Products, set **Platform country** to
your platform's two-letter country code (for example `NZ`), or list the
countries you ship to on each offer. A value that is not two ASCII letters is
now an error rather than a silent `US`, so fix any typo there at the same time.

Related, and not behaviour-changing for a valid configuration:
`IMPRESSPRESS__PRODUCTS__SELLER_APPLICATION_FEE_BPS` is now refused rather than
read as `0` when it is not a whole number of basis points between 0 and 10000.
A deployment whose fee is currently unreadable has been taking **no** platform
fee on connected-account sales; after this release those sales refuse until the
value is corrected.

### Products: every seller pays the current platform fee — check your sellers before upgrading

**What changes.** A seller used to keep the platform application fee
(`IMPRESSPRESS__PRODUCTS__SELLER_APPLICATION_FEE_BPS`) that was in force the
day they started Stripe onboarding. It was stored on their seller account and
nothing ever changed it. A seller onboarded while the fee was `0` was the one
exception: they were charged whatever the platform fee was at the time of each
sale, while their seller pages showed `0.00%`. From this release there is one
fee. Every seller's **new** Checkout Sessions and **newly created** Payment
Links carry the current platform fee, and every seller page, the seller API and
the admin seller pages show that same number. Per-seller rates are not
supported.

**Who is affected.** Sellers onboarded at a non-zero fee that differs from
today's platform fee. They were charged their onboarding rate. After the
upgrade they are charged the current rate. Sellers onboarded at `0`, or at
exactly today's fee, are charged what they were charged before; only the fee
their pages show changes.

**What does not change.** Anything Stripe already holds keeps the fee it was
created with. An existing Payment Link is reused as it is, because its fee is
not part of what identifies it. An existing subscription renews with the
`application_fee_percent` it was created with. Orders already placed are not
touched.

**Find the affected sellers before upgrading.** The stored per-seller fee is
still in the table (it is no longer read), so this read-only query works from
the admin SQL explorer on SQLite, Cloudflare D1 and PostgreSQL alike. Replace
`500` with your current `SELLER_APPLICATION_FEE_BPS`:

```sql
SELECT id, user_id, status, fee_basis_points
FROM impresspress__products__seller_accounts
WHERE fee_basis_points <> 0
  AND fee_basis_points <> 500
ORDER BY fee_basis_points, user_id;
```

Every row returned is a seller whose new checkouts and new Payment Links will
charge a different fee after the upgrade. `fee_basis_points` is the rate they
pay today.

**If you need to keep an old rate.** Set
`IMPRESSPRESS__PRODUCTS__SELLER_APPLICATION_FEE_BPS` to that rate before
upgrading. It then applies to every seller, since there is no per-seller
override. No migration is involved and no flag is needed.

### Products: `deleted_at` normalization (migration 020) — upgrade with `--run-migrations`

Product deletion is a soft delete, and `deleted_at` now carries a strict
two-value invariant: SQL NULL for a live product, an RFC3339 stamp for a
deleted one. The empty string is neither, and it now reads as **deleted**
everywhere — the public catalog, the storefront, the admin product list and
the per-seller product cap.

Earlier releases disagreed with themselves about `''`: the customer-facing
paths tested `!is_null && != ""`, so an empty string meant *live*, while the
list reads used `deleted_at IS NULL`. And `''` was reachable — until the
product handlers began refusing bodies that name an internally-owned column,
every create/update path forwarded the request body verbatim, so a client
sending `"deleted_at": ""` produced such a row.

Migration `020_normalize_blank_deleted_at` repairs those rows back to NULL.
**Upgrade with `--run-migrations`.** Without it the code half lands alone and
any affected product drops out of the catalog and the storefront with no admin
action; the only signal is the generic `schema drift; redeploy with
--run-migrations to apply` warning each boot logs for the products block.

### Products API: a canceled platform subscription reads `canceled` (migration 022) — upgrade with `--run-migrations`

**Wire change.** `GET /b/products/subscription` publishes the caller's
platform subscription, and a subscription ended by Stripe's
`customer.subscription.deleted` reported its status in the British spelling:

- before: `{"subscription": {"status": "cancelled", ...}}`
- after: `{"subscription": {"status": "canceled", ...}}`

`canceled` is Stripe's own spelling, and the one every other subscription
status in the products block already used — including an order's
`subscription_status`. No other value changes. The field is now described as an
enum in the OpenAPI document (`""`, `incomplete`, `incomplete_expired`,
`trialing`, `active`, `past_due`, `unpaid`, `paused`, `canceled`), so the
generated TypeScript type narrows from `string` to that union. A client that
compares against `"cancelled"` must compare against `"canceled"` instead.

Migration `022_canonical_subscription_status` rewrites the stored rows, so a
subscription canceled before the upgrade reads `canceled` too. **Upgrade with
`--run-migrations`.** The code no longer accepts the old spelling: until 022
runs, `GET /b/products/subscription` answers 500 for a user whose row still
holds `cancelled`, and a `customer.subscription.updated` or
`invoice.payment_failed` delivery for that subscription fails and is retried by
Stripe rather than applied. The migration only rewrites that
one value, so re-running it — the block replays its whole set whenever any of
its migrations changes — is harmless.

### Products API: internally-owned columns are now refused

The four product create/update endpoints (`POST`/`PATCH` under
`/b/products/api/admin/products` and `/b/products/api/products`) now answer
**400** naming any of `id`, `owner_kind`, `owner_id`, `created_by`,
`seller_account_id`, `approval_status`, `stripe_product_id`,
`current_version`, `submitted_at`, `published_at` and `deleted_at` that a
request body carries. Each of those columns has a dedicated writer that
maintains its invariants; none of them is a caller-supplied value on any tier
or verb.

**What each endpoint did before is not the same story, so check yours:**

- **Admin create** (`POST /b/products/api/admin/products`) forwarded the body
  to the database verbatim and applied its own defaults only for keys the
  body omitted. Every one of the eleven fields was **honoured**, `id`
  included — the database layer synthesizes a UUID only when `id` is absent.
  A seeding client that POSTs chosen ids has been getting those ids, and will
  now get a 400 for every such create. Drop `id` from the body and read the
  server-assigned one out of the response.
- **Seller create** (`POST /b/products/api/products`) overwrote `status`,
  `approval_status`, `owner_kind`, `owner_id` and `created_by` with its own
  values after parsing the body — those five were genuinely dropped, silently,
  behind a 200. The other six, `id` among them, were honoured.
- **Both PATCH paths** wrote every key in the body into the `UPDATE … SET`
  list, `id` included. That is the reason `id` is on the list at all: a
  `PATCH` body carrying one rewrote the product's primary key and orphaned
  every `line_items` / `offers` / `product_versions` / `entitlements` row
  pointing at it — and then the by-id re-read looked up an id that no longer
  existed and answered **"Product not found"**, so the caller was told the
  write had failed while the catalog had already been rewritten.

The admin and seller UIs send only caller-owned fields and are unaffected. An
API client that round-trips a whole product record back into a `PATCH` must
now send only the fields it is changing.

### Products: deleting a product is undoable

Deleting a product is now a soft delete: the row stays, with every
`line_items` / `offers` / `product_versions` / `entitlements` reference to it
intact, and only `deleted_at` changes. That is the point of the change — the
hard delete it replaces orphaned a completed order's line items.

Admin → Products has a **Deleted** tab listing those rows most-recently-
deleted first, with **Restore** on each. A deleted product is not editable
until it is restored.

Sellers get the same thing for their own products: **My Products** has the
same **Deleted** tab, showing only the caller's own deleted products, with
**Restore** (`POST /b/products/api/products/{id}/restore`) and **Close Stripe
surface** on each row. Both are scoped to the caller — another seller's
deleted product answers 404 on every path.

**Closing a deleted product's Stripe surface.** Soft delete touches nothing in
Stripe: a deleted product's Prices and Payment Links stay live in the connected
account and keep taking money, and deleting the product archives none of them.
Each row in a Deleted tab therefore also carries **Close Stripe surface**,
which opens a close-only manager for that product: archive its offers,
deactivate its payment links, nothing else. Use it *before* Restore if the
reason for the delete was that the product should stop selling — Restore puts
an active, approved product back into the public catalog immediately.

**Known gaps.**

- The close-only manager acts one offer and one link at a time. There is no
  "close everything" action, and nothing blocks Restore while a money surface
  is still open.
- A suspended seller cannot restore a deleted product, nor archive its offers
  or deactivate its payment links — those are all mutations a platform
  suspension stops (suspension already archives the seller's Stripe catalog).
  An administrator can do any of them on their behalf.

### Products: restoring a deleted product whose slug was taken

020 deliberately skips a row whose slug a live product of the same owner
already holds. Repairing it would violate migration 005's partial unique slug
index and abort the migration, which is unrecoverable in place: the hash never
gets stamped, so every later boot retries and re-fails, and on Cloudflare that
is a 500 on every request. A skipped row keeps its current half-state and stays
listed in the *deleted products* view (admin, or the owning seller's My
Products), where **Restore** is the remedy —
it reports the slug conflict in plain language instead of failing opaquely. To
find them:

```sql
SELECT id, owner_kind, owner_id, slug
FROM impresspress__products__products WHERE deleted_at = '';
```

Rename whichever product should not hold the slug, then restore. Re-running 020
is *not* the remedy: once applied, its hash is stamped and the migration
short-circuits for good.

### Branding: the built-in raster wordmark is gone — no action required

The bundled brand art is now a true pixel-art mark, and the long-form raster
wordmark (`impresspress-logo-long.png`) has been deleted along with its
`/b/static/impresspress-logo-long-{hash}.png` route. Brand text is text now:
`WAFER_RUN_SHARED__LOGO_URL` defaults to blank, and every surface that used to
show the wordmark — the sidebar, the auth cards and the userportal account
card — renders the square mark next to the app name instead.

**Why this needs a note.** Older releases declared that route's URL as
`LOGO_URL`'s *default*, and `seed_defaults` writes a declared default into the
`variables` table the first time it sees a key with no row. So an existing
deployment does not fall back to the new blank default: it holds a stored
`/b/static/impresspress-logo-long-{hash}.png`, pointing at a route this release
no longer serves. Left alone that is a silently broken image on every page.

**It repairs itself.** `seed_defaults` clears any `LOGO_URL` row still holding
that route back to blank, on the first boot after the upgrade, and logs a
warning naming the value it cleared. This deliberately does *not* ship as a
migration: migrations are gated on `--run-migrations` (see the top of this
section) and a broken logo gives an operator nothing to opt in *from*, whereas
`seed_defaults` runs on every boot's `Init` on all three targets. The match is
scoped to that one built-in route, so a white-labelled `LOGO_URL` of your own
is never touched.

**If you want a wordmark back,** set `WAFER_RUN_SHARED__LOGO_URL` to your own
image in Admin → Settings → Variables. It renders exactly as before.

**SDK (`@impresspress/sdk`):** `IMPRESSPRESS_ASSETS.logoLong` and
`static/logo_long.png` are removed — a breaking change for any consumer that
referenced them. `IMPRESSPRESS_ASSETS.logo` (the square mark) and
`favicon.ico` are unchanged in name and now carry the new art.

### Email: `WAFER_RUN_SHARED__SITE_URL` is gone, and mail is sent under your App name

**`WAFER_RUN_SHARED__SITE_URL` is no longer a setting.** Its only reader was a
`welcome` email template that nothing ever sent, and it defaulted to the
project's own marketing domain. Both are removed, along with the equally unsent
`payment_failed` template: `email.send_template` now knows `verification` and
`password_reset` only, and any other name is a 400 as an unknown template.

**What to do.** Nothing is required. A deployment that booted an earlier release
still holds a `WAFER_RUN_SHARED__SITE_URL` row in its variables table. It is
harmless — nothing reads it — and it is listed on Admin → Settings → Variables
like any other key no block declares, where you can delete it. Setting
`WAFER_RUN_SHARED__SITE_URL` anywhere now has no effect: native boot no longer
copies it from the environment into the variables table, and no code reads it
on any target.

**The default sender's display name is your App name.** With
`IMPRESSPRESS__EMAIL__MAILGUN_FROM` unset, mail used to go out as
`Impresspress <noreply@{your Mailgun domain}>` whatever the deployment was
called. It now carries `WAFER_RUN_SHARED__APP_NAME` — quoted, or RFC 2047
encoded when it is not plain ASCII — so recipients see the name you configured.
A `MAILGUN_FROM` you set yourself is sent unchanged, as before.

### Auth: OAuth sign-in now needs a *proven* address, and existing accounts have none

**What changes.** An OAuth identity may only join an existing local account when
both sides have proven the address: the provider asserts it is verified, and the
local row records who proved it. Before this release the callback matched on the
address alone, so anyone who could register `victim@example.com` with a password
— on a default install that is anyone, since `WAFER_RUN__AUTH__REQUIRE_VERIFICATION`
is off and the signup mails nothing — owned the account the victim's Google
sign-in landed in.

`users.email_verified` could not carry that decision. Signup writes it
`!REQUIRE_VERIFICATION`, so with verification off it means "this deployment does
not ask", not "somebody proved it". Migration 013 adds `email_verified_by`, which
names the act: `email_token` for a redeemed verification link, `oauth.<provider>`
for a provider that asserts verification.

**The upgrade consequence.** `email_verified_by` is **not backfilled**, and it
cannot be: a row that predates it may have been verified by a real mailed link or
may be a default-on-signup row, and backfilling would restore the takeover for
every squatted address. So on the first release that has it, **no existing
account can be linked to an OAuth provider** until its address is proven again.
Those users sign in with their passwords exactly as before, and the admin user
list still shows them as verified — that column is the policy flag and has not
changed meaning.

**What a user does about it.** Either, without an operator:

- **Ask for a verification link** — `POST /b/auth/api/resend-verification`, or
  the "resend" link on the verify page — and open it. Both the resend and the
  redemption key on `email_verified_by`, so an account the flag already calls
  verified is still offered a link and still records the proof when it redeems
  one.
- **Reset the password.** A redeemed reset link is mailbox proof of the same
  strength, so `POST /b/auth/api/reset-password` records it too.

Either one makes the account adoptable, permanently. There is nothing for an
operator to run, and no database edit is expected of anybody.

**A related nuisance, not a vulnerability.** A provider that asserts nothing
about the address it returns — Microsoft, whose `email` claim is a mutable tenant
attribute — can still create a local account holding *any* address, including the
one in `WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_EMAIL`. That account is a plain
user, as every sign-up is, and it is created unproven, so it cannot be adopted by
anyone; what it does is occupy the address, and the real owner then meets "an
account already uses this email address" when they try to link their own
provider.

Recovery is **reset, then unlink**, and it takes both halves:

1. **Reset the password** at `/b/auth/forgot-password`. The link goes to the
   address, so only its owner can complete this. They now have a password, and
   the reset records the address proof.
2. **Unlink the other provider** at **Account → Security → Linked accounts**.
   The reset does *not* do this: it revokes their refresh tokens, so they lose
   the session within the access-token lifetime
   (`WAFER_RUN__AUTH__ACCESS_TOKEN_LIFETIME_SECS`, 30 minutes by default) rather
   than at once — but their `provider_links` row survives, and signing in with
   that provider again would put them straight back into the account. Removing
   the link is what evicts them.

That second step is new in this release — before it, nothing anywhere in the
product could remove a provider link. The page refuses to remove an account's
last way in, so set a password (step 1) before unlinking the only link.

### Auth: stored OAuth provider tokens are cleared (migration 014), and the device list empties once

**What changes.** An OAuth sign-in used to store the provider's access token in
`wafer_run__auth__provider_links.access_token`, in the clear. That token is a
live bearer credential for the user's account at Google, GitHub or Microsoft,
usable there by anyone who reads it, and nothing in Impresspress ever read it
back. Sign-ins now write the column empty, and auth migration 014 empties every
existing row, including links nobody signs in through any more. The column
itself stays, empty, and the admin SQL explorer keeps refusing the table.

**Upgrade with `--run-migrations`** to clear the tokens already stored. A
Cloudflare deploy runs migrations through `/_deploy/init` and gets it without
doing anything. A native deployment that skips the flag keeps the old tokens in
the table, and logs the `schema drift` warning for `wafer-run/auth` on each
boot, until it runs.

**What the migration run also does: every device leaves the session list.**
Auth migrations are re-run as a set whenever any auth migration changes, and
migration 012 in that set drops and recreates `wafer_run__auth__sessions`. So
the run that applies 014 also empties that table. Nothing authenticates against
it: it feeds the device list at **Account → Sessions**. After the upgrade that
list is empty, and each device reappears when it next refreshes its tokens.
Until a device reappears, its user cannot revoke that one device from the list;
**changing the password** still signs every device out, because it revokes the
refresh tokens rather than reading the list.

**Correction: this release's note said "nobody is signed out", and that was
wrong.** The reason given was that refresh tokens live in a separate table —
and so they do, in `wafer_run__auth__tokens`, which migration 004 in the same
re-run set opened by dropping. So the 014 upgrade, and every earlier auth
schema change, signed every user out within one access-token lifetime. 004 no
longer drops the table (see the API-key expiry note below), so from this
release onward an auth schema change keeps refresh tokens.

### Auth: an API key's expiry is a timestamp, and broken ones are revoked (migration 015)

**What changes.** `POST /b/auth/api/api-keys` used to store the `expires_at`
string it was sent, exactly as sent, and the lookup on every request compared
that string to the clock as **text**. Text order is time order only within one
format and one offset, so two whole classes of value were read wrong:

- an offset — `2026-09-23T20:00:00+09:00` is 11:00 UTC, but it sorts after
  `2026-09-23T12:00:00Z`, so the key kept authenticating for eight hours after
  it had expired;
- anything that is not a timestamp — `never` sorts after every timestamp there
  will ever be, so a key minted with it **never expired**.

The endpoint now answers `400` for an `expires_at` it cannot read as RFC 3339,
and for one already in the past; it accepts any offset and stores the instant
as `YYYY-MM-DDTHH:MM:SSZ`. The lookup parses the stored value instead of
comparing it as text, and treats an expiry it cannot parse as **expired** — a
key whose end date cannot be read has no enforceable end. A key now expires
*at* the instant it names rather than one second after it.

**Some existing keys stop working the moment you deploy, migrations or not.**
The parsing lookup is in the code half, so it applies immediately. Every stored
expiry that is not RFC 3339 is now read as expired, and RFC 3339 **requires a
UTC offset**. That includes shapes that look perfectly reasonable and that a
browser produces by default:

- `2027-01-31` — what `<input type="date">` posts;
- `2027-01-31T09:00` — what `<input type="datetime-local">` posts;
- `2027-01-31T09:00:00` — a timestamp with the offset left off;
- `2027-01-31T09:00:00+0900` — an ISO 8601 basic-form offset (no colon).

A key carrying any of these stops authenticating at once, **possibly months
before the date it names**. If you integrated against this endpoint with a date
picker, assume your keys are affected and reissue them with an explicit offset
(`2027-01-31T09:00:00Z`). Keys with no expiry at all are unaffected.

**Upgrade with `--run-migrations`** to make the column say so. Migration 015
respells a UTC expiry (`Z`, `z`, `+00:00`, `-00:00`, a space separator) as
`YYYY-MM-DDTHH:MM:SSZ` without moving the instant, and **revokes** every key
whose stored expiry the lookup cannot read, so the admin API-keys tab shows a
revoked key rather than one that quietly stopped working. The revoked set is
exactly the set the lookup refuses: all four shapes above, anything that is not
a timestamp at all, and timestamp-shaped values that name no instant — a day
the month does not have (`2026-02-31`, 29 February outside a leap year), a
field out of range (`T25:00:00Z`, a minute past 59, a second past 60 — 60
is a leap second and is read — an offset past `23:59`), a fraction with no offset after
it (`T12:00:00.5`), or anything trailing the offset. The stored text is left as
it was found on those rows: it is the only record of why the key was revoked.
Keys with no expiry are untouched. A sub-second fraction and a non-zero offset
are left as they stand: both are read correctly, and respelling either needs
arithmetic the migration deliberately does not do.

**Deploying this keeps everyone signed in; the device list empties.** Adding
migration 015 changes the auth block's SQL hash, so the migration run re-runs
the whole auth set. Migration 004 in that set used to open with `DROP TABLE IF
EXISTS wafer_run__auth__tokens`, the refresh-token table, and a refresh with no
stored row is refused — which is how every earlier auth schema change signed
every user out (see the correction in the migration-014 note above). This
release removes that DROP, and the set a migration run applies is the one
compiled into the binary doing the run, so this run already executes the 004
without it: refresh tokens, accounts, passwords, OAuth links and API keys all
survive. What does not is the session/device list at **Account → Sessions**:
migration 012 in the same set drops and recreates it, and it refills as each
device next refreshes its tokens.

### Auth: the OAuth start is rate-limited per IP, in a bucket of its own

**What changes.** `GET /b/auth/oauth/login` writes a PKCE state row on every
request, and it used to spend no rate-limit bucket at all. It now spends its own
IP-keyed bucket, `oauth_start`: **30 starts per 60 seconds per client address**
by default. It does not share the `auth` bucket that login, signup and the
password-reset endpoints spend, so a burst of OAuth starts cannot lock anyone
out of a password login, and loosening the one does not loosen the other.

**Who has to act.** A deployment that raised or disabled
`WAFER_RUN_SHARED__RATE_LIMIT_AUTH` — typically because many users share one
egress address (an office NAT, a campus, a proxy that does not forward the
client IP) — gets none of that headroom on the OAuth start: it is capped at the
30/60 default from the first request after the deploy, and users behind that
address see `429` on the provider buttons. Set the bucket by its own key:

```
WAFER_RUN_SHARED__RATE_LIMIT_OAUTH_START=300/60   # requests/seconds; 0 disables
```

Like every `WAFER_RUN_SHARED__RATE_LIMIT_*` category it is set by key — process
environment or the `variables` table — and no `ConfigVar` declares it, so it
does not appear as a field on any admin settings page. No migration is involved.

### Auth: `SESSION_LIFETIME_DAYS` must be a whole number from 1 to 3650

**What changes.** `WAFER_RUN_SHARED__AUTH__SESSION_LIFETIME_DAYS` is now
checked. Before this release, any positive number was accepted. A value above
about 95,000,000 crashed the native server on every login. A value of `0`, a
non-number such as `abc`, or a padded value such as ` 7` was quietly read as the
default of 7 days. From this release:

- The admin Variables page, the settings API and `CONFIG_SET` refuse any value
  outside 1–3650 with a 400.
- The boot seeders do not store an environment export that fails this rule.
  The boot log names it at ERROR ("refusing to seed this config key from the
  environment"), and the stored value, or else the default, stays in effect.
- A value **already stored** outside the range is refused when it is read.
  Login, signup, refresh, bootstrap redemption and the OAuth callback then
  answer with a 500 that names the key. The request that fails does not use up
  the refresh token, bootstrap token or OAuth state it presented, so sessions
  resume once the value is corrected.

**What to check before upgrading.** Look at the stored value (Admin → Settings →
Variables). If it is not a whole number from 1 to 3650, set a valid one before
you upgrade. After upgrading with a bad stored value, nobody can sign in or
refresh until it is fixed. The fix depends on who owns the row:

- *The environment owns the row* (no admin ever edited it). Export a valid value
  and restart; the boot replaces the row.
- *An admin edited the row.* Correct it on the Variables page from a session
  that is still signed in. If no session is left, the stored row has to be
  edited directly in the database.

### Auth: a refused database call is a 403, not a 500

**What changes.** When WRAP refused one of the auth routes' database calls — a
deployment missing the grant a table needs, or a row guard — the route answered
`500 Internal server error (ref: …)`, the same as an outage. It now answers
`403` (`Access denied`), and a quota the service enforces answers `429`, as every
other block already did. The auth settings and organizations pages answer the
same statuses as a styled page. A genuine fault is still the `500` with a
correlation id.

**Who has to act.** Only an alert or a client that treats a `5xx` from
`/b/auth/*` as the one sign of a misconfigured deployment: a missing grant now
shows up as `403`, and the server log line reads `database access denied`. A
signed-in client that sees `403` from `/b/auth/api/refresh` or `/b/auth/api/me`
should not treat it as a sign-out — the credential is intact; the deployment
refused the read. No migration is involved.

### LLM: a provider can name its token-budget field (migration 002)

**What changes.** Which field carries the output-token budget in a chat request
used to follow the provider's protocol and nothing else: `open_ai` sent
`max_completion_tokens`, `open_ai_compatible` sent `max_tokens`. That is right
for every endpoint but one. Azure OpenAI is configured as
`open_ai_compatible`, and its *reasoning* deployments accept only
`max_completion_tokens` — so that operator had no reachable configuration and
every chat turn came back `400`. Providers now carry an optional
**Token budget field**, on the form and on
`POST`/`PATCH /b/llm/api/providers`, which overrides the protocol's spelling.

**Nothing changes for existing providers.** The column is nullable and empty
means "follow the protocol", which is what every configured provider was
already doing. There is no backfill.

**The provider table has no edit form**, only add / discover / delete, so the
new field is reachable from the admin page when you *create* a provider. An
Azure provider that already exists is changed through
`PATCH /b/llm/api/providers/{id}` (or by re-creating it) until an edit form
exists.

**One admin-API change to know about if you script against it.** On
`PATCH /b/llm/api/providers/{id}`, sending `"key_var": null` used to be
accepted and do nothing; it now clears the variable, the same as the empty
string already did and the same as `"max_tokens_field": null` does. Omitting
the key still leaves the stored value alone.

**Upgrade with `--run-migrations`** to add the column. Cloudflare deploys run
the block's migrations through `/_deploy/init` on every deploy, so a Cloudflare
deployment gets it without doing anything. A native deployment that skips the
flag logs the generic `schema drift; redeploy with --run-migrations to apply`
warning for the llm block on each boot; on that release providers kept
working, because a native deployment then added the column on the first
provider write. Since strict schema became the only behaviour (see "wafer-run
1272fd63" above), a provider create or edit fails on the missing column until
the migration runs, and every target runs it before it serves.

### Admin: a user holds each role once (migration 004), and deleting a role revokes it

**What changes.** Role grants (`impresspress__admin__user_roles`) are now unique
per user and role, on every deployment the migration reaches (see the last
paragraph). Before, two logins of the bootstrap-admin address at the same
moment could each grant `admin`, leaving two identical rows — and revoking the
role then deleted one of them, reported success, and left the user an admin
through the other. Deleting a role also left every grant of it in place: its
name kept appearing in the tokens its former holders were issued, and creating
a role of the same name later handed it straight back to them. Deleting a role
now revokes it from everyone who held it and invalidates the access tokens
issued to them while they had it, and the audit row names the role and how many
grants went with it.

**One admin-API change.** `POST /b/admin/api/iam/user-roles` now grants only a
role that exists: a role name with no definition answers `400` ("No role named
… exists. Create the role first.") instead of writing a grant. Create the role
on the Roles tab first if you script against this endpoint.

**The repair deletes rows.** Migration `004_user_roles_unique` deletes
duplicate grant rows before creating the index, keeping **one** row for each
user and role — the least by `created_at`, then `id`, in the database's text
ordering (the earliest, on SQLite; on Postgres under a non-`C` collation the
order is the locale's, which need not be chronological). Which twin survives
does not matter: every row it deletes repeats a grant the kept row still
makes, so nobody gains or loses a role — what goes is the extra row a revoke
could miss.

**Data snapshots.** A `/b/dev` data snapshot exported before this release can
repeat a grant too. Importing it keeps one row per user and role, by the same
rule, rather than failing on the new index.

**Roles you deleted before upgrading are still granted.** The migration does
not touch grants that name a role which no longer exists. To find them, run this
from the admin SQL explorer:

```sql
SELECT ur.user_id, ur.role, ur.id
FROM impresspress__admin__user_roles AS ur
WHERE NOT EXISTS (
    SELECT 1 FROM impresspress__admin__roles AS r WHERE r.name = ur.role
)
ORDER BY ur.role, ur.user_id;
```

and revoke each one with `DELETE /b/admin/api/iam/user-roles/{id}` — or
re-create the role on the Roles tab and delete it again, which now revokes all
of them at once.

**No flag is needed to apply it.** A native deployment runs the admin block's
schema files before every boot, and a Cloudflare deploy runs every block's
migrations through `/_deploy/init`, so the repair and the index are in place on
the first boot or deploy of this release. A native deployment that does not
pass `--run-migrations` still logs the generic `schema drift` warning for the
admin block until it does once; that warning is about the recorded hash, not
the schema.

**Browser installs get it on their next boot.** A browser install applies a
changed migration on the first boot of the bundle that carries it (see
"Browser: migrations run once per change" above), so the repair and the index
land there too. The role-delete revocation and the assign-endpoint check do
not depend on the index and apply everywhere.

### API: a duplicate names the field that is taken

**What changes.** A write refused because a unique value is taken still answers
`409` with `"error":"AlreadyExists"`, but its `message` now names the record,
the field and the value in one wording on every route: `A <record> with the
<field> "<value>" already exists. Choose a different <field>.` Routes that
used to say only "A record with the same key already exists" — LLM provider
create and update (`name`), product create and update on both the admin and
the seller API (`slug`), checkout preset create and update (`slug`), and
ticket type create (`key`) — now say which value is taken; roles,
permissions, variables and buckets, which already named it, now use the same
sentence. Restoring a product whose slug another live product took says so
the same way, followed by "Rename or delete that product, then restore this
one." A client that matched on the old message text must match on the `409`
status or the `AlreadyExists` code instead.

## Pre-Release Checklist

Before tagging a release, verify:

- [ ] `main` branch CI is green (check the [Actions tab](../../actions))
- [ ] Cross-platform builds pass (the `CI Main` workflow runs on every push to `main`)
- [ ] Update `version` in `Cargo.toml` workspace section to match the intended release
- [ ] Write the text of the release's page, `docs/releases/<tag>.md`, for people
      who have never seen the program. The release workflow stops without it
- [ ] **Run the release workflow as a dry run and see it green** (below)
- [ ] No known critical bugs (check [open issues](../../issues))
- [ ] Test the binary locally:
  ```bash
  cargo build -p impresspress --profile release-native
  ./target/release-native/impresspress --version
  ./target/release-native/impresspress
  ```
  `--version` has to print the version you are about to tag:
  `impresspress 0.2.0` for the tag `v0.2.0`.
- [ ] If this release changes config variables or CLI flags, update the docs
- [ ] If this release ships a migration that repairs existing data or changes
      what users see (any auth migration signs everyone out), add an entry to
      [Upgrade Notes](#upgrade-notes): every target applies it on upgrade

## Dry run — the pre-flight step

```bash
# Run everything the release does except creating the release.
gh workflow run release.yml --ref main -f dry_run=true

# Watch it.
gh run list --workflow=release.yml --limit 1
gh run watch <run-id>
```

A dry run executes, for real:

1. **`verify-tag`** — reads `version` from `Cargo.toml`'s `[workspace.package]`
   table and prints the tag you must push (`v<version>`). On a branch there is
   no tag to compare, so it reports the expected one; on a tag it fails the run
   if the two disagree. On both it fails the run when the release's text,
   `docs/releases/<tag>.md`, is missing or empty.
2. **`build-wasm`** — the `impresspress-web` wasm, via the same
   `build-wasm.yml` every CI run uses.
3. **`build`** — all five cross-compile targets, packaged as `.tar.gz`/`.zip`
   and uploaded as run artifacts, which GitHub keeps for 90 days. To try one:
   `gh run download <run-id> -n impresspress-linux-amd64`.
4. **`start`** — each package on a machine of its kind, unpacked in an empty
   folder and started twice: as the whole program, and with `impresspress site`
   as a site in a new folder. Each has the pages that belong to it, and not those
   of the other. The Intel program for macOS runs with Rosetta there.

It does **not** run `publish`, so no draft, no GitHub Release and no tag is created.
A skipped `publish` does not turn a red run green: a run's conclusion is
failure if any job failed, whatever was skipped afterwards.

Dispatching a branch requires `dry_run: true`; a non-dry-run dispatch must
target a tag, because `gh release create --verify-tag` has nothing to verify
otherwise.

### When a Mac job gets no machine

GitHub is short of Mac machines at times. A Mac job then ends "cancelled" after
15 minutes, with "The job was not acquired by Runner of type hosted", and in a
release `publish` does not run, because it waits for every job before it. When
the other jobs have ended, take the same run further:

```bash
gh run rerun <run-id> --failed
```

That runs only what is missing and keeps the packages that are there. When a
build is missing, it works for one day: a build starts from the run's
`impresspress-web-pkg`, which GitHub keeps no longer than that. Later,
`gh run rerun <run-id>` builds everything again.

## Creating a Release

```bash
# 1. Make sure you're on main and up to date
git checkout main
git pull

# 2. Dry-run first (see above).
gh workflow run release.yml --ref main -f dry_run=true

# 3. Tag the release. The tag MUST be `v` + the workspace version in
#    Cargo.toml, or the `verify-tag` job fails the run before anything builds.
git tag v0.2.0

# 4. Push the tag — this triggers the release workflow, which ends with a draft
git push origin v0.2.0
```

The [Release workflow](../../actions/workflows/release.yml) does this:
1. Check the tag against `Cargo.toml`'s workspace version, and that
   `docs/releases/<tag>.md` has text, and stop if either is wrong
2. Build binaries for all 5 platforms (Linux amd64/arm64, macOS amd64/arm64, Windows amd64)
3. Start each of them on a machine of its kind, alone and with the word `site`, and stop
   if one does not serve what it should
4. Make a **draft** (`gh release create --draft --verify-tag`, so the tag must
   already exist — the command will not invent one) with the five packages and
   the text of `docs/releases/<tag>.md`. A draft has no public page: only people
   who can write to this repository see it, on the [Releases page](../../releases)

If step 4 fails, delete the draft it may have left, which
can lack some of the packages, and run it again:

```bash
gh release delete v0.2.0          # the draft; the tag stays
gh run rerun <run-id> --failed
```

Step 2's artifacts are still attached to that run, so nothing rebuilds. While the
tag has a draft the job stops: with two drafts of one tag, the command that
publishes could take the wrong one. GitHub re-runs a run for 30 days. After that,
`gh workflow run release.yml --ref v0.2.0 -f dry_run=false` starts a new one,
which rebuilds all five targets. Either way, do not retag.

## After Release

The run leaves a draft, which only the maintainers see. The tag is public, and so
is the page of the run: it lists the packages, and anyone signed in to GitHub can
download them there for 90 days. Look at the draft first:

- [ ] `gh release view v0.2.0` says it is a draft and lists all 5 packages
- [ ] Download and smoke-test at least one:
      `gh release download v0.2.0 --pattern impresspress-linux-amd64.tar.gz`
- [ ] Read its text once more. To change it, change the file and run
      `gh release edit v0.2.0 --notes-file docs/releases/v0.2.0.md`, which
      leaves it a draft

Then publish it. The download links on impresspress.org are
`releases/latest/download/…`, so the release has to be the one labelled "Latest":

```bash
gh release edit v0.2.0 --draft=false --latest
```

- [ ] A link of impresspress.org downloads this version:
      `curl -L https://github.com/impresspress/impresspress/releases/latest/download/impresspress-linux-amd64.tar.gz | tar xz`
- [ ] Announce in relevant channels if this is a notable release

## Hotfix Process

Branch protection prevents pushing directly to `main` — hotfixes follow the same PR flow:

The tag must equal `v` + `Cargo.toml`'s `[workspace.package] version`, and the
release needs its text in `docs/releases/`, so both are part of the hotfix PR,
not an afterthought — `verify-tag` fails the run otherwise, before anything
builds.

```bash
# 1. Create a hotfix branch
git checkout main && git pull
git checkout -b hotfix/v0.2.1

# 2. Fix the bug, bump [workspace.package] version to 0.2.1 in Cargo.toml AND
#    write docs/releases/<tag>.md, then commit and push all three together
git push -u origin hotfix/v0.2.1

# 3. Open a PR — CI must pass, 1 approval required
gh pr create --title "fix: critical bug description"

# 4. After merge, tag the patch release — v + the version just landed
git checkout main && git pull
git tag v0.2.1
git push origin v0.2.1

# 5. Look at the draft and publish it (see "After Release")
```

## Undoing a Release

If a release was tagged by mistake or contains a critical issue, delete the
release first and its tag after it. This does both, for a draft and for a
published release, and deletes your local tag too:

```bash
gh release delete v0.2.0 --cleanup-tag
```

Do not start with the tag. A draft whose tag is gone can still be published, and
GitHub then makes the tag anew at whatever `main` is by then, under packages
that were built from another commit.

Only when the run stopped before it made a draft (`gh release view v0.2.0` says
`release not found`) is there no release to delete, and the command above does
nothing. Then delete the tag itself, locally and on GitHub:

```bash
git tag -d v0.2.0
git push origin --delete v0.2.0
```

If the release was public, users who already downloaded the binary still have it,
and the download links on impresspress.org need another release to lead to: give
the one before it the label back with `gh release edit <its tag> --latest`.
