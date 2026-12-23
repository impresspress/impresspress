// The network block's five limits (`WAFER_RUN__NETWORK__*`) on a Worker, on
// the `network-limits` shape. Its block `miniflare/limits-probe` fetches an
// upstream (`outbound`, below), once as a buffered request and once as a
// streamed one, and reports how much of the body reached it and what ended it
// early. The fixture sets the limits (`CONFIG` in `fixture/src/lib.rs`): at
// most 1,000 bytes, 1 s to connect, 1 s for each read, 3 s for a buffered and
// 3 s for a streamed request in total.
//
// The same table on a runtime of the packaged plan and on one built from the
// database: each initializes the network block, which applies the limits.

import assert from "node:assert/strict";

import { sleep } from "../harness.mjs";

import { assertServed, buildsSince } from "./common.mjs";

/** Longer than every limit, with time to spare on a slow runner. */
const ENDS_WITHIN_MS = 5_000;

/** A body that sends chunks of these sizes, `everyMs` apart, and then ends or stays open. */
function body(sizes, { everyMs = 0, staysOpen = false } = {}) {
  return new ReadableStream({
    async start(controller) {
      for (const size of sizes) {
        controller.enqueue(new Uint8Array(size));
        await sleep(everyMs);
      }
      if (!staysOpen) controller.close();
    },
  });
}

/** What the upstream answers, by case. */
const UPSTREAM = {
  // As large as the limit.
  small: () => new Response(new Uint8Array(1_000)),
  // One byte more, in two chunks and without a length header.
  large: () => new Response(body([600, 401], { everyMs: 50 })),
  // Not even a response head.
  silent: () => new Promise(() => {}),
  // A head and ten bytes, then nothing more.
  stalled: () => new Response(body([10], { staysOpen: true })),
  // A byte every 250 ms, so each read is in time, for ten seconds.
  trickling: () => new Response(body(Array(40).fill(1), { everyMs: 250 })),
};

const TOO_LARGE = "response body exceeds cap of 1000 bytes";
// `fetch` does not report the connection, so the head has the limits to
// connect and to read together.
const NO_HEAD = "no response within 2s";
const NO_DATA = "no response data within 1s";

/**
 * What the block has to report: how many bytes reached it, from least to most,
 * and the error. Each limit has its own text, so no case passes because
 * another limit ended it.
 */
const EXPECTED = {
  "buffered/small": { bytes: [1_000, 1_000], error: "" },
  "streamed/small": { bytes: [1_000, 1_000], error: "" },
  "buffered/large": { bytes: [0, 0], error: TOO_LARGE },
  "streamed/large": { bytes: [600, 1_000], error: TOO_LARGE },
  "buffered/silent": { bytes: [0, 0], error: NO_HEAD },
  "streamed/silent": { bytes: [0, 0], error: NO_HEAD },
  "buffered/stalled": { bytes: [0, 0], error: NO_DATA },
  "streamed/stalled": { bytes: [10, 10], error: NO_DATA },
  "buffered/trickling": {
    bytes: [0, 0],
    error: "request timed out (the total covers every redirect hop)",
  },
  "streamed/trickling": { bytes: [1, 39], error: "response not complete within 3s" },
};

/** The block's report on `request` (`buffered/<case>` or `streamed/<case>`). */
async function check(d, request, what) {
  const path = `/limits/${request}`;
  const answer = await d
    .fetch(path, { signal: AbortSignal.timeout(ENDS_WITHIN_MS) })
    .catch((error) => assert.fail(`${what}: ${path}: no answer in ${ENDS_WITHIN_MS} ms: ${error}`));
  assertServed(answer, `${what}: ${path}`);
  const { ok, bytes, error } = JSON.parse(answer.body);
  const expected = EXPECTED[request];
  assert.deepEqual(
    { ok, error },
    { ok: expected.error === "", error: expected.error },
    `${what}: ${path}: ${answer.body}`,
  );
  const [least, most] = expected.bytes;
  assert.ok(bytes >= least && bytes <= most, `${what}: ${path}: ${answer.body}`);
}

/** Every case, on a cold isolate that has to build `runtime`. */
async function checkAll(d, runtime) {
  const mark = d.mark();
  const what = `on the ${runtime} runtime`;
  // A page first: it builds the runtime, which is no part of a case's time.
  assertServed(await d.fetch("/b/auth/login"), `${what}: /b/auth/login`);
  // At once: each request has its own timers and its own fetch.
  const checks = await Promise.allSettled(
    Object.keys(EXPECTED).map((request) => check(d, request, what)),
  );
  const failed = checks.flatMap(({ reason }) => (reason ? [reason.message] : []));
  assert.deepEqual(failed, [], `${what}: cases that did not go as they have to`);
  assert.deepEqual(await buildsSince(d, mark), [runtime], `${what}: the isolate's one build`);
}

export default {
  name: "network-limits",
  shape: "network-limits",
  outbound: (request) => UPSTREAM[new URL(request.url).pathname.slice(1)](),
  async run(d) {
    await d.deploy();
    await checkAll(d, "prepared");

    // An isolate whose packaged plan is stale builds from the database.
    await d.bumpConfigStamp();
    await d.restart();
    await checkAll(d, "dynamic");
  },
};
