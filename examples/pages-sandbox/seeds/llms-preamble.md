# ImpressPress site builder

> A website builder that runs in a browser: pages, pictures and a contact form.
> It starts with an example site (`{template}`), to be changed into your user's
> own, by hand or by an AI with the tools below. Nobody has to sign up.

## First: where can the site go?

Ask your user what they have, before you build anything: a computer that can
stay on, web hosting, or neither. Then tell them which row is theirs.

| What they want | Begin | Goes online |
|---|---|---|
| Pages, pictures, a contact form, on a server of their own | impresspress.org/build | `impresspress site` on that computer |
| The same, with web hosting they already have | impresspress.org/build | Download; the contact form becomes an e-mail link or is left out |
| The same, with neither | impresspress.org/build | Not yet: the site stays in the browser, and the download is their copy. Say so before you begin |

impresspress.org/build leads here.

A shop or backend blocks made in the browser cannot go online yet, neither at a
web host nor on a server of your user's own: each visitor would get a copy in
their own browser, and no order or message reaches your user. The whole
ImpressPress program on a server can run a shop, but one made in the browser
does not move there. Tell your user, and ask whether they want one all the same,
before you open https://build-bootstrap.impresspress.org, where they are made.
It has its own /llms.txt.

- Does your user have a site already that runs with `impresspress site`, and want
  to change it? On its page `/b/site` they press "Change this site". It comes
  into their browser, and `dev_status` says in `online` where it is online. Then
  change only what they ask for.
- Before you promise a place, call `site_places`: it says what works where for
  this site, what is needed, and the steps.
- Putting it online is up to your user. They type the address of their site,
  press "Put it online" here and "Publish" there, or they press "Download".
  After a later change they press "Publish the change" on the same page.
- A site on a computer of their own is seen by others only with a web address of
  their own (a domain) and https.
- Never ask for the key to their site or for the link that makes it, and leave
  the tab of their site to them.

## You need a browser that runs JavaScript

Work in your user's own browser: a site is stored in the browser it is built in,
and nobody sees it in another. If you can only fetch pages, say so, give your
user the address impresspress.org/build, and report no change you have not made.

## How to start

1. Open `/` and wait for the example site. The first visit takes a few seconds,
   and the page loads again by itself. After "Change this site" it is your
   user's own site, not the example.
2. Open `/b/dev/enter`. It signs you in, with no password to type, and leads to
   the workspace, `/b/dev`.
3. Use the tools of that page. A browser with WebMCP
   (`navigator.modelContext` or `document.modelContext`) hands them to you.
   In any other, run them from the Tool console on the page: choose the tool
   in `#dev-console-tool`, put its arguments as JSON in `#dev-console-args`,
   press `#dev-console-run`, and read `#dev-console-result`. The tools are:
   - look: `dev_status`, `dev_read_reference`, `dev_list_files`, `dev_read_file`;
   - change: `dev_write_file`, `dev_write_files`, `dev_delete_file`;
   - go back: `dev_list_generations`, `dev_get_generation`, `dev_rollback`;
   - messages from the contact form: `site_read_messages`;
   - where the site can go: `site_places`;
   - download, contact form included: `dev_export_manifest`, `dev_export`.
4. Call `dev_read_reference` before you write. It has the rules for a page,
   what a write needs (`expected_sha256`), and the two lines of HTML that put
   the contact form on a page.
5. Write under `site/`. Every write shows at `/` at once.

A site is made of pages, styles, pictures, fonts and PDF files: up to 100 files,
512 KB each, 10 MB in all. No scripts of your own run in it.

The rest is about the example site (`site_markdown` in `dev_read_reference`).
Did your user bring another site here, from a zip or with "Change this site"?
Then `site_markdown` is null, and none of the rest is about what is here: the
pages are your user's own, and no example to replace.
