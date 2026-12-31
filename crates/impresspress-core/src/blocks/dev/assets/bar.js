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
  // The contact form says more about a message where this name is defined, and
  // leads to the bar where one is drawn. The element does nothing by itself:
  // one that was copied with a page is empty.
  class Bar extends HTMLElement {}
  Bar.drawn = false;
  customElements.define(NAME, Bar);
  // The workspace shows the site in a frame, with all of this around it.
  if (window !== window.top) return;

  // In a window this low for its text the bar would cover too much of the page,
  // and is its last line instead.
  const LOW = '(max-height: 20em)';
  const STYLE = `
    :host { all: initial !important; display: block !important; }
    :host::before, :host::after { content: none !important; }
    section { display: block; }
    nav {
      position: fixed;
      inset: auto 0 0;
      z-index: 2147483647;
      display: flex;
      flex-wrap: wrap;
      align-items: baseline;
      column-gap: 1em;
      padding: 0 10px env(safe-area-inset-bottom);
      background: #0a1122;
      box-shadow: 0 -1px #64748b;
      color: #fff;
      font: 0.875em/1.4 system-ui, sans-serif; /* of the size set in the browser */
    }
    .folded { right: auto; width: fit-content; }
    .folded div { display: none; }
    summary, a { margin: 0 -8px; padding: 0 8px; } /* for the ring around what has the focus */
    summary { padding-block: 6px; color: #cbd5e1; cursor: pointer; }
    .folded summary { padding-block: 12px; }
    div { display: contents; } /* so that a narrow window has a link beside the words */
    details { margin-right: auto; }
    a { display: flex; align-items: center; min-height: 44px; color: inherit; font-weight: 600; }
    :focus-visible { outline: 2px solid; outline-offset: -3px; }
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
        <details open>
          <summary title="This site is stored in this browser only. Nobody else can see it.">Only in this browser</summary>
        </details>
        <div>
          <a href="/b/dev/enter">Change this site</a>
          <a href="/b/dev/enter?to=messages">Messages</a>
          <a href="/b/dev/enter?to=online">Put it online</a>
          <a href="/b/dev/enter?to=download">Download</a>
        </div>
      </nav>
    </section>`;
  root.adoptedStyleSheets = [sheet(STYLE)];

  const [nav, details, room] = ['nav', 'details', 'section'].map((tag) => root.querySelector(tag));

  // The page can have something of its own at the lower edge. So the bar folds
  // to its words, and stays so while this visit lasts.
  const show = () => {
    nav.className = details.open ? '' : 'folded';
  };
  // A browser can refuse `sessionStorage`. Then the bar is open on every page.
  const kept = (use) => {
    try {
      return use(sessionStorage);
    } catch {
      return null;
    }
  };
  if (kept((store) => store.getItem(NAME))) details.open = false;
  show();
  details.addEventListener('toggle', () => {
    show();
    kept((store) => (details.open ? store.removeItem(NAME) : store.setItem(NAME, 'folded')));
  });

  // Room for the bar at the end of the page, so that it covers nothing there.
  // A body of a fixed height (`height: 100%`) can hold more than its box: then
  // the page ends that much further down. Without a doctype its heights are the
  // window's and tell nothing. A body that scrolls by itself gets the room
  // inside, as more padding below its own.
  const page = document.documentElement;
  const overflow = (box) => getComputedStyle(box).overflowY;
  // And what the Tab key or a link leads to comes to rest above the bar.
  const rest = sheet('');
  let measured;
  const fit = () => {
    const { body } = document;
    // What only one of the two says is said for the window.
    const itself = overflow(page) !== 'visible' && overflow(body) !== 'visible';
    const inside = itself && overflow(body) !== 'hidden';
    const sticksOut = document.compatMode === 'CSS1Compat' && !itself;
    room.style.marginTop = `${sticksOut ? body.scrollHeight - body.clientHeight : 0}px`;
    const height = nav.offsetHeight;
    const now = [height, window.innerWidth, inside].join();
    if (measured === now) return;
    measured = now;
    room.style.height = `${inside ? 0 : height}px`;
    let rules = `html { scroll-padding-bottom: ${height}px !important; }`;
    const { scrollTop } = body;
    if (inside) {
      // Its own padding can be read only while ours is not there.
      rest.replaceSync('');
      const below = parseFloat(getComputedStyle(body).paddingBottom) + height;
      rules += ` body { padding-bottom: ${below}px !important; scroll-padding-bottom: ${height}px !important; }`;
    }
    rest.replaceSync(`@media not all and ${LOW} { ${rules} }`);
    if (inside) body.scrollTo({ top: scrollTop, behavior: 'instant' });
  };

  const mount = () => {
    page.append(bar);
    Bar.drawn = true;
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, rest];
    fit();
    const sizes = new ResizeObserver(fit);
    for (const part of [nav, document.body, ...document.body.children]) sizes.observe(part);
  };
  // A page can ask for this script in its head, before there is a body.
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', mount);
  else mount();
})();
