// wafer-run's shared database suite (`wafer_core::interfaces::database::
// conformance`) on the D1 adapter every deployed Worker uses, over Miniflare's
// local D1. The `d1-conformance` shape runs the whole suite for one request and
// answers 200 when every check has passed. A check that does not hold ends the
// request, and its text is in the Worker's log. What D1 does differently from
// the other backends is declared (`impresspress_cloudflare::conformance::
// D1_DIFFERENCES`) and checked as declared.
//
// Nothing is deployed: the suite sets up its own `conf_*` tables on the empty
// database, so the candidate is started and that is all.

import assert from "node:assert/strict";

export default {
  name: "d1-conformance",
  shape: "d1-conformance",
  async run(d) {
    await d.start("candidate");
    const answer = await d.fetchCounted("/");
    assert.equal(answer.status, 200, `the suite did not pass: ${answer.body}`);
    assert.ok(answer.d1Calls.length > 0, "answered 200, but sent D1 nothing");
  },
};
