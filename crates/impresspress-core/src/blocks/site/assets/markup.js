// The files of a site of pages as a visitor's browser reads them: which file
// an address means, and what is in a page. Nothing here loads or runs anything.
//
// What a page can do online is in `pages_site.rs`, and only that is read here.

const HTML = 'http://www.w3.org/1999/xhtml';
export const SVG = 'http://www.w3.org/2000/svg';
const MATHML = 'http://www.w3.org/1998/Math/MathML';
export const XLINK = 'http://www.w3.org/1999/xlink';

/** The end of the name `path`, in lower case. */
export function kindOf(path) {
  return path.slice(path.lastIndexOf('.') + 1).toLowerCase();
}

export function isPage(path) {
  return ['html', 'htm'].includes(kindOf(path));
}

/** The address that the file at `path` has on the site at `origin`. */
export function addressOf(path, origin) {
  return new URL(path.split('/').map(encodeURIComponent).join('/'), `${origin}/`);
}

/** The address `written` in a place whose addresses start from `base`. */
export function resolve(written, base) {
  try {
    return new URL(written, base);
  } catch {
    return null;
  }
}

/** `text` without what stands for other characters in an address, or `null`. */
export function decoded(text) {
  try {
    return decodeURIComponent(text);
  } catch {
    return null;
  }
}

/**
 * The paths that `address` can mean, in the order the site looks for them. It
 * is the rule of `wafer_block_web::file_names`.
 */
export function fileNames(address) {
  const names = [];
  for (const part of address.pathname.split('/').filter(Boolean)) {
    const name = decoded(part.replace(/%(?![0-9a-f]{2})/gi, '%25'));
    if (name === null || /[/\\\p{Cc}]/u.test(name)) return [];
    if (name.startsWith('.') && name !== '.well-known') return [];
    names.push(name);
  }
  if (names.length === 0) return ['index.html'];
  const path = names.join('/');
  return names.at(-1).lastIndexOf('.') > 0 ? [path] : [path, `${path}.html`, `${path}/index.html`];
}

/** The text of a file. It is served as UTF-8, and only a mark at its start wins over that. */
export function textOf(bytes) {
  const [first, second] = new Uint8Array(bytes, 0, Math.min(2, bytes.byteLength));
  const is = (one, other) => first === one && second === other;
  const encoding = is(0xfe, 0xff) ? 'utf-16be' : is(0xff, 0xfe) ? 'utf-16le' : 'utf-8';
  return new TextDecoder(encoding).decode(bytes);
}

/**
 * The page `text`, or `null` when it cannot be read as a visitor's browser
 * does.
 *
 * There, scripts can run, and what is in a `<noscript>` is text up to its end.
 * `DOMParser` reads elements in it, and can so find another end and other
 * links after it. So it gets an element that is always text, one that the page
 * does not name, and no browser shows either of them.
 */
export function readPage(text) {
  if (/<noscript/i.test(text)) {
    const unused = ['noframes', 'noembed'].find((name) => !new RegExp(name, 'i').test(text));
    if (!unused) return null;
    text = text.replace(/<(\/?)noscript(?=[\s/>])/gi, `<$1${unused}`);
  }
  return new DOMParser().parseFromString(text, 'text/html');
}

/** The drawing or XML file `text`, or `null` when it is not well-formed. */
export function readXml(text) {
  const read = new DOMParser().parseFromString(text, 'application/xml');
  return read.getElementsByTagName('parsererror').length > 0 ? null : read;
}

/** Every element of `root`, with those that a browser draws out of a `<template>`. */
export function* elementsOf(root) {
  const roots = [root];
  // It gets longer while it is gone through.
  for (const one of roots) {
    for (const element of one.querySelectorAll('*')) {
      yield element;
      if (element.content?.querySelectorAll) roots.push(element.content);
    }
  }
}

/**
 * What the addresses in the page `read` start from. The first `<base>` changes
 * that, but not to another site: the policy of the site's pages has
 * `base-uri 'self'`.
 */
export function baseOf(read, address) {
  const written = read.querySelector('base[href]')?.getAttribute('href');
  const base = written === undefined ? null : resolve(written, address);
  return base?.origin === address.origin ? base : address;
}

export function isHtml(element, ...names) {
  return element.namespaceURI === HTML && names.includes(element.localName);
}

/** Whether `element` is an animation that gives a link of a drawing another address. */
export function animatesLink(element) {
  const name = element.namespaceURI === SVG && element.getAttribute('attributeName');
  return Boolean(name) && /^([\w-]+:)?href$/i.test(name.trim());
}

/** The addresses that a press on `element` leads to, as they are written. */
export function linksOf(element) {
  const { namespaceURI: space, localName: name } = element;
  if (space === HTML && name !== 'a' && name !== 'area') return [];
  if (space === SVG && name !== 'a') return [];
  const written = [element.getAttributeNS(XLINK, 'href')];
  // In a file of any other XML only an XLink is a link.
  if ([HTML, SVG, MATHML].includes(space)) written.push(element.getAttribute('href'));
  return written.filter((it) => it !== null);
}
