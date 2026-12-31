// The address of somebody's own site, from what they typed or pasted, which can
// be the whole link that the program printed.
//
// The link ends in the code that makes the key of the site. Neither the code nor
// the key is for this page: of a link only the address of the site is kept.

const NO_ADDRESS = 'Type the address of your site, for example https://bakery.example.';
const NOT_HTTPS =
  'This address has to start with https://. Only a site on this computer works without it.';
const IN_A_NETWORK =
  'This address works only in your own network, and has no https. Open this page on the computer ' +
  'where the program runs and use http://localhost:8090, or use the public address with https.';
const WITH_A_NAME =
  'The address of a site has no @ in it. Type it as you open it in your browser, for example ' +
  'https://bakery.example.';
const NOT_WHOLE =
  'An address starts with https://, with the colon and both slashes, and only once. Type it like ' +
  'https://bakery.example.';
const THIS_PAGE =
  'This is the page where you build your site. Type the address of your own site.';

/** The names a computer has for itself, which need no https. */
const THIS_COMPUTER = ['localhost', '127.0.0.1', '[::1]'];

/** What a program listens on that everybody may reach. No browser opens it. */
const ANY_COMPUTER = ['0.0.0.0', '[::]'];

/** An https:// that lost a part, or that stands there twice. */
const SLIP = /^https?([;,.]?\/|:\/\/https?[:;,.]?\/)/i;

/** Whether only this computer can open `address`. */
export function isOnThisComputer(address) {
  return THIS_COMPUTER.includes(new URL(address).hostname);
}

/** The addresses and names that only a home or an office knows. */
const OF_A_NETWORK = [
  /^(10|192\.168|169\.254|172\.(1[6-9]|2\d|3[01])|100\.(6[4-9]|[7-9]\d|1[01]\d|12[0-7]))\.[\d.]+$/,
  /^\[f[cde]/,
  /\.(local|lan|home|internal|home\.arpa)$/,
  /^[^.[]+$/,
];

/**
 * A key of a site, or the code that makes one, also with spaces in it. Each has
 * 32 digits of an alphabet without i, l, o and u (`keys.rs`), and no name of a
 * host has so many of them behind such a beginning. That matters: this is
 * looked for at each letter somebody types, and what is typed after a cut would
 * go on from what is left.
 */
const SECRET = /(code|site)_[0-9a-hjkmnp-tv-z\s]{24,}/gi;

/** `typed` without a key or a code; the very same when there is none. */
export function withoutSecrets(typed) {
  // The marks around it can be written with a `%`.
  const plain = typed.replace(/%(5f|23|20)/gi, decodeURIComponent);
  const kept = plain.replace(SECRET, '');
  return kept === plain ? typed : kept;
}

/** The part of `text` that names a host, with its port. */
const hostIn = (text) => text.replace(/^https?:\/*/i, '').split(/[/?#]/)[0];

/**
 * What `typed` says about where a site is: `{address}`, the origin and nothing
 * more, or `{problem}`, a sentence for whoever typed it. `here` is the origin of
 * this page.
 */
export function siteAddress(typed, here) {
  const text = withoutSecrets(typed).trim();
  const isHttps = /^https:/i.test(text);
  const hasScheme = isHttps || /^http:/i.test(text);
  // A browser takes a space into a name, as %20, and a word alone is one of a
  // network only when more says that it is an address.
  if (SLIP.test(text)) return { problem: NOT_WHOLE };
  const name = hostIn(text);
  const isWord = !/[.:]/.test(name) && !THIS_COMPUTER.includes(name.toLowerCase());
  if (/\s/.test(name) || (!hasScheme && (/:\/\//.test(text) || isWord))) {
    return { problem: NO_ADDRESS };
  }
  let url;
  try {
    url = new URL(hasScheme ? text : `https://${text}`);
  } catch {
    return { problem: NO_ADDRESS };
  }
  if (url.username || url.password) return { problem: WITH_A_NAME };
  if (ANY_COMPUTER.includes(url.hostname)) url.hostname = 'localhost';
  if (THIS_COMPUTER.includes(url.hostname)) {
    // Not `url.protocol`, which would lose the port 443.
    if (!hasScheme) url = new URL(`http://${url.hostname}${name.match(/:\d+$/) ?? ''}`);
  } else if (!isHttps) {
    if (OF_A_NETWORK.some((it) => it.test(url.hostname))) return { problem: IN_A_NETWORK };
    if (hasScheme) return { problem: NOT_HTTPS };
  }
  if (url.origin === here) return { problem: THIS_PAGE };
  return { address: url.origin };
}

/**
 * The host of `address` for a person to read, who typed `typed`. One with
 * letters such as an umlaut has a second name, in plain letters, and that is
 * where the browser goes. Letters of another alphabet can look like ours, so
 * the typed name never stands there alone.
 */
export function hostToRead(address, typed) {
  const { host } = new URL(address);
  const name = hostIn(typed.trim());
  const isInOtherLetters = /^[\p{L}\p{M}\p{N}.:-]+$/u.test(name) && /[^\x00-\x7f]/.test(name);
  // The marks keep letters that run from right to left to themselves.
  return isInOtherLetters ? `\u2068${name}\u2069 (${host})` : host;
}
