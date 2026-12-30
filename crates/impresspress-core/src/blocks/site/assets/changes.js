// The files of a new version: what names them at the site, and the way there.

import { sha256 } from './secrets.js';

const AT_A_TIME = 3;

/** `files`, each with its fingerprint and size. */
export function listOf(files) {
  return Promise.all(
    files.map(async ({ path, bytes }) => ({
      path,
      sha256: await sha256(bytes),
      size: bytes.byteLength,
      bytes,
    })),
  );
}

/**
 * Send those of `files` whose fingerprints are in `missing`, a few at a time.
 * Each that has arrived leaves `missing`, so doing this again goes on where it
 * stopped. `put` sends one and gives the status of the answer.
 *
 * The first that does not arrive stops it, and is returned as
 * `{status, file}`. `null` when all arrived.
 */
export async function sendMissing(files, missing, put, onSent) {
  const waiting = files.filter(
    (file, at) =>
      missing.has(file.sha256) && files.findIndex((it) => it.sha256 === file.sha256) === at,
  );
  let stopped = null;
  const sendSome = async () => {
    while (!stopped && waiting.length > 0) {
      const file = waiting.shift();
      const status = await put(file);
      if (status === 204) {
        missing.delete(file.sha256);
        onSent();
      } else {
        stopped ??= { status, file };
      }
    }
  };
  await Promise.all(Array.from({ length: AT_A_TIME }, sendSome));
  return stopped;
}
