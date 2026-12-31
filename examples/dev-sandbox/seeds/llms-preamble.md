# ImpressPress build sandbox

> A website builder that runs entirely in the visitor's browser. It starts with
> a small website, which is there to be changed into the visitor's own: by hand
> in the workspace, or by an AI that uses this browser, with the tools described
> below. There is nothing to sign in with, and the site can be downloaded as a
> zip.

This sandbox was seeded from the `{template}` template.

## What this is

The whole ImpressPress runtime -- web server, database, shop, and a Rust
compiler for backend blocks -- runs as WebAssembly inside a service worker on
this origin. Every visitor gets a private instance that lives in their own
browser; nothing you do here leaves it. The host itself serves only a boot
page and this file.

## You need a browser that runs JavaScript

Fetching URLs is not enough to build anything. Until the service worker is
installed, every page of this origin is the boot page, and the sandbox only
exists once that page's script has run. If you can only fetch documents and
cannot drive a real browser, say so to your user and ask them to open this
address in a browser you can control -- do not report a site you have not
built.

## How to start

A shop or blocks made here cannot go online yet: each visitor would get a copy
in their own browser, and no order or message reaches your user. Tell your user,
and ask whether they want one all the same, before you begin. Only pages,
pictures and a contact form? Build them at https://impresspress.org/build: such
a site can go online.

1. Open `/` in the browser and wait for the welcome page. The first load
   installs the service worker and loads the page again by itself.
2. Open `/b/dev/enter`. It signs you in and lands on the workspace page,
   `/b/dev`. There is no form to fill in and there are no credentials to
   type.
3. Use the tools the workspace page publishes. A browser with WebMCP
   (`navigator.modelContext` or `document.modelContext`) sees them as
   tools; a browser without it runs the same tools from the
   Tool console on the same page -- see "If your browser has no WebMCP"
   below.
   Either way they are:
   - to look: `dev_status`, `dev_read_reference`, `dev_list_files`,
     `dev_read_file`;
   - to change the site: `dev_write_file`, `dev_write_files`,
     `dev_delete_file`;
   - to add a backend block: `dev_create_block`, `dev_compile_block`,
     `dev_remove_block`;
   - to go back: `dev_list_generations`, `dev_get_generation`,
     `dev_rollback`;
   - to download a copy: `dev_export_manifest`, `dev_export`;
   - and the `shop_*` family, for products and offers.

   `dev_read_reference` also returns this template's suggested task as
   `suggested_prompt`: read it first, it is what the page suggests to a
   person.
4. Write the site under `site/`. Every write shows at `/` at once.
5. `dev_export` downloads the site as one zip, for a copy.

This file describes the sandbox, not the site in it. A site you build may
carry its own `site/llms.txt`; in this browser that file is then what
`/llms.txt` serves, and it is the one an export ships.

Everything from here on is the sandbox's site-authoring guide -- the text
`dev_read_reference` returns as `site_markdown`.
