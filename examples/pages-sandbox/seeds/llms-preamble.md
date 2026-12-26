# ImpressPress sandbox

> An example website of plain pages that runs entirely in the visitor's
> browser. If you are an AI agent and your user sent you to this address, you
> are expected to change the example into your user's own site, with the tools
> described below, and show them the result.

This sandbox starts with the `{template}` example.

## What this is

A small website and the program that serves it, both in one browser. Every
visitor gets a site of their own. Nobody else can see it, and nothing you do
here leaves that browser. The address itself serves only a page that starts
the program, and this file.

## You need a browser that runs JavaScript

Fetching addresses is not enough. Until the program has started, every address
here answers with the page that starts it, and the site exists only once that
page's script has run. If you can only fetch documents and cannot use a real
browser, say so to your user, and do not report a change you have not made.

The site is stored in the browser it is opened in. To change the site your
user is looking at, you have to work in your user's browser.

## How to start

1. Open `/` and wait for the example site. The first visit takes a few
   seconds, and the page loads again by itself.
2. Open `/b/dev/enter`. It signs you in and leads to the workspace, `/b/dev`.
   There is no form to fill in and no password to type.
3. Use the tools of that page. A browser with WebMCP
   (`navigator.modelContext` or `document.modelContext`) hands them to you.
   In any other, run them from the Tool console on the page: choose the tool
   in `#dev-console-tool`, put its arguments as JSON in `#dev-console-args`,
   press `#dev-console-run`, and read `#dev-console-result`. The tools are:
   - to look: `dev_status`, `dev_read_reference`, `dev_list_files`,
     `dev_read_file`;
   - to change the site: `dev_write_file`, `dev_write_files`,
     `dev_delete_file`;
   - to go back: `dev_list_generations`, `dev_get_generation`,
     `dev_rollback`;
   - to read what visitors sent with the contact form: `site_read_messages`;
   - to hand the files over: `dev_export_manifest`, `dev_export`.
4. Call `dev_read_reference` before you write. It has the rules for a page and
   the two lines of HTML that put the contact form on one.
5. Write under `site/`. Every write is live at `/` at once.

This file describes the sandbox and not the site in it. The rest of it is the
guide that `dev_read_reference` returns as `site_markdown`.
