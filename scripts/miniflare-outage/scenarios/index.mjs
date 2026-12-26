// Every scenario `run.mjs` knows, in the order it runs them. A new scenario
// is a module here exporting `{ name, shape, run(deployment) }`, added below.
// Optionally also `vars`, Worker vars for every version it deploys, and
// `outbound(request)`, which returns the `Response` to each fetch the Worker
// sends out.

import budgetRehearsal from "./budget-rehearsal.mjs";
import d1Conformance from "./d1-conformance.mjs";
import dynamicGate from "./dynamic-gate.mjs";
import dynamicPath from "./dynamic-path.mjs";
import deploySmoke from "./deploy-smoke.mjs";
import firstAdmin from "./first-admin.mjs";
import gateOutage from "./gate-outage.mjs";
import healthBlockInit from "./health-block-init.mjs";
import healthDegraded from "./health-degraded.mjs";
import healthFailed from "./health-failed.mjs";
import healthStale from "./health-stale.mjs";
import healthStalePlan from "./health-stale-plan.mjs";
import networkLimits from "./network-limits.mjs";
import permanentFault from "./permanent-fault.mjs";
import preparedImpresspressSite from "./prepared-impresspress-site.mjs";
import preparedWaferSite from "./prepared-wafer-site.mjs";
import stalePlan from "./stale-plan.mjs";

export default [
  preparedWaferSite,
  preparedImpresspressSite,
  gateOutage,
  permanentFault,
  dynamicPath,
  dynamicGate,
  stalePlan,
  budgetRehearsal,
  healthDegraded,
  healthStale,
  healthStalePlan,
  healthFailed,
  healthBlockInit,
  networkLimits,
  firstAdmin,
  d1Conformance,
  deploySmoke,
];
