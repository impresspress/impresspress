# Writing a site of pages

This sandbox keeps a site's own files: pages, styles, pictures, fonts and
documents, which is what can go online. Write them under `site/`, with
`dev_write_files` or `dev_write_file`. Every write is live at once.

## What is kept

| What | File names end in |
| --- | --- |
| Pages | `.html`, `.htm` |
| Styles | `.css` |
| Pictures | `.png`, `.jpg`, `.jpeg`, `.gif`, `.webp`, `.avif`, `.svg`, `.ico` |
| Fonts | `.woff`, `.woff2` |
| Documents | `.pdf`, `.txt`, `.xml` |

- 100 files at most.
- 10 MB at most in all of them together.
- 512 KB at most in one file. Make a large picture smaller before you write it.
- Up to the last 20 versions of the site are kept as well, for `dev_rollback`.
  The oldest go first when a change needs their room.

A write of anything else, or of more, is refused with a sentence that says why,
and nothing is written. `dev_status` has these limits as numbers.

## What is not offered here

- **Scripts.** A page may hold one script only: the one of the contact form,
  below. There are no scripts of your own, neither as a file nor inside a page,
  and no `onclick` or other attribute that runs one. Much of what a script is
  used for works without: `<details>` opens and closes, a link to `#hours`
  jumps, and a stylesheet moves and changes things with `:hover`,
  `:focus-within`, `:target` and animations.
- **Backend blocks.** Nothing you write here runs on a server.
- **A shop.** There are no products, prices or payments.

## What a page may load

Pictures, styles and fonts have to come from the site itself. Write them under
`site/` and use them from there, not from a font service, a picture service or
any other address. A map or a video player from elsewhere cannot be part of a
page either: link to it. A link that a visitor clicks may lead anywhere.

Link from one file to another by where they are from each other:
`css/style.css` and `about.html` in `site/index.html`, `../css/style.css` in
`site/news/index.html`. The downloaded folder then works too when somebody
opens it from a disk. Write the whole name of the file, `about.html` and not
`/about`: many web hosts do not answer the short form.

## The contact form

The form is ready-made. A page shows it with these two lines, exactly as they
are:

```html
<impresspress-contact-form><a href="/b/contact/form">Send us a message</a></impresspress-contact-form>
<script src="/b/contact/form.js" defer></script>
```

Its fields are fixed: a name, an e-mail address and a message. A form of your
own would have nowhere to send to. Where the script does not run, the link
leads to a page with the same form.

The form takes the font and the text colour of the page around it. For more
than that, a stylesheet reaches its parts by name: `form`, `label`, `field`,
`button` and `status` (the line that says whether a message was sent).

```css
impresspress-contact-form::part(button) {
  background: #205030;
  color: #ffffff;
}
```

The form needs ImpressPress behind the site. At an ordinary web host it does not
work, so ask early where the site will go.

## Where the site can go online

Call `site_places` before you promise anything. It counts what the site is made
of and says for each place whether it fits, what works there and what is needed.
It cannot know what your user has: ask whether they have web hosting, or a
computer that can stay on. Your user finds the same places, with the steps,
under "Put it online" in the bar at the bottom of the site.

## Opening hours for search engines

A page may state facts about a business as `application/ld+json`. That is data
for search engines, not a script: nothing in it runs, and visitors do not see
it, so write the hours on the page as well.

```html
<script type="application/ld+json">
{
  "@context": "https://schema.org",
  "@type": "LocalBusiness",
  "name": "The name on the door",
  "openingHours": ["Mo-Fr 09:00-17:00", "Sa 10:00-14:00"]
}
</script>
```
