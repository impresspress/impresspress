// New pages as they will look, in a frame that is locked (`page.rs`): nothing
// in it runs, loads or reaches the page around it.
//
// Two walls do that. The frame's `sandbox` has no permission in it. And two
// policies let nothing be loaded: that of the page around it, which the frame
// has too, and a stricter one ahead of each page. The rest serves only how a
// page looks: what it needs of the site's files is written into it.

import {
  SVG,
  addressOf,
  baseOf,
  elementsOf,
  fileNames,
  isHtml,
  isPage,
  kindOf,
  linksOf,
  readPage,
  resolve,
  textOf,
} from './markup.js';
import { isolated } from './words.js';

const POLICY =
  '<!doctype html><meta http-equiv="Content-Security-Policy" ' +
  `content="default-src 'none'; img-src data:; style-src 'unsafe-inline'">`;

/** What the site serves its pictures as. */
const PICTURES = {
  png: 'image/png',
  jpg: 'image/jpeg',
  jpeg: 'image/jpeg',
  gif: 'image/gif',
  webp: 'image/webp',
  avif: 'image/avif',
  svg: 'image/svg+xml;charset=utf-8',
  ico: 'image/x-icon',
};

/** A link that looks like one, and does nothing when it is pressed. */
const NOWHERE = 'javascript:void 0';

/**
 * The most characters of files that are written into one page. A page can name
 * a file any number of times, and each time costs its size. A site of 10 MB has
 * room in it once.
 */
const MOST = 16 * 1024 * 1024;
/** What each time costs besides, so that empty files have an end too. */
const EACH = 1000;

// Each of these matches to its end or to the end of the text, whatever the
// text is, so no style can keep the page busy.
const STRING = String.raw`"(?:[^"\\]+|\\[^]?)*(?:"|$)|'(?:[^'\\]+|\\[^]?)*(?:'|$)`;
const URL_IN_CSS = String.raw`url\((?:${STRING}|[^)"'\\]+|\\[^]?)*(?:\)|$)`;
const PARTS_OF_CSS = new RegExp(
  String.raw`/\*[^]*?(?:\*/|$)|@import\s*(?<sheet>${STRING}|${URL_IN_CSS})(?<how>[^;]*)(?:;|$)|(?<url>${URL_IN_CSS})|${STRING}`,
  'gi',
);

/** The address in a string or a `url(...)` of a stylesheet. */
function writtenIn(css) {
  const inner = css.replace(/^url\(|\)$/gi, '').trim();
  const text = /^["']/.test(inner) ? inner.slice(1, -1) : inner;
  return text.replace(/\\(?:([0-9a-f]{1,6})\s?|([^]))/gi, (_, hex, as) => {
    if (as !== undefined) return as === '\n' ? '' : as;
    const point = parseInt(hex, 16);
    return point > 0 && point <= 0x10ffff ? String.fromCodePoint(point) : '\ufffd';
  });
}

/** The rules of an imported stylesheet, under the conditions `how` of the import. */
function underConditions(css, how) {
  const [, layer, name, supports, media] =
    /^\s*(layer(?:\(([^)]*)\)|(?![\w-])))?\s*(?:supports\(((?:[^()]|\([^()]*\))*)\))?\s*([^]*)$/i.exec(
      how,
    );
  if (media.trim()) css = `@media ${media}{${css}\n}`;
  if (supports) css = `@supports (${supports}){${css}\n}`;
  if (layer) css = `@layer ${name ?? ''}{${css}\n}`;
  return css;
}

function base64(bytes) {
  const all = new Uint8Array(bytes);
  let text = '';
  for (let at = 0; at < all.length; at += 0x8000) {
    text += String.fromCharCode(...all.subarray(at, at + 0x8000));
  }
  return btoa(text);
}

/** What pages take of `files`, which are those of the site at `origin`. */
function filesOf(files, origin) {
  const byPath = new Map(files.map(({ path, bytes }) => [path, bytes]));
  const encoded = new Map();
  let left = MOST;
  let isWhole = true;

  /** The file that `written` means, when it is one of `kinds` and there is room. */
  function find(written, base, kinds) {
    const address = resolve(written, base);
    if (address?.origin !== origin) return null;
    const path = fileNames(address).find((name) => byPath.has(name));
    if (!path || !kinds.includes(kindOf(path))) return null;
    left -= EACH + byPath.get(path).byteLength * (kindOf(path) === 'css' ? 1 : 4 / 3);
    if (left < 0) isWhole = false;
    return left < 0 ? null : path;
  }

  /** The picture that `written` means, as an address that has it in it. */
  function picture(written, base) {
    const path = find(written, base, Object.keys(PICTURES));
    if (!path) return null;
    if (!encoded.has(path)) {
      encoded.set(path, `data:${PICTURES[kindOf(path)]};base64,${base64(byPath.get(path))}`);
    }
    return encoded.get(path) + (resolve(written, base).hash ?? '');
  }

  /** `text` with the pictures and stylesheets it names. `within` are those around it. */
  function css(text, base, within = []) {
    let end = 0;
    // An import counts only ahead of every rule.
    let isStart = true;
    return text
      .replace(PARTS_OF_CSS, (all, ...more) => {
        const { sheet, how, url } = more.at(-1);
        const at = more.at(-3);
        const between = text.slice(end, at).replace(/@charset|@layer[^;{}]*|[\s;]/gi, '');
        end = at + all.length;
        if (between || url) isStart = false;
        if (sheet) return isStart ? imported(writtenIn(sheet), how, base, within) : '';
        const found = url && picture(writtenIn(url), base);
        return found ? `url("${found}")` : all;
      })
      .replace(/<\//g, '<\\/');
  }

  function imported(written, how, base, within) {
    const path = find(written, base, ['css']);
    if (!path || within.includes(path)) return '';
    const text = textOf(byPath.get(path));
    return underConditions(css(text, addressOf(path, origin), [...within, path]), how);
  }

  return { css, picture, imported, isWhole: () => isWhole };
}

/**
 * The pictures of a `srcset` that `picture` has, or `null` when it has none. No
 * other address is written into a page: some browsers load that at once, before
 * the page is in the frame.
 */
export function withPictures(srcset, picture) {
  const found = [];
  // A comma at the end of an address ends the picture, and no size follows.
  for (const [, written, size = ''] of srcset.matchAll(/([^\s,]\S*)(?:(?<=,)|((?:\s[^,]*)?))/g)) {
    let end = written.length;
    while (written[end - 1] === ',') end -= 1;
    const address = written.slice(0, end);
    const here = /^data:/i.test(address) ? address : picture(address);
    if (here) found.push(here + size);
  }
  return found.length > 0 ? found.join(', ') : null;
}

/** The page `text`, whose address is `address`, as the frame shows it. */
function rewritten(text, address, site) {
  const page = readPage(text);
  if (!page) return null;
  const base = baseOf(page, address);
  const picture = (written) => site.picture(written, base);
  for (const element of [...elementsOf(page)]) {
    const the = (name) => element.getAttribute(name);
    const put = (name, value) => value !== null && element.setAttribute(name, value);
    if (isHtml(element, 'link')) {
      const rel = (the('rel') ?? '').toLowerCase().split(/\s+/);
      const isStyle = rel.includes('stylesheet') && !rel.includes('alternate');
      const style = page.createElement('style');
      if (isStyle && the('href') && the('disabled') === null) {
        style.textContent = site.imported(the('href'), the('media') ?? '', base, []);
      }
      // A hint to connect is under no policy, so none of these stays.
      element.replaceWith(style);
      continue;
    }
    // Its own policy, or a way to another page.
    if (isHtml(element, 'base') || element.matches('meta[http-equiv]')) {
      element.remove();
      continue;
    }
    if (element.localName === 'style') element.textContent = site.css(element.textContent, base);
    if (the('style')) put('style', site.css(the('style'), base));
    for (const name of ['src', 'poster', 'background'])
      if (the(name)) put(name, picture(the(name)));
    if (the('srcset')) put('srcset', withPictures(the('srcset'), picture));
    if (the('srcdoc') !== null) put('srcdoc', rewritten(the('srcdoc'), base, site));
    if (element.namespaceURI === SVG && ['image', 'feImage'].includes(element.localName)) {
      for (const name of ['href', 'xlink:href']) if (the(name)) put(name, picture(the(name)));
    }
    if (linksOf(element).length > 0) {
      element.removeAttribute('xlink:href');
      put('href', NOWHERE);
    }
    element.removeAttribute('autofocus');
  }
  // Nothing of the page is ahead of the policy. A browser gives what is on
  // this second `<html>` to the one it has made by then.
  return POLICY + page.documentElement.outerHTML;
}

/**
 * The page at `path` for the `srcdoc` of the frame, with everything of
 * `files` that it takes. `html` is `null` when it cannot be shown, and
 * `isWhole` false when it takes more than is shown.
 */
export function pageForFrame(path, files, origin) {
  const site = filesOf(files, origin);
  const { bytes } = files.find((file) => file.path === path);
  const html = rewritten(textOf(bytes), addressOf(path, origin), site);
  return { html, isWhole: site.isWhole() };
}

/** The pages of `files` by what `check` says of them, the start page first. */
export function choices(files, check) {
  const pages = files.map(({ path }) => path).filter(isPage);
  const group = (label, isIn) => {
    const paths = pages.filter(isIn);
    const starts = paths.filter((path) => path === 'index.html');
    return {
      label,
      paths: [...starts, ...paths.filter((path) => path !== 'index.html').sort()],
    };
  };
  const { added, changed } = {
    added: new Set(check.added),
    changed: new Set(check.changed),
  };
  return [
    group('Changed', (path) => changed.has(path)),
    group('New', (path) => added.has(path)),
    group('As they are online', (path) => !changed.has(path) && !added.has(path)),
  ].filter(({ paths }) => paths.length > 0);
}

/** Show the pages of `files` in the part of the page for it, one at a time. */
export function showPages({ document, find, files, check, origin }) {
  const groups = choices(files, check);
  if (groups.length === 0) return find('[data-seen]').remove();
  const choice = find('#seen');
  const note = find('[data-seen-note]');
  let frame = find('[data-frame]');
  choice.replaceChildren(
    ...groups.map(({ label, paths }) => {
      const group = document.createElement('optgroup');
      group.label = label;
      group.append(
        ...paths.map((path) => {
          const option = document.createElement('option');
          option.value = path;
          option.textContent = isolated(path);
          return option;
        }),
      );
      return group;
    }),
  );
  const show = (path) => {
    let shown = { html: null };
    try {
      shown = pageForFrame(path, files, origin);
    } catch (error) {
      // A page that is made to be too much for the browser.
      console.error(error);
    }
    // Another frame each time: a page that takes another's place in one is a
    // step back in the history of the tab.
    const next = frame.cloneNode(false);
    next.title = `The page ${isolated(path)} as it will look`;
    next.hidden = shown.html === null;
    next.srcdoc = shown.html ?? '';
    frame.replaceWith(next);
    frame = next;
    note.hidden = shown.html !== null && shown.isWhole;
    note.textContent =
      shown.html === null
        ? 'This page cannot be shown here. Look at it in the tab where you built your site.'
        : 'This page has more pictures and styles than can be shown here, so some are missing.';
  };
  choice.value = groups[0].paths[0];
  choice.addEventListener('change', () => show(choice.value));
  show(choice.value);
}
