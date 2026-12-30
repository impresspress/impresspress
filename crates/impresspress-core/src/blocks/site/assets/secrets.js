// The secrets of a site, which its owner's browser makes: its key, and the
// one-time code that makes the first one. `keys.rs` demands exactly this shape.

/** Crockford's base32, in lower case: no letter looks like a digit. */
const DIGITS = '0123456789abcdefghjkmnpqrstvwxyz';

/** A new secret, 160 random bits. `prefix` is `site_` for a key and `code_` for a code. */
export function make(prefix) {
  // 32 digits, so each byte gives one of them five random bits.
  const bytes = crypto.getRandomValues(new Uint8Array(32));
  return prefix + Array.from(bytes, (byte) => DIGITS[byte % DIGITS.length]).join('');
}

/** The SHA-256 of `text`, as 64 hex digits. */
export function fingerprint(text) {
  return sha256(new TextEncoder().encode(text));
}

/** The SHA-256 of `bytes`, as 64 hex digits. */
export async function sha256(bytes) {
  const digest = await crypto.subtle.digest('SHA-256', bytes);
  return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, '0')).join('');
}
