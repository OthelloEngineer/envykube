# Improvements & Known Issues

Documented during end-to-end testing of the justfile recipes and platform setup.

---

## Architecture Decisions

### [IMPROV-001] Cilium dropped as default dataplane — `just bootstrap` is the primary path

Cilium was evaluated as the single dataplane (CNI + kube-proxy + Gateway API +
Hubble + NetworkPolicy per PLATFORM-SETUP.md §4.2–4.3). After extensive testing,
it was downgraded to an optional/experimental recipe. Reasoning:

**What Cilium provides vs. what the platform actually needs:**

| Cilium feature | Value for this project | Better alternative |
|---|---|---|
| eBPF kube-proxy replacement | No perf difference for 2–5 dev agents | Default kube-proxy (iptables) |
| Gateway API (Cilium) | Redundant — k3d routes host ports through Traefik's loadbalancer | Traefik (k3d default) handles ingress |
| Hubble L3–L7 flows | Nice but OTel + LGTM already gives per-agent traces/metrics/logs | Grafana + Tempo + Loki + Mimir |
| CiliumNetworkPolicy L7 rules | `just netpol` only uses L3/L4 (namespace isolation) | Kubernetes NetworkPolicy |
| Cilium CNI | Basic pod networking | Flannel (k3d default, zero config) |

**What Cilium costs:**

| Cost | Detail |
|---|---|
| TLSRoute CRD patch | Gateway API v1.5.1+ sets `served:false` on v1alpha2; Cilium 1.19 hardcodes v1alpha2. Requires `kubectl patch crd`. Breaks on version bumps. |
| Manual Traefik install | k3d auto-deploy jobs conflict with pre-installed Gateway CRDs. Must delete jobs + helm install manually. |
| Two bootstrap paths | Diverging recipes to maintain, different bugs, different troubleshooting |
| Recipe complexity | `bootstrap-cilium` is ~40 lines of bash; `bootstrap` is 1 line |

**Verdict:** Dropped Cilium. Kept `bootstrap-cilium` as an optional/experimental
recipe for users who want it. `just bootstrap` (flannel + Traefik) is the
recommended default.

### [IMPROV-002] Kubernetes NetworkPolicy replaces CiliumNetworkPolicy for agent isolation

Since Cilium is no longer the default, agent isolation uses native
`NetworkPolicy` (available with both flannel and any CNI). Added a
`network-policy` recipe to the justfile. The existing `just netpol` recipe
remains (Cilium-only).

---

## Remaining Recipe Issues

### [IMPROV-003] `just observability` — k8s-monitoring

The `grafana/k8s-monitoring` (Alloy) chart fails without `cluster.name` and at
least one enabled collector + destination. The recipe expects a
`k8s-monitoring-values.yaml` file that doesn't exist. Added `--set cluster.name`
so the chart installs, but full collection needs a proper values file.

### [IMPROV-004] `just provision` — timeout risk

`vcluster connect --print` occasionally hangs for >2 minutes. Works reliably
on the default flannel cluster; intermittent on Cilium.

---

## Chart Version Drift

### [IMPROV-005] Loki chart v7.0.0

The default `deploymentMode: SimpleScalable` requires object storage. Recipe must
now explicitly set:
- `singleBinary.replicas=1`
- `backend.replicas=0`, `read.replicas=0`, `write.replicas=0`
- `loki.useTestSchema=true` (no schema config provided)

### [IMPROV-006] Tempo chart — deprecated

The `grafana/tempo` chart prints a deprecation warning on every install. Monitor
for replacement chart.

### [IMPROV-007] Grafana chart — deprecated

Same as Tempo. The `grafana/grafana` chart is also deprecated. Both still work
but will stop receiving updates.

---

## Design / Architecture

### [IMPROV-008] `/srv/` paths require root

`kubeconfigs` and `opencodes` were hardcoded to `/srv/agent-kubeconfigs` and
`/srv/agent-opencode`. These require root to create. Changed to
`$HOME/.local/share/` for user-writable paths, but this diverges from the
PLATFORM-SETUP.md design (which assumes a harness service running as root).

### [IMPROV-009] `host.docker.internal` only works inside containers

Static kubeconfigs use `host.docker.internal` as the server address — this only
resolves inside Docker containers (or with `--add-host`). On the host machine,
MCP servers and local tooling need `127.0.0.1` variants of the kubeconfig.

### [IMPROV-010] Mimir-distributed is too heavy for dev

The full `grafana/mimir-distributed` chart deploys 25+ pods (ingester zones,
store-gateway zones, Kafka, MinIO, etc.). For a dev platform, consider
`mimir/single-binary` mode or plain Prometheus. The 48GB Docker cap (from
`just harden`) is too tight with Mimir + Astroshop running simultaneously.

### [IMPROV-011] No DevContainer built

Agents currently run on the bare-metal host. The DevContainer (PLATFORM-SETUP.md
§8) with `workspaceMount` scoping and no Docker socket hasn't been built or
tested.

### [IMPROV-012] Grafana LBAC not configured

The Grafana service account token is a basic `Viewer` role — no label-based
access control (LBAC) scoping per agent namespace. Any agent with the token
can query all telemetry.

### [IMPROV-013] k8sgpt needs separate AI backend

`k8sgpt serve --mcp` requires its own AI provider configuration (OpenAI key,
Ollama, etc.) — it doesn't piggyback on OpenCode's model. The Kubernetes MCP
server (`kubectl-mcp-server`) is a better fit since OpenCode provides the
reasoning.

### [IMPROV-014] Agent isolation — NetworkPolicy vs CiliumNetworkPolicy

`CiliumNetworkPolicy` was tested end-to-end on the Cilium cluster (VALID=True).
With the migration off Cilium, agent isolation uses native `NetworkPolicy`. The
`just netpol` recipe is Cilium-only; a `network-policy` recipe needs to be added
for the default bootstrap path.

### [IMPROV-015] `just harden` kills the cluster

`systemctl restart docker` destroys the running cluster. k3d containers
auto-restart and workloads mostly recover (~2 minutes), but this isn't a
graceful operation. Consider a separate Docker daemon or VM-level cgroups
for the cap.

### [IMPROV-025] Dashboard sync requires a polling terminal

Agent-created Grafana dashboards are synced from vCluster ConfigMaps to the host
Grafana via `just sync-dashboards` (one-shot) or `just watch-dashboards` (loops
every 10s). The latter requires a terminal to hang open. The sync script
(`scripts/sync-dashboards.py`) polls each vCluster's ConfigMaps by shelling out
to `kubectl`, then pushes them to Grafana via the API. This is fragile and
cannot run as a background daemon without supervision.

### [IMPROV-026] Agents should write dashboard ConfigMaps directly to the host cluster

**Current state:** Agents create dashboard ConfigMaps inside their own vCluster
with annotation `platform.agentic-k8s.dev/dashboard: "true"`. The host operator
periodically polls all vClusters, extracts these ConfigMaps, and pushes them to
Grafana. This requires a running sync service (`just watch-dashboards`) and a
separate lifecycle: dashboards persist in Grafana after the agent is gone unless
the sync script explicitly deletes stale ones.

**Proposed approach:** Give each agent a restricted kubeconfig that only allows
`CREATE`, `READ`, `UPDATE`, `DELETE` on ConfigMaps in its own host namespace
(`vc-{name}`). The agent writes the dashboard ConfigMap directly to the host
namespace with label `grafana_dashboard: "1"`. Grafana's sidecar picks it up
automatically — no sync service needed.

**Why this is better:**

1. **No polling service.** `just watch-dashboards` and `scripts/sync-dashboards.py`
   can be deleted entirely.
2. **Lifecycle is automatic.** When `just deprovision` deletes the host namespace
   `vc-{name}`, the dashboard ConfigMap vanishes too. No stale-dashboard cleanup
   logic needed.
3. **Lower latency.** Dashboards appear in Grafana as soon as the ConfigMap is
   created — no 10s polling lag.
4. **Self-service.** Agents update dashboards without depending on a host-side
   daemon being alive.
5. **Security boundary is clear.** The agent can only touch ConfigMaps in its own
   namespace. RBAC is a single `Role` + `RoleBinding` scoped to one namespace,
   one resource, four verbs.

**Implementation sketch:**

```yaml
# Created during just provision, in the host namespace vc-{name}
kind: Role
metadata:
  name: dashboard-writer
  namespace: vc-pool-XX
rules:
  - apiGroups: [""]
    resources: ["configmaps"]
    verbs: ["create", "get", "list", "watch", "update", "patch", "delete"]
---
kind: RoleBinding
metadata:
  name: dashboard-writer
  namespace: vc-pool-XX
subjects:
  - kind: ServiceAccount
    name: default
    namespace: vc-pool-XX
roleRef:
  kind: Role
  name: dashboard-writer
```

An alternative kubeconfig pointing at the host API server (not the vCluster API)
is mounted alongside the existing vCluster kubeconfig. The agent uses it only
for dashboard ConfigMap operations.

### [IMPROV-027] Decision gate: agents must wait for human approval on ADR proposals

**Current state:** Agents operate autonomously within the scope of their issue.
If an agent believes an Architecture Decision Record (ADR) or design change is
warranted (e.g., a breaking interface change, a new dependency, a significant
refactor), there is no formal mechanism to pause work and solicit human input.
The agent either forges ahead or mentions it in a commit message with no
guarantee a human sees it before the PR is opened.

**Proposed approach:** Introduce a **decision gate** protocol. When an agent
encounters a decision it believes requires an ADR:

1. The agent posts a comment on the issue with a structured summary of the
   decision, alternatives considered, and its recommendation. The comment is
   tagged with a machine-readable marker (e.g., `<!-- DECISION-GATE -->`).
2. The agent then **stops work** and polls for a human response.
3. The `comment_router` listener (if extended) or a new `decision_gate` listener
   detects the gate comment and posts an `attention` label, pinging the
   repository owner.
4. The agent resumes only when a human comments with an approved direction (or
   the `attention` label is removed by a human, signalling resolution).
5. If no response arrives within a configurable timeout (e.g., 24 hours), the
   agent re-pings the issue.

**Design considerations:**

- The gate marker must be unambiguous so the agent can detect its own gate
  comments in the conversation stream.
- The reasoning must be structured (problem, options, recommendation) so a human
  can decide quickly without reading the entire codebase.
- The agent should not open a PR while a decision gate is unresolved — the chaos
  gate should not be reachable.
- This is an agent-side behaviour change (prompt engineering + listener support),
  not a platform infrastructure change.

### [IMPROV-028] Multi-repo support for the pool manager

The pool manager currently tracks a single repo (`repo` in `pool-config.json`).
`ensure_labels()` only creates labels on that one repo, and the reconciler only polls
that one repo for `ready`-labeled issues. Issues on other repos (like `website-test`)
are invisible.

The `repos` field in config replaces the singular `repo` / `repoUrl` keys with an
array of repo descriptors. `ensure_labels()` iterates all configured repos.
The reconciler polls all repos for ready-labeled issues. The `Member` state records
which repo an issue belongs to, so `find_by_issue` matches on `(repo, issue_number)`.
The Forgejo client becomes repo-agnostic — every API method accepts `repo: &str`
instead of baking it into the struct.

---

## Quick Fixes Applied (already in justfile)

| Issue | Fix |
|---|---|
| `/srv/` permission denied | Changed to `$HOME/.local/share/` |
| Loki chart v7.0.0 strict validation | Added singleBinary.replicas, zeroed scalable replicas, useTestSchema |
| k8s-monitoring requires cluster.name | Added `--set cluster.name=agent-platform` |

---

## End-to-End Test Results (2026-07-11)

Full system walkthrough: bootstrap → observability → provision 2 agents → deployment → ingress → deprovision.

### What works

| Capability | Status | Notes |
|---|---|---|
| `just bootstrap` | Pass | 3/3 Ready in ~30s, Traefik auto-installs |
| `just observability` | Pass* | LGTM deployed; k8s-monitoring fails (known); Grafana ingress must be applied manually if recipe fails mid-way |
| OTel Collector deployment | Pass | All 3 pipelines (traces/metrics/logs) configured |
| Grafana datasources (Tempo/Loki/Mimir) | Pass | Configured via API |
| `just provision` x2 agents | Pass | NodePorts 30001/30002 assigned |
| `just network-policy` | Pass | NetworkPolicy applied to both agent namespaces |
| Ingress sync through vCluster | Pass | `Ingress` in vCluster → surfaced in host Traefik |
| App accessible via hostname | Pass | `test.agent-alpha.localhost` → HTTP 200 |
| `just deprovision` | Pass | vCluster + namespace + kubeconfig cleanly removed |
| `just prune` | Pass | Cleanup works |
| `just list` | Pass | Shows all active agents |
| vCluster connect | Pass | Proxy-based access works reliably |
| MCP servers | Pass | mcp-grafana v0.17.0, kubectl-mcp-server v1.24.0 ready |

### Faults & Inefficiencies Found

1. **[IMPROV-016] `just observability` is brittle** — k8s-monitoring failure (no collectors config) exits the bash script with `set -e`, so the Grafana ingress at the end of the recipe never gets created. The LGTM backends deploy fine but ingress is missing. Fix: move ingress apply before k8s-monitoring, or make k8s-monitoring conditional.

2. **[IMPROV-017] Static kubeconfig only works in containers** — uses `host.docker.internal` as server address. On the host machine, `vcluster connect` is required. This is by design but means host-side MCP servers can't use the static kubeconfig — they need a `127.0.0.1` variant or `vcluster connect`.

3. **[IMPROV-018] 127.0.0.1 kubeconfig fails with EOF** — even though port 30001 listens and `127.0.0.1` is in the vCluster cert SANs, the kubeconfig with `https://127.0.0.1:30001` gets EOF/timeout from kubectl. Root cause unclear — possibly k3s API server rejecting SNI or network policy interaction.

4. **[IMPROV-019] ResourceQuota too tight for demo workloads** — default `limits.cpu: 6` blocks the Astroshop demo (22 pods × 500m = 11 cores). The quota is correctly protective but the default is restrictive. Agents would need to request a larger quota for real workloads.

5. **[IMPROV-020] No `k8s-monitoring-values.yaml`** — the observability recipe is incomplete without it. The OTel Collector is a manual workaround that works but isn't in the recipe. Either add the collector deployment to `just observability` or create a proper Alloy values file.

6. **[IMPROV-021] `just harden` untested in this run** — the Docker resource cap was applied in a previous run but `systemctl restart docker` didn't fully destroy the cluster (k3d containers auto-restarted). This is a risk: the cap may not survive a Docker daemon upgrade or host reboot if the drop-in isn't persistent.

7. **[IMPROV-022] No observability for vCluster workloads** — the OTel Collector is in the host cluster's `observability` namespace. Agents deploying inside a vCluster need to configure their apps to send OTLP to `otel-collector.observability.svc.cluster.local` (host cluster DNS). This works but is fragile — it requires hardcoding the host cluster namespace. A better approach: the collector could be deployed inside each vCluster via the provision recipe, or a dedicated collector per vCluster namespace.

8. **[IMPROV-023] vcluster CLI version warning** — v0.35.1 installed, v0.35.2 available. Minor but repeated warnings clutter output.

9. **[IMPROV-024] `grafana-token` race condition: health check passes before API is ready** — The `grafana-token` recipe (justfile:231) polls `GET /api/health` until it returns 200, but Grafana's health endpoint can respond 200 before the internal service account API is fully initialized. The subsequent curl to `/api/serviceaccounts/search` returns an empty body (or the connection resets), and the Python JSON parser at line 241 fails with `JSONDecodeError: Expecting value`. This causes the entire `just observability` recipe to fail at the final step — all backends deploy successfully but the `.env` token is never written. **Reproduction:** fresh cluster, first `just observability` run. **Workaround:** wait 30–60 seconds and re-run `just grafana-token`. **Fix:** replace the health-check loop with a readiness check against `/api/serviceaccounts/search` itself (retry until it returns valid JSON with a `serviceAccounts` key), or add a longer post-healthcheck sleep.
