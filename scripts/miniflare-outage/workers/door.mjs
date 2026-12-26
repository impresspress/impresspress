// The Worker behind the harness's port, in front of the fixture. Other
// programs on a machine may call every port that opens, and a request of
// theirs on the fixture would check D1, build a runtime or write a log line
// like one of the scenario's. So only the harness's own requests go on to the
// fixture: `Deployment.fetch` marks each with `x-harness` (taken off here), and
// the CLI's smoke sends the deploy token with each of its own. Anything else
// is answered here.

export default {
  async fetch(request, env) {
    const mark = request.headers.get("x-harness");
    if (mark !== env.MARK && request.headers.get("x-deploy-token") !== env.DEPLOY_TOKEN) {
      return new Response("not a request of the harness", { status: 403 });
    }
    const own = new Request(request);
    own.headers.delete("x-harness");
    return env.FIXTURE.fetch(own);
  },
};
