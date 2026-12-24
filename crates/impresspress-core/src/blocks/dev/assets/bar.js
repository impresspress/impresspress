// The bar at the end of a site of pages, in the sandbox the site is made in.
//
// The sandbox asks for this script on the last line of every page it shows
// (`blocks::dev::site_frame`). It is no part of the site: not of its files, not
// of the download, not of what goes online. So the page is left as it is, and
// nothing is written on its elements. The bar is an element after `<body>`,
// where no style of the page counts it, and what is in it is in a shadow root.
(() => {
  'use strict';
  document.currentScript.remove();

  const NAME = 'impresspress-draft-bar';
  // A page that was copied from what the sandbox shows holds the script twice.
  if (customElements.get(NAME)) return;
  // The contact form says more about a message where this name is defined. The
  // element does nothing by itself: one that was copied with a page is empty.
  customElements.define(NAME, class extends HTMLElement {});
  // The workspace shows the site in a frame, with all of this around it.
  if (window !== window.top) return;

  // In a window this low for its text the bar would cover too much of the page,
  // and is its last line instead.
  const LOW = '(max-height: 20em)';
  const STYLE = `
    :host { all: initial !important; display: block !important; }
    section { display: block; }
    nav {
      position: fixed;
      inset: auto 0 0;
      z-index: 2147483647;
      display: flex;
      flex-wrap: wrap;
      align-items: baseline;
      justify-content: space-between;
      column-gap: 1.5em;
      padding: 0 16px env(safe-area-inset-bottom);
      background: #0a1122;
      box-shadow: 0 -1px #64748b;
      color: #fff;
      font: 0.875em/1.4 system-ui, sans-serif; /* of the size set in the browser */
    }
    p { margin: 0; padding-top: 6px; color: #cbd5e1; }
    div { display: flex; flex-wrap: wrap; column-gap: 1.25em; }
    a { display: flex; align-items: center; min-height: 44px; color: inherit; font-weight: 600; }
    a:focus-visible { outline: 2px solid; outline-offset: -3px; }
    @media ${LOW} { nav { position: static; } }
    @media print { :host { display: none !important; } }
  `;
  const sheet = (css) => {
    const made = new CSSStyleSheet();
    made.replaceSync(css);
    return made;
  };

  const bar = document.createElement(NAME);
  const root = bar.attachShadow({ mode: 'open' });
  // `hidden` until the sheet shows it: a copy of all this has no sheet.
  root.innerHTML = `
    <section hidden>
      <nav aria-label="This draft" lang="en">
        <p title="This site is stored in this browser only. Nobody else can see it.">Only in this browser</p>
        <div>
          <a href="/b/dev/enter">Change this site</a>
          <a href="/b/dev/enter?to=messages">Messages</a>
          <a href="/b/dev/enter?to=download">Download</a>
        </div>
      </nav>
    </section>`;
  root.adoptedStyleSheets = [sheet(STYLE)];

  // Room for the bar at the end of the page, so that it covers nothing there.
  // A body of a fixed height (`height: 100%`) can hold more than its box: then
  // the page ends that much further down. Not if the body scrolls by itself,
  // and without a doctype its heights are the window's and tell nothing.
  const page = document.documentElement;
  const { body } = document;
  const [nav, room] = [root.querySelector('nav'), root.querySelector('section')];
  const scrolls = (box) => getComputedStyle(box).overflowY !== 'visible';
  // And what the Tab key or a link leads to comes to rest above the bar.
  const rest = sheet('');
  let height;
  const fit = () => {
    const sticksOut = document.compatMode === 'CSS1Compat' && !(scrolls(page) && scrolls(body));
    room.style.marginTop = `${sticksOut ? body.scrollHeight - body.clientHeight : 0}px`;
    if (height === nav.offsetHeight) return;
    height = nav.offsetHeight;
    room.style.height = `${height}px`;
    rest.replaceSync(`@media not all and ${LOW} { html { scroll-padding-bottom: ${height}px !important; } }`);
  };

  page.append(bar);
  document.adoptedStyleSheets = [...document.adoptedStyleSheets, rest];
  fit();
  const sizes = new ResizeObserver(fit);
  for (const part of [nav, ...body.children]) sizes.observe(part);
})();
