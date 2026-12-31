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
const THIS_PAGE =
  'This is the page where you build your site. Type the address of your own site.';

/** The names a computer has for itself, which need no https. */
const THIS_COMPUTER = ['localhost', '127.0.0.1', '[::1]'];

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

/** A key of a site, or the code that makes one. */
const SECRET = /(code|site)_[0-9a-z]{16,}/gi;

/** `typed` without anything that is no part of an address and can be a secret. */
export function withoutSecrets(typed) {
  return typed.replace(/[#?].*$/s, '').replace(SECRET, '');
}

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
  const isNone = /\s/.test(text) || (!hasScheme && (/:\/\//.test(text) || !/[.:]/.test(text)));
  if (isNone && !THIS_COMPUTER.includes(text)) return { problem: NO_ADDRESS };
  let url;
  try {
    url = new URL(hasScheme ? text : `https://${text}`);
  } catch {
    return { problem: NO_ADDRESS };
  }
  if (url.username || url.password) return { problem: WITH_A_NAME };
  if (THIS_COMPUTER.includes(url.hostname)) {
    if (!hasScheme) url = new URL(`http://${text}`);
  } else if (!isHttps) {
    if (OF_A_NETWORK.some((it) => it.test(url.hostname))) return { problem: IN_A_NETWORK };
    if (hasScheme) return { problem: NOT_HTTPS };
  }
  if (url.origin === here) return { problem: THIS_PAGE };
  return { address: url.origin };
}
