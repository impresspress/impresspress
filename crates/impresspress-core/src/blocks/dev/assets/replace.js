// Puts a site in the place of the one that is in this browser, for the pages that
// open a zip (`open.js`) and that take a site which is online (`change.js`). The
// other side is `replace.rs`. Nobody calls it before somebody has said yes.

const REPLACE = '/b/dev/api/site/replace';
const FILES = '/b/dev/api/site/files/';

/** How often files are sent that are not there yet. */
const ROUNDS = 3;

const CHANGED =
  'The site that is here was changed meanwhile, in another tab or by an assistant. Nothing was ' +
  'replaced. If you still want to replace it, press again.';
const SIGNED_OUT = 'You have to sign in again first. Nothing was replaced.';
const SIGN_IN = 'Sign in in a new tab';
const THEN_PRESS = ', then press again here.';

const many = (count) => `${count.toLocaleString()} ${count === 1 ? 'file' : 'files'}`;

const sizeOf = (bytes) =>
  bytes < 1024 * 1024
    ? `${Math.max(1, Math.round(bytes / 1024))} KB`
    : `${(bytes / 1024 / 1024).toFixed(1)} MB`;

/** How much `files` are, such as "7 files, 30 KB". */
export const inWords = (files) =>
  `${many(files.length)}, ${sizeOf(files.reduce((sum, it) => sum + it.size, 0))}`;

/** An `element` that says `text`. */
export function named(document, element, text) {
  const it = document.createElement(element);
  it.textContent = text;
  return it;
}

async function sha256(bytes) {
  const digest = await crypto.subtle.digest('SHA-256', bytes);
  return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, '0')).join('');
}

/** `files`, `[{path, bytes}]`, each with its fingerprint and its size. */
export async function listed(files) {
  const all = [];
  for (const { path, bytes } of files) {
    all.push({ path, bytes, sha256: await sha256(bytes), size: bytes.byteLength });
  }
  return all;
}

/** Send those of `files` whose fingerprints are `missing`. */
async function send(window, files, missing, progress) {
  const wanted = new Map(files.map((file) => [file.sha256, file]));
  let sent = 0;
  for (const sha of missing) {
    progress(`${sent.toLocaleString()} of ${many(missing.length)}.`);
    const answer = await window.fetch(FILES + sha, {
      method: 'POST',
      headers: { 'Content-Type': 'application/octet-stream' },
      body: wanted.get(sha).bytes,
    });
    if (!answer.ok) return answer;
    sent += 1;
  }
  return null;
}

/**
 * Put `files`, as `listed` gives them, in the place of the site whose fingerprint
 * is `here`. `from` is where they are online, `{address, version, published_at}`, or
 * `null`. `progress` is told how far it is. Answers the last answer, `{status, said}`,
 * once there is nothing more to send.
 */
export async function putHere(window, { here, files, from, progress }) {
  const body = JSON.stringify({
    expected_site_sha256: here,
    files: files.map(({ path, sha256: sha, size }) => ({ path, sha256: sha, size })),
    from,
  });
  for (let round = 0; ; round += 1) {
    const answer = await window.fetch(REPLACE, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body,
    });
    const said = await answer.json().catch(() => null);
    if (said?.error !== 'missing' || round === ROUNDS) return { status: answer.status, said };
    const stopped = await send(window, files, said.files, progress);
    if (stopped) return { status: stopped.status, said: null };
  }
}

/**
 * Why nothing was replaced, as texts and elements: what to say about an answer
 * that is neither a 200 nor names what the site is refused for. `noRoom` and
 * `noAnswer` are what the page says of those two.
 */
export function whyNot(document, { status, said }, { noRoom, noAnswer }) {
  if (said?.error === 'changed') return [CHANGED];
  if (status === 401 || status === 403) {
    const link = named(document, 'a', SIGN_IN);
    link.href = '/b/dev/enter';
    link.target = '_blank';
    link.rel = 'noopener';
    return [`${SIGNED_OUT} `, link, THEN_PRESS];
  }
  return [status === 507 ? noRoom : noAnswer];
}
