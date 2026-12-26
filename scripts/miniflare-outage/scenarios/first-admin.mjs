// The secrets for the first administrator, on the `impresspress-site` shape,
// whose own code hands nothing on: the Worker takes them from its Env, in a
// deploy, in a fetch and in a cron. What it does with them is core's
// (`auth::bootstrap`); here they arrive, and go nowhere else.
//
// Miniflare gives `env.secret()` a var, as it does a secret. The deployment
// has no password hasher (`harness.mjs`), so a password gets as far as being
// hashed, and a token as far as the check that comes before the new password
// is hashed.

import assert from "node:assert/strict";
import { createHash } from "node:crypto";

import { assertServed, buildsSince } from "./common.mjs";

const EMAIL_KEY = "WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_EMAIL";
const PASSWORD_KEY = "WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_PASSWORD";
const TOKEN_KEY = "WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_TOKEN";

const EMAIL = "root@example.test";
const PASSWORD = "miniflare-first-admin-password-7391";
const token = (name) => `miniflare-first-admin-token-of-the-${name}-0123456789abcdef`;
const sha256 = (text) => createHash("sha256").update(text).digest("hex");

/** The hashes of the tokens that can be entered. */
async function installed(d) {
  const rows = await d.rows('SELECT * FROM "wafer_run__auth__bootstrap_tokens"');
  return rows.map((row) => row.token_hash).sort();
}

/** `secret` is in no log line, no value D1 or KV was sent, no stored setting and none of `answers`. */
async function assertNowhere(d, secret, what, answers = []) {
  await d.settleLogs();
  const settings = await d.rows('SELECT * FROM "impresspress__admin__variables"');
  const places = {
    "the log": d.logs,
    D1: await d.calls(),
    KV: await d.kvCalls(),
    settings,
    "an answer": answers.map((a) => [a.body, ...a.headers]),
  };
  for (const [place, content] of Object.entries(places)) {
    assert.ok(!JSON.stringify(content).includes(secret), `${what}: the secret is in ${place}`);
  }
}

/** Why the site has no administrator, as a deploy reports it. */
const whyNone = (prepared) => JSON.parse(prepared.body).init_report.no_administrator;

/** Enter `value` where a token is entered, as a client without a browser does. */
async function enter(d, value) {
  const page = await d.fetch("/b/auth/bootstrap");
  assertServed(page, "/b/auth/bootstrap");
  const csrf = /name="csrf_token"[^>]*value="([^"]*)"/.exec(page.body)?.[1];
  assert.ok(csrf, "the page has a form token");
  return d.fetch("/b/auth/api/bootstrap", {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({
      csrf_token: csrf,
      token: value,
      email: EMAIL,
      password: PASSWORD,
    }).toString(),
  });
}

export default {
  name: "first-admin",
  shape: "impresspress-site",
  async run(d) {
    // An address alone creates nobody. The deploy goes on and reports it, and
    // the Worker's log says what is missing.
    await d.start("candidate", { vars: { [EMAIL_KEY]: EMAIL } });
    let mark = d.mark();
    const alone = await d.prepare();
    assert.equal(alone.status, 200, `prepare with an address alone: ${alone.body}`);
    assert.equal(whyNone(alone), "password_missing");
    await d.logLine((line) => line.includes("no administrator") && line.includes(PASSWORD_KEY), mark);

    // `wrangler secret put` takes an empty value: that is no password either.
    await d.start("candidate", { vars: { [EMAIL_KEY]: EMAIL, [PASSWORD_KEY]: "" } });
    const empty = await d.prepare();
    assert.equal(empty.status, 200, `prepare with an empty password: ${empty.body}`);
    assert.equal(whyNone(empty), "password_missing");

    // An address that has an account creates nobody. The one in the settings
    // goes before the secret, and the report tells them apart.
    const accounts = '"wafer_run__auth__users"';
    const settings = '"impresspress__admin__variables"';
    await d.rows(`INSERT INTO ${accounts} (id, email, display_name, created_at, updated_at) VALUES ('u9', '${EMAIL}', 'u9', '', '')`);
    await d.start("candidate", { vars: { [EMAIL_KEY]: EMAIL, [PASSWORD_KEY]: PASSWORD } });
    const taken = await d.prepare();
    assert.equal(taken.status, 200, `prepare with a taken address: ${taken.body}`);
    assert.equal(whyNone(taken), "address_taken");
    await d.rows(`INSERT INTO ${settings} (id, key, value, created_at, updated_at) VALUES ('v9', '${EMAIL_KEY}', '${EMAIL}', '', '')`);
    await d.start("candidate", { vars: { [EMAIL_KEY]: "other@example.test", [PASSWORD_KEY]: PASSWORD } });
    const storedTaken = await d.prepare();
    assert.equal(storedTaken.status, 200, `prepare with a stored address: ${storedTaken.body}`);
    assert.equal(whyNone(storedTaken), "stored_address_taken");
    await assertNowhere(d, PASSWORD, "deploys that create nobody", [taken, storedTaken]);

    // What the deploy then says to do: a token in the password's place.
    await d.start("candidate", { vars: { [EMAIL_KEY]: "other@example.test", [TOKEN_KEY]: token("way") } });
    const way = await d.prepare();
    assert.equal(way.status, 200, `prepare with a token: ${way.body}`);
    assert.equal(whyNone(way), "token_not_entered");
    assert.deepEqual(await installed(d), [sha256(token("way"))], "the token in the password's place");
    await d.rows('DELETE FROM "wafer_run__auth__bootstrap_tokens"');
    await d.rows(`DELETE FROM ${settings} WHERE id = 'v9'`);
    await d.rows(`DELETE FROM ${accounts} WHERE id = 'u9'`);

    // An address and a password reach the deploy, which stops at the hasher.
    await d.start("candidate", { vars: { [EMAIL_KEY]: EMAIL, [PASSWORD_KEY]: PASSWORD } });
    const stopped = await d.prepare();
    assert.notEqual(stopped.status, 200, "a deploy that has to hash a password needs the hasher");
    const looksUpTheAddress = (call) => JSON.stringify(call.binds).includes(EMAIL);
    assert.ok((await d.calls()).some(looksUpTheAddress), "the deploy looked the address up");
    await assertNowhere(d, PASSWORD, "deploy with a password", [stopped]);

    // A token reaches the deploy.
    await d.start("candidate", { vars: { [TOKEN_KEY]: token("deploy") } });
    const plan = await d.prepare();
    assert.equal(plan.status, 200, `prepare: ${plan.body}`);
    assert.deepEqual(await installed(d), [sha256(token("deploy"))], "the deploy's token");
    await assertNowhere(d, token("deploy"), "deploy with a token", [plan]);

    // With an administrator there is nothing to report.
    const grant = '"impresspress__admin__user_roles"';
    await d.rows(`INSERT INTO ${grant} (id, user_id, role, created_at, updated_at) VALUES ('g1', 'u1', 'admin', '', '')`);
    const settled = await d.prepare();
    assert.equal(settled.status, 200, `prepare: ${settled.body}`);
    assert.ok(!("no_administrator" in JSON.parse(settled.body).init_report), settled.body);
    await d.rows(`DELETE FROM ${grant} WHERE id = 'g1'`);

    // Without a secret there is nothing to use.
    await d.deploy();
    assertServed(await d.fetch("/b/auth/login"), "without a secret");
    assert.equal((await installed(d)).length, 1, "no other token");

    // One that is set after the deploy reaches the next cold isolate, by a
    // fetch, and the cron after it finds the same runtime.
    await d.start("final", { vars: { [TOKEN_KEY]: token("fetch") } });
    mark = d.mark();
    const login = await d.fetch("/b/auth/login");
    assertServed(login, "with a token");
    assert.ok((await installed(d)).includes(sha256(token("fetch"))), "the fetch's token");
    await d.cron();
    assert.deepEqual(await buildsSince(d, mark), ["prepared"], "a fetch and a cron: one build");
    const refused = await enter(d, token("nobody"));
    assert.equal(refused.status, 401, `another token: ${refused.body}`);
    const accepted = await enter(d, token("fetch"));
    assert.ok(accepted.status >= 500, `the token is right, the hasher missing: ${accepted.status}`);
    await assertNowhere(d, token("fetch"), "fetch with a token", [login, refused, accepted]);

    // And by a cron, with the fetch after it on the same runtime.
    await d.start("final", { vars: { [TOKEN_KEY]: token("cron") } });
    mark = d.mark();
    await d.cron();
    assert.ok((await installed(d)).includes(sha256(token("cron"))), "the cron's token");
    assertServed(await d.fetch("/b/auth/login"), "after the cron");
    assert.deepEqual(await buildsSince(d, mark), ["prepared"], "a cron and a fetch: one build");
    await assertNowhere(d, token("cron"), "cron with a token");
  },
};
