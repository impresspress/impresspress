// The page that opens a zip of a site in this browser (`open.rs`). The zip is
// read here, and what is in it is said. Nothing leaves this page before
// somebody presses "Replace it".
//
// A zip is somebody else's file: what it says of itself is shown as text, and
// where it came from is never taken for where this site goes.

import { ZipRefused, amountOf, canReadZips, readZip } from './unzip.js';

const REPLACE = '/b/dev/api/site/replace';
const FILES = '/b/dev/api/site/files/';

/** How often files are sent that are not there yet. */
const ROUNDS = 3;

const TOO_OLD =
  'This browser is too old to open a zip. Update it, or use the newest Chrome, Edge, Firefox or ' +
  'Safari.';
const NO_ZIP = 'This is not a zip. Choose the file that ends in .zip, before it is unpacked.';
const READING = 'Reading the zip.';
const REPLACING = 'Putting the site here.';
const NOT_KEPT = 'This site cannot be opened here, and nothing was replaced:';
const CHANGED =
  'The site that is here was changed meanwhile, in another tab or by an assistant. Nothing was ' +
  'replaced. If you still want to replace it, press again.';
const SIGNED_OUT = 'You have to sign in again first. Nothing was replaced.';
const SIGN_IN = 'Sign in in a new tab';
const THEN_PRESS = ', then press again here.';
const NO_ROOM =
  'There is no room for this site in this browser. Nothing was replaced. Open it in another ' +
  'browser, or at your own site.';
const NO_ANSWER =
  'That did not work. Press again. If it does not help, load this page again and choose the zip ' +
  'once more. This device may also have no room left.';

const takes = (limits) =>
  `In this browser a site has at most ${amountOf(limits)}. Your own site can take more: open the ` +
  'zip there.';

const many = (count) => `${count.toLocaleString()} ${count === 1 ? 'file' : 'files'}`;

const sizeOf = (bytes) =>
  bytes < 1024 * 1024
    ? `${Math.max(1, Math.round(bytes / 1024))} KB`
    : `${(bytes / 1024 / 1024).toFixed(1)} MB`;

/** Whether `file` begins as a zip does. One that cannot be read does not. */
async function isZip(file) {
  try {
    const [p, k] = new Uint8Array(await file.slice(0, 2).arrayBuffer());
    return p === 0x50 && k === 0x4b;
  } catch {
    return false;
  }
}

/** The name of the site at `address`, or `null` where that is none. */
function hostOf(address) {
  try {
    const { protocol, host } = new URL(address);
    return ['https:', 'http:'].includes(protocol) ? host : null;
  } catch {
    return null;
  }
}

async function sha256(bytes) {
  const digest = await crypto.subtle.digest('SHA-256', bytes);
  return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, '0')).join('');
}

export function start(window) {
  const { document } = window;
  const find = (id) => document.getElementById(id);
  const [page, choose, chosen, says, refused, question, ask] = [
    'open',
    'open-choose',
    'open-file',
    'open-says',
    'open-refused',
    'open-question',
    'open-ask',
  ].map(find);
  const [name, size, from, messages, noStart, press, done, isHere] = [
    'open-name',
    'open-size',
    'open-from',
    'open-messages',
    'open-start',
    'open-replace',
    'open-done',
    'open-is-here',
  ].map(find);
  const limits = JSON.parse(page.dataset.limits);

  // The site that the question is about.
  let { here } = page.dataset;
  // The files of the zip that was chosen last, `null` until it is read.
  let files = null;
  let reading = 0;

  /**
   * `parts` are texts and elements. On a phone the button is a whole window
   * below the words, so the page goes to them.
   */
  function say(...parts) {
    says.replaceChildren(...parts);
    if (parts.length > 0) says.scrollIntoView({ block: 'nearest' });
  }

  function named(element, text) {
    const it = document.createElement(element);
    it.textContent = text;
    return it;
  }

  function list(sentences) {
    refused.replaceChildren(...sentences.map((sentence) => named('li', sentence)));
    refused.hidden = sentences.length === 0;
  }

  /** Why the zip `file` is not opened. Its field is empty by then, so it is named. */
  function explain(file, error) {
    if (!(error instanceof ZipRefused)) throw error;
    // A `bdi`, so that its letters move no others.
    const about = error.path ? [' ', named('bdi', error.path)] : [];
    say(named('bdi', file.name), ': ', error.message, ...about);
  }

  async function read(file) {
    if (!(await isZip(file))) throw new ZipRefused(NO_ZIP);
    const zip = await readZip(file, limits, takes);
    const listed = [];
    for (const { path, bytes } of zip.files) {
      listed.push({ path, bytes, sha256: await sha256(bytes), size: bytes.byteLength });
    }
    return { ...zip, files: listed };
  }

  function askAbout(file, zip) {
    files = zip.files;
    name.textContent = file.name;
    const bytes = files.reduce((sum, it) => sum + it.size, 0);
    size.textContent = `${many(files.length)}, ${sizeOf(bytes)}`;
    const host = zip.from && hostOf(zip.from.address);
    from.replaceChildren(
      ...(host
        ? ['This zip was downloaded from ', named('bdi', host), `, version ${zip.from.version}.`]
        : []),
    );
    from.hidden = !host;
    messages.hidden = !zip.messages?.length;
    noStart.hidden = files.some(({ path }) => path === 'index.html');
    say();
    question.hidden = false;
    ask.focus();
  }

  chosen.addEventListener('change', async () => {
    const [file] = chosen.files;
    reading += 1;
    const mine = reading;
    files = null;
    question.hidden = true;
    list([]);
    say();
    if (!file) return;
    say(READING);
    const [zip, error] = await read(file).then(
      (it) => [it],
      (reason) => [null, reason],
    );
    // Another one was chosen since.
    if (mine !== reading) return;
    // So that the same file can be chosen again, once it was mended.
    chosen.value = '';
    if (zip) askAbout(file, zip);
    else explain(file, error);
  });

  /** Send those of the files whose fingerprints are `missing`. */
  async function send(missing) {
    const wanted = new Map(files.map((file) => [file.sha256, file]));
    let sent = 0;
    for (const sha of missing) {
      say(`${REPLACING} ${sent.toLocaleString()} of ${many(missing.length)}.`);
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

  /** The last answer, once there is nothing more to send. */
  async function replace() {
    const body = JSON.stringify({
      expected_site_sha256: here,
      files: files.map(({ path, sha256: sha, size: bytes }) => ({
        path,
        sha256: sha,
        size: bytes,
      })),
    });
    for (let round = 0; ; round += 1) {
      const answer = await window.fetch(REPLACE, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body,
      });
      const said = await answer.json().catch(() => null);
      if (said?.error !== 'missing' || round === ROUNDS) return { status: answer.status, said };
      const stopped = await send(said.files);
      if (stopped) return { status: stopped.status, said: null };
    }
  }

  function show({ status, said }) {
    if (status === 200) {
      say();
      choose.hidden = true;
      question.hidden = true;
      done.hidden = false;
      isHere.focus();
    } else if (said?.error === 'changed') {
      here = said.here;
      say(CHANGED);
    } else if (said?.error === 'refused') {
      question.hidden = true;
      say(named('bdi', name.textContent), ': ', NOT_KEPT);
      list(said.refused);
    } else if (status === 401 || status === 403) {
      const link = named('a', SIGN_IN);
      link.href = '/b/dev/enter';
      link.target = '_blank';
      link.rel = 'noopener';
      say(`${SIGNED_OUT} `, link, THEN_PRESS);
    } else {
      say(status === 507 ? NO_ROOM : NO_ANSWER);
    }
  }

  press.addEventListener('click', async () => {
    press.disabled = true;
    chosen.disabled = true;
    say(REPLACING);
    try {
      show(await replace());
    } catch {
      say(NO_ANSWER);
    }
    press.disabled = false;
    chosen.disabled = false;
    // What is disabled loses the focus. The words stay in sight.
    if (done.hidden) (question.hidden ? chosen : press).focus({ preventScroll: true });
  });

  if (!canReadZips()) {
    chosen.disabled = true;
    say(TOO_OLD);
  }
}

if (typeof document !== 'undefined') start(window);
