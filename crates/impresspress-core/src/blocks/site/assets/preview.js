// New pages as they will look, in a frame that is locked (`page.rs`): nothing
// in it runs, loads or reaches the page around it.
//
// Two walls do that. The frame's `sandbox` has no permission in it. And two
// policies let nothing be loaded: that of the page around it, which the frame
// has too, and a stricter one ahead of each page. The rest serves only how a
// page looks: what it needs of the site's files is written into it.

import {
  SVG,
  XLINK,
  addressOf,
  animatesLink,
  baseOf,
  decoded,
  elementsOf,
  fileNames,
  isHtml,
  isPage,
  kindOf,
  linksOf,
  readPage,
  readXml,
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

const NOT_SHOWN = 'This page cannot be shown here. Look at it where you made it.';
const NOT_WHOLE = 'Not all of this page can be shown here: some pictures or styles are missing.';
const OLD =
  'This page does not begin with <!doctype html>, so sizes and distances can be a little ' +
  'different online.';

/**
 * The most characters of files that are written into one page. A page can name
 * a file any number of times, and each time costs its size. A site of 10 MB has
 * room in it once.
 */
const MOST = 16 * 1024 * 1024;
/** What each time costs besides, so that empty files have an end too. */
const EACH = 1000;

/** How deep stylesheets import each other. Each is written into all those above it. */
const DEEPEST = 50;

/** How often a page is read until it stays the same. */
const READINGS = 5;

// Each of these matches to its end or to the end of the text, whatever the
// text is, and so the time that a style takes grows only with its length (the
// tests measure it). A string ends with its line too.
const ESCAPE = String.raw`\\(?:\r\n|[^])?`;
const STRING = ['"', "'"]
  .map((quote) => String.raw`${quote}(?:[^${quote}\\\n\r\f]+|${ESCAPE})*${quote}?`)
  .join('|');
const URL_IN_CSS = String.raw`url\((?:${STRING}|[^)"'\\]+|\\[^]?)*(?:\)|$)`;
// The pictures in it can be named without `url()`.
const SET_IN_CSS = String.raw`image-set\((?:${URL_IN_CSS}|${STRING}|\((?:${STRING}|[^()"'])*\)?|[^()"'])*\)?`;
const PARTS_OF_SET = new RegExp(
  String.raw`(?<url>${URL_IN_CSS})|\((?:${STRING}|[^()"'])*\)?|(?<text>${STRING})`,
  'gi',
);
const PARTS_OF_CSS = new RegExp(
  String.raw`/\*[^]*?(?:\*/|$)|@import\s*(?<sheet>${STRING}|${URL_IN_CSS})(?<how>[^;]*)(?:;|$)|(?<set>${SET_IN_CSS})|(?<url>${URL_IN_CSS})|${STRING}|${ESCAPE}`,
  'gi',
);

// What can be open where a stylesheet ends. A group is empty when it is.
const OPEN_IN_CSS = new RegExp(
  [
    String.raw`/\*[^]*?(?<comment>\*/|$)`,
    String.raw`"(?:[^"\\\n\r\f]+|${ESCAPE})*(?<double>"?)`,
    String.raw`'(?:[^'\\\n\r\f]+|${ESCAPE})*(?<single>'?)`,
    String.raw`url\(\s*(?!["'\s])(?:[^)\\]+|${ESCAPE})*(?<url>\)?)`,
    `${ESCAPE}|[{}()[\\]]`,
  ].join('|'),
  'gi',
);
const CLOSES = { '{': '}', '(': ')', '[': ']' };

/** Whether the backslashes at the end of `text` leave one without its partner. */
function endsInEscape(text) {
  let end = text.length;
  while (text[end - 1] === '\\') end -= 1;
  return (text.length - end) % 2 === 1;
}

/**
 * The stylesheet `css` with an end to all that is open where it ends, as a
 * browser reads a file. Other rules can come after it and around it then.
 */
export function closed(css) {
  const open = [];
  let end = '';
  const text = css.replace(OPEN_IN_CSS, (part, ...more) => {
    const { comment, double, single, url } = more.at(-1);
    if (CLOSES[part]) open.push(CLOSES[part]);
    else if (part === open.at(-1)) open.pop();
    // It would end what is around the stylesheet. This is as wrong, and does not.
    else if (part === '}' && open.length === 0) return '!';
    if (more.at(-3) + part.length < css.length) return part;
    const isEscaping = endsInEscape(part);
    if (comment === '') end = '*/';
    else if (double === '') end = isEscaping ? '\n"' : '"';
    else if (single === '') end = isEscaping ? "\n'" : "'";
    else if (url === '') end = isEscaping ? '\ufffd)' : ')';
    else if (isEscaping) end = '\ufffd';
    return part;
  });
  return text + end + open.reverse().join('');
}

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
  // A block in it ends the import, and no browser takes it.
  if (/[{}]/.test(how)) return '';
  const [, layer, name, supports, media] =
    /^\s*(layer(?:\(([^)]*)\)|(?![\w-])))?\s*(?:supports\(((?:[^()]|\([^()]*\))*)\))?\s*([^]*)$/i.exec(
      how,
    );
  if (media.trim()) css = `@media ${closed(media)}{${css}\n}`;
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
export function filesOf(files, origin) {
  const byPath = new Map(files.map(({ path, bytes }) => [path, bytes]));
  // The site finds a file in either form of an accent (`pages.rs`).
  const composed = new Map(files.map(({ path }) => [path.normalize('NFC'), path]));
  const encoded = new Map();
  const drawings = new Map();
  let left = MOST;
  let isWhole = true;

  /** Whether there is room for `size` characters more. */
  function hasRoom(size) {
    left -= EACH + size;
    if (left < 0) isWhole = false;
    return left >= 0;
  }

  /** The file that `written` means. */
  function named(written, base) {
    const address = resolve(written, base);
    if (address?.origin !== origin) return null;
    const names = fileNames(address).map((name) =>
      byPath.has(name) ? name : composed.get(name.normalize('NFC')),
    );
    return names.find(Boolean) ?? null;
  }

  /** The same, when it is one of `kinds` and there is room. */
  function find(written, base, kinds) {
    const path = named(written, base);
    if (!path || !kinds.includes(kindOf(path))) return null;
    const size = byPath.get(path).byteLength * (kindOf(path) === 'css' ? 1 : 4 / 3);
    return hasRoom(size) ? path : null;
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
    const put = (url) => {
      const written = url && writtenIn(url);
      // A part of a drawing is no picture: it cuts or colours something.
      if (written && /\.svg#/i.test(written) && named(written, base)) isWhole = false;
      const found = written && picture(written, base);
      return found ? `url("${found}")` : null;
    };
    return text
      .replace(PARTS_OF_CSS, (all, ...more) => {
        const { sheet, how, set, url } = more.at(-1);
        const at = more.at(-3);
        const between = text.slice(end, at).replace(/@charset|@layer[^;{}]*|[\s;]/gi, '');
        end = at + all.length;
        if (between || set || url) isStart = false;
        if (sheet) return isStart ? imported(writtenIn(sheet), how, base, within) : '';
        if (set) {
          const name = 'image-set(';
          return (
            name +
            set.slice(name.length).replace(PARTS_OF_SET, (part, ...of) => {
              const { url, text } = of.at(-1);
              return put(url ?? text) ?? part;
            })
          );
        }
        return put(url) ?? all;
      })
      .replace(/<\//g, '<\\/');
  }

  function imported(written, how, base, within) {
    const path = find(written, base, ['css']);
    if (!path || within.includes(path)) return '';
    if (within.length >= DEEPEST) {
      isWhole = false;
      return '';
    }
    const text = closed(textOf(byPath.get(path)));
    return underConditions(css(text, addressOf(path, origin), [...within, path]), how);
  }

  /** The file of a drawing that `written` means a part of: its path, and what is in it. */
  function drawing(written, base) {
    const path = named(written, base);
    if (!path || kindOf(path) !== 'svg') return null;
    if (!drawings.has(path)) {
      const read = readXml(textOf(byPath.get(path)));
      drawings.set(path, { path, read, hasStyles: Boolean(read?.querySelector('style')) });
    }
    return drawings.get(path);
  }

  return {
    css,
    picture,
    imported,
    drawing,
    hasRoom,
    has: (written, base) => named(written, base) !== null,
    leaveOut: () => (isWhole = false),
    isWhole: () => isWhole,
  };
}

/**
 * The pictures of a `srcset` that `picture` has, or `null` when it has none. No
 * other address is written into a page: some browsers load that at once, before
 * the page is in the frame.
 */
export function withPictures(srcset, picture) {
  const found = [];
  // A comma at the end of an address ends the picture, and no size follows.
  const one = /([^\s,]\S*,)(?!\S)|([^\s,]\S*)(\s[^,]*)?/g;
  for (const [, last, written = last, size = ''] of srcset.matchAll(one)) {
    let end = written.length;
    while (written[end - 1] === ',') end -= 1;
    const address = written.slice(0, end);
    const here = /^data:/i.test(address) ? address : picture(address);
    if (here) found.push(here + size);
  }
  return found.length > 0 ? found.join(', ') : null;
}

const isUse = (element) => element.namespaceURI === SVG && element.localName === 'use';
const drawnFrom = (element) =>
  element.getAttribute('href') ?? element.getAttributeNS(XLINK, 'href') ?? '';

/** What gives one name after another that is not in `text`. */
export function namesBeside(text) {
  const taken = new Set(text.match(/drawing\d+/g));
  let next = 0;
  return () => {
    while (taken.has(`drawing${next}`)) next += 1;
    next += 1;
    return `drawing${next - 1}`;
  };
}

/** The attribute `value` with the name that `nameOf` gives each `url(#part)` in it. */
export function withNames(value, nameOf) {
  return value.replace(/url\(\s*["']?(#[^"'()\s]+)["']?\s*\)/gi, (all, hash) => {
    const name = nameOf(hash);
    return name ? `url(#${name})` : all;
  });
}

/**
 * Bring into `page` what it uses of drawings in other files, such as the icons
 * of a site. Each part is there once, under a name that the page does not have,
 * and with it what it uses itself.
 */
function bringDrawings(page, base, site) {
  const uses = [...elementsOf(page)].filter((it) => isUse(it) && !/^(#|$)/.test(drawnFrom(it)));
  if (uses.length === 0 || !page.body) return;
  const newName = namesBeside(page.documentElement.outerHTML);
  const names = new Map();
  const around = page.createElementNS(SVG, 'svg');
  around.setAttribute('style', 'position: absolute; width: 0; height: 0');
  around.setAttribute('aria-hidden', 'true');
  const parts = page.createElementNS(SVG, 'defs');
  around.append(parts);

  /** The name in `page` of the part that `written` means, or `null`. */
  const bring = (written, from) => {
    const { path, read, hasStyles } = site.drawing(written, from) ?? {};
    if (!read) return null;
    const hash = resolve(written, from).hash.slice(1);
    const id = decoded(hash) ?? hash;
    if (!id) site.leaveOut();
    const key = `${path}#${id}`;
    if (names.has(key)) return names.get(key);
    const part = id ? read.getElementById(id) : null;
    // Its styles are for the whole file, and those of `page` are not for it.
    if (part && hasStyles) site.leaveOut();
    // Without room nothing is written any more, not even to know its length.
    if (!part || !site.hasRoom(0) || !site.hasRoom(part.outerHTML.length)) return null;
    const name = newName();
    names.set(key, name);
    const copy = page.importNode(part, true);
    const address = addressOf(path, base.origin);
    for (const element of [copy, ...copy.querySelectorAll('*')]) {
      element.removeAttribute('id');
      for (const { name: attribute, value } of [...element.attributes]) {
        const here = withNames(value, (hash) => bring(hash, address));
        if (here !== value) element.setAttribute(attribute, here);
      }
      const drawn = drawnFrom(element);
      element.removeAttributeNS(XLINK, 'href');
      if (!drawn) continue;
      const isPart = isUse(element) || drawn.startsWith('#');
      const other = isPart ? bring(drawn, address) : null;
      element.setAttribute('href', other ? `#${other}` : (resolve(drawn, address)?.href ?? ''));
    }
    copy.setAttribute('id', name);
    parts.append(copy);
    return name;
  };

  for (const use of uses) {
    const name = bring(drawnFrom(use), base);
    if (!name) continue;
    use.removeAttribute('xlink:href');
    use.setAttribute('href', `#${name}`);
  }
  page.body.append(around);
}

/** The page that a browser makes of `html` in the frame, where no script runs. */
const inFrame = (html) => new DOMParser().parseFromString(html, 'text/html');

/**
 * `page` as it is read again when it is written, or `null`. Some markup is read
 * as other elements the second time, and the frame reads what is written here.
 */
function steady(page) {
  let written = page.documentElement.outerHTML;
  for (let n = 0; n < READINGS; n += 1) {
    const read = inFrame(`<!doctype html>${written}`);
    const again = read.documentElement.outerHTML;
    if (again === written) return read;
    written = again;
  }
  return null;
}

/**
 * Whether the frame reads nothing in `html` that connects to somebody or leads
 * away: no policy forbids a browser to connect ahead.
 */
export function isHarmless(html) {
  let policies = 0;
  for (const element of elementsOf(inFrame(html))) {
    if (element.matches('meta[http-equiv]')) policies += 1;
    if (isHtml(element, 'link', 'base') || animatesLink(element)) return false;
    if (linksOf(element).some((written) => written !== NOWHERE)) return false;
    if (isHtml(element, 'iframe', 'frame')) {
      if (element.hasAttribute('src')) return false;
      if (!(element.getAttribute('srcdoc') ?? POLICY).startsWith(POLICY)) return false;
    }
  }
  return policies <= 1;
}

/** The page `first`, whose address is `address`, as the frame shows it, or `null`. */
function rewritten(first, address, site) {
  bringDrawings(first, baseOf(first, address), site);
  const page = steady(first);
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
    const leads = isHtml(element, 'base') || animatesLink(element);
    if (leads || element.matches('meta[http-equiv]')) {
      element.remove();
      continue;
    }
    if (element.localName === 'style') element.textContent = site.css(element.textContent, base);
    if (the('style')) put('style', site.css(the('style'), base));
    for (const name of ['src', 'poster', 'background'])
      if (the(name)) put(name, picture(the(name)));
    if (the('srcset')) put('srcset', withPictures(the('srcset'), picture));
    // A page of its own is in no frame of the site's pages (`pages_site.rs`).
    if (isHtml(element, 'iframe', 'frame')) element.removeAttribute('src');
    if (the('srcdoc') !== null) {
      const read = readPage(the('srcdoc'));
      const inner = read && rewritten(read, base, site);
      if (inner === null) {
        element.removeAttribute('srcdoc');
        site.leaveOut();
      }
      put('srcdoc', inner);
    }
    if (element.namespaceURI === SVG && ['image', 'feImage'].includes(element.localName)) {
      for (const name of ['href', 'xlink:href']) if (the(name)) put(name, picture(the(name)));
    } else if (element.namespaceURI === SVG && !['a', 'use'].includes(element.localName)) {
      // What a drawing takes of another file in any other way is not brought in.
      const taken = [...element.attributes].map(
        ({ value }) => /^\s*url\(([^)]*)/i.exec(value)?.[0],
      );
      for (const it of [drawnFrom(element), ...taken.filter(Boolean).map(writtenIn)]) {
        if (it && !it.startsWith('#') && site.has(it, base)) site.leaveOut();
      }
    }
    if (linksOf(element).length > 0) {
      element.removeAttribute('xlink:href');
      put('href', NOWHERE);
    }
    element.removeAttribute('autofocus');
  }
  // Nothing of the page is ahead of the policy. A browser gives what is on
  // this second `<html>` to the one it has made by then.
  const html = POLICY + page.documentElement.outerHTML;
  return isHarmless(html) ? html : null;
}

/**
 * The page at `path` for the `srcdoc` of the frame, with everything of
 * `files` that it takes. `html` is `null` when it cannot be shown, `isWhole`
 * false when it takes more than is shown, and `isOld` true when it has no
 * doctype: browsers draw it by other rules then, and never what is in a `srcdoc`.
 */
export function pageForFrame(path, files, origin) {
  const site = filesOf(files, origin);
  const { bytes } = files.find((file) => file.path === path);
  const page = readPage(textOf(bytes));
  const isOld = page?.compatMode === 'BackCompat';
  const html = page && rewritten(page, addressOf(path, origin), site);
  return { html, isWhole: site.isWhole(), isOld };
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
    const notes = [];
    if (shown.html === null) notes.push(NOT_SHOWN);
    else if (!shown.isWhole) notes.push(NOT_WHOLE);
    if (shown.html !== null && shown.isOld) notes.push(OLD);
    note.hidden = notes.length === 0;
    note.textContent = notes.join(' ');
  };
  choice.value = groups[0].paths[0];
  choice.addEventListener('change', () => show(choice.value));
  show(choice.value);
}
