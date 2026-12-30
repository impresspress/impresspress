// What the scripts of the page say in the same words, and when.

const NO_ANSWER = 'The site did not answer. Please check your connection and try again.';
const NOT_TAKEN = 'The site did not take this. Please close this page and open it again.';
export const DID_NOT_ANSWER = 'The site did not answer before. This page shows what is online now.';
export const CHANGED_MEANWHILE =
  'The site was changed in the meantime. Look again at what is online now, and then decide.';

/** Whether the site answered, so that it is known what became of a request. */
export function isAnswer(status) {
  return status > 0 && status < 500;
}

/** How often it is said how far something is. A bar shows each step. */
export const MS_BETWEEN = 5000;

/** `count` of something, whose name for a single one is `one`. */
export function many(count, one, more) {
  return `${count.toLocaleString()} ${count === 1 ? one : more}`;
}

/** How large `bytes` is. */
export function sizeOf(bytes) {
  return bytes < 1024 * 1024
    ? `${Math.max(1, Math.round(bytes / 1024))} KB`
    : `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

/** What to say when a request came to nothing for no reason of the person's. */
export function problem(status) {
  return isAnswer(status) ? NOT_TAKEN : NO_ANSWER;
}

/**
 * `text` for a place in a sentence. Between these marks, letters that run from
 * right to left do not move the words around them. A mark of this sort in a
 * file's name is shown as an unknown letter, so that it moves nothing either.
 */
export function isolated(text) {
  return `\u2068${text.replace(/[\u202a-\u202e\u2066-\u2069]/g, '\ufffd')}\u2069`;
}

/** The day and the time of `time`, where and how the reader tells them. */
export function dateOf(time) {
  return isolated(
    new Date(time).toLocaleString(undefined, {
      dateStyle: 'long',
      timeStyle: 'short',
    }),
  );
}
