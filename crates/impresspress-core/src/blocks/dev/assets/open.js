// The page that opens a zip of a site in this browser (`open.rs`). The zip is
// read here, and what is in it is said. Nothing leaves this page before
// somebody presses "Replace it".
//
// A zip is somebody else's file: what it says of itself is shown as text, and
// where it came from is never taken for where this site goes.

import { inWords, listed, named, putHere, whyNot } from './replace.js';
import { ZipRefused, amountOf, canReadZips, readZip } from './unzip.js';

const TOO_OLD =
  'This browser is too old to open a zip. Update it, or use the newest Chrome, Edge, Firefox or ' +
  'Safari.';
const NO_ZIP = 'This is not a zip. Choose the file that ends in .zip, before it is unpacked.';
const READING = 'Reading the zip.';
const REPLACING = 'Putting the site here.';
const NOT_KEPT = 'This site cannot be opened here, and nothing was replaced:';
const NO_ROOM =
  'There is no room for this site in this browser. Nothing was replaced. Open it in another ' +
  'browser, or at your own site.';
const NO_ANSWER =
  'That did not work. Press again. If it does not help, load this page again and choose the zip ' +
  'once more. This device may also have no room left.';

const takes = (limits) =>
  `In this browser a site has at most ${amountOf(limits)}. Your own site can take more: open the ` +
  'zip there.';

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

  function list(sentences) {
    refused.replaceChildren(...sentences.map((sentence) => named(document, 'li', sentence)));
    refused.hidden = sentences.length === 0;
  }

  /** Why the zip `file` is not opened. Its field is empty by then, so it is named. */
  function explain(file, error) {
    if (!(error instanceof ZipRefused)) throw error;
    // A `bdi`, so that its letters move no others.
    const about = error.path ? [' ', named(document, 'bdi', error.path)] : [];
    say(named(document, 'bdi', file.name), ': ', error.message, ...about);
  }

  async function read(file) {
    if (!(await isZip(file))) throw new ZipRefused(NO_ZIP);
    const zip = await readZip(file, limits, takes);
    return { ...zip, files: await listed(zip.files) };
  }

  function askAbout(file, zip) {
    files = zip.files;
    name.textContent = file.name;
    size.textContent = inWords(files);
    const host = zip.from && hostOf(zip.from.address);
    from.replaceChildren(
      ...(host
        ? ['This zip was downloaded from ', named(document, 'bdi', host), `, version ${zip.from.version}.`]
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

  function show({ status, said }) {
    if (status === 200) {
      say();
      choose.hidden = true;
      question.hidden = true;
      done.hidden = false;
      isHere.focus();
    } else if (said?.error === 'refused') {
      question.hidden = true;
      say(named(document, 'bdi', name.textContent), ': ', NOT_KEPT);
      list(said.refused);
    } else {
      here = said?.here ?? here;
      say(...whyNot(document, { status, said }, { noRoom: NO_ROOM, noAnswer: NO_ANSWER }));
    }
  }

  press.addEventListener('click', async () => {
    press.disabled = true;
    chosen.disabled = true;
    say(REPLACING);
    try {
      const progress = (sent) => say(`${REPLACING} ${sent}`);
      show(await putHere(window, { here, files, from: null, progress }));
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
