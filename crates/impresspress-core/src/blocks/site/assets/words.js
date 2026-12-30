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

/** What to say when a request came to nothing for no reason of the person's. */
export function problem(status) {
  return isAnswer(status) ? NOT_TAKEN : NO_ANSWER;
}

/** The day and the time of `time`, where and how the reader tells them. */
export function dateOf(time) {
  return new Date(time).toLocaleString(undefined, {
    dateStyle: 'long',
    timeStyle: 'short',
  });
}
