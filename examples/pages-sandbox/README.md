# pages-sandbox

The site builder behind [impresspress.org/build](https://impresspress.org/build).
It opens on an example site of plain pages: a made-up bakery with a home page, an
about page and a contact page. A visitor sends a message with its contact form and
finds it back under **Messages**. They, or an AI agent in the same browser, change
the pages into a site of their own, and **Put it online** says where it can go.

It runs in the visitor's browser, and every visitor gets a site of their own. It
is the program of the [dev sandbox](../dev-sandbox/README.md) in a bundle that
offers pages only (`[sandbox] offer = "pages"`).
[`docs/dev-sandbox.md`](../../docs/dev-sandbox.md#a-sandbox-of-pages-only) says
what such a sandbox keeps, shows and allows. "Sandbox" is a word of the code, the
settings and the addresses: what a visitor or their agent reads says "site
builder" or "workspace".

## Build and serve

With the tools the [README of the repository](../../README.md) installs, from
its root:

```sh
just build-debug     # the command that makes the bundle; takes minutes
IMPRESSPRESS=target/debug/impresspress examples/pages-sandbox/build.sh     # compiles the program, minutes too
python3 -m http.server 8080 -d examples/pages-sandbox/dist
```

Then open `http://localhost:8080/`. The next time,
`--pkg-dir crates/impresspress-web/pkg-dev` takes the program that is compiled
already. `--out DIR` puts the bundle in another directory. The last line
the script prints is where the bundle is.

## Change the example

| File | What it is |
|---|---|
| `seeds/bakery/site/` | The site a new visitor starts with |
| `seeds/bakery/guide.md` | About the site, for whoever changes it |
| `seeds/bakery/sandbox.json` | The title of the boot page, and the words the workspace suggests for an agent |
| `seeds/llms-preamble.md` | What `/llms.txt` opens with; the guide follows it. Its table of places is on impresspress.org too, word for word |
| `boot-notice.html` | What the boot page says while the program loads |
| `boot-about.html` | What the boot page says at its end: what this address is |

`seeds/bakery/manifest.json` is generated. Write it again after every change to
the files above, the two of the boot page aside, and commit it with them:

```sh
examples/dev-sandbox/seeds/write-manifest.py --seeds-dir examples/pages-sandbox/seeds bakery
examples/pages-sandbox/build.sh --check
```

The guide and the preamble are plain ASCII, because a static host serves
`/llms.txt` without a character set.

The site keeps to what the sandbox keeps, which
`crates/impresspress-core/tests/pages_seed.rs` checks. Its pages link to each
other by relative addresses, so that a downloaded copy opens from a disk.

A changed example is for new visitors. In a browser that already has a site, that
site stays as it is, also when nothing in it was changed: the example is
imported once, on the first visit.

## Test

With the bundle served on port 8080:

```sh
cd crates/impresspress-web
npm ci && npx playwright install chromium webkit
TEST_PORT=8080 npm run e2e:pages
```

The whole way of a site, from this bundle to a server of its owner, has a test
of its own. It starts the server itself, with the program that `just
build-debug` made:

```sh
npx playwright install chromium firefox
TEST_PORT=8080 npm run e2e:own-server
```

One of its tests lets the browser workspace sleep for two minutes.

## Deploy

Its address is `build.impresspress.org`, a Cloudflare Worker that serves the
bundle's files ([`wrangler.toml`](wrangler.toml)). The same Worker answers at
`sandbox.impresspress.org`, which was the address before. A browser keeps a site
under the address where it was built, so that one stays and leads nowhere else.
No merge changes the Worker. Somebody
names a commit of `main`:

```sh
gh workflow run deploy-pages-sandbox.yml -f commit=<40 characters>
```

The workflow refuses a commit that is not on `main`. The address says which
commit it is at; ask it with

```sh
curl https://build.impresspress.org/deployed-commit.txt
```

and not in a browser, where the visitor's own site answers after the first
visit. A commit that does not contain that
one would take the address back, so it is refused too, unless going back is
meant: add `-f go_back=true`. To go back to before the Worker had the address
`build.impresspress.org`, revert on `main` and deploy that: the old commit itself
would take the address away.

**The first time** is by hand, with `wrangler` signed in to the account that has
the zone `impresspress.org`, because it makes the Worker `impresspress-sandbox`
and attaches its addresses. In a clean checkout of the commit, after the build
above:

```sh
git rev-parse HEAD > examples/pages-sandbox/dist/deployed-commit.txt
cd examples/pages-sandbox && wrangler deploy
```

**An address that is added to `wrangler.toml` later** is made by hand as well,
before the next deploy, which asks the first address for its commit. In a clean
checkout of `main`:

```sh
mkdir -p examples/pages-sandbox/dist
cd examples/pages-sandbox && wrangler triggers deploy
```

It attaches the addresses in `wrangler.toml` to the Worker as it is and uploads
nothing, so every address shows what is online already. The command only wants the
directory `dist` to be there, and it can be empty. Run it in a terminal: there it
asks before it takes a name that something else uses. An address that is not in
the file any more is taken away, so keep both.

`wrangler deploy --dry-run` shows what would be deployed and uploads nothing.
