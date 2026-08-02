# Agent Harness Evaluation

Survey of coding-agent harnesses as alternatives to OpenCode, scored against this
platform's constraints. Written 2026-07-30.

> **Claim provenance.** The "Current coupling" section is verified against this
> repository's source. Everything about third-party harnesses comes from their upstream
> docs and secondary sources as of 2026-07-30 — treat it as a starting point for a spike,
> not as verified behaviour. Items needing confirmation are listed under
> [Open questions](#open-questions).

## Why this matters

The platform's premise is that harness quality is the independent variable — a better
harness lets a smaller model iterate usefully. That makes the harness a component we
should be able to swap and measure, not a fixed dependency. Today it is a fixed
dependency: `pool-manager` shells out to a specific binary with a specific argv.

## Current coupling surface

Verified against source:

| Coupling | Location | Detail |
|---|---|---|
| Prompt delivery | `crates/pool-manager/src/agent.rs:40` | Shells out `opencode run --session <sid> <text> --print-logs` with `OPENCODE_SERVER_URL` |
| Why shell-out, not HTTP | `crates/pool-manager/src/agent.rs:7` | "The HTTP session API's queue delivery mode does not trigger model execution" |
| Port convention | `crates/pool-manager/src/agent.rs:18` | `32000 + index` |
| Liveness probe | `crates/pool-manager/src/agent.rs:119` | `curl -X POST /api/session`, expects HTTP 200 |
| Silent-failure mode | `crates/pool-manager/src/vcluster.rs:95` | Connection on the opencode port succeeds but the card "silently goes nowhere" |
| In-pod server | `.devcontainer/start-openchamber.sh` | `opencode serve --port 4096` plus `openchamber serve --port 3000` |
| Model + provider | `opencode.jsonc` | DeepSeek via `@ai-sdk/openai-compatible`, `enabled_providers` allowlist |
| Permission gating | `opencode.jsonc` | `permission.bash` glob deny-list for `port-forward`, `LoadBalancer`, `delete --all` |
| MCP servers | `opencode.jsonc` | `mcp-grafana` and `kubectl-mcp-server` |
| Telemetry | `opencode.jsonc` | `@devtheops/opencode-plugin-otel` |
| Per-agent UI | `docs/single-pane-of-glass.md` | OpenChamber, pointed at the OpenCode HTTP server |

Two known pain points motivate the survey:

1. **Prompt delivery is a workaround.** The documented queue-delivery bug forces a
   per-prompt subprocess instead of using the HTTP API directly.
2. **Model config is silently ignorable.** `opencode serve` has been observed ignoring the
   mounted model config and running a rate-limited free model, with agents stalling
   silently rather than erroring.

A third limitation is acknowledged in `opencode.jsonc` itself: bash-string matching cannot
inspect applied YAML, so a LoadBalancer Service created via `kubectl apply -f svc.yaml`
is not caught by the deny-list.

## Evaluation criteria

Derived from the platform's actual constraints:

| Criterion | Why it binds |
|---|---|
| **Remote API** | Agents run in pods. `pool-manager` has no shared filesystem with them. |
| **Structured events** | Autonomous operation needs a reliable "agent is settled" signal, not process exit. |
| **Mid-flight steering** | Forgejo issue/PR comments must reach an already-working session. |
| **Provider-agnostic** | Digital sovereignty: OpenAI-compatible endpoints, vLLM, Ollama, llama.cpp. |
| **Permission gating** | The kubectl deny-list is policy, not advice. |
| **MCP or equivalent** | Two MCP servers in use today. |
| **Token-efficient tools** | Small models degrade as the tool surface grows. |
| **Traceability** | A human must be able to follow a long-running agent's conversation that was *started by automation*. See [Traceability and progress](#traceability-and-progress). |

## Comparison

| Harness | Lang / License | Remote API | Provider-agnostic | Permission gating | MCP |
|---|---|---|---|---|---|
| **Goose** | Rust / Apache-2.0 | `goosed` REST+SSE, 103 endpoints; `goose serve` → ACP over HTTP/WS planned | Yes, incl. Ollama/local | Via extensions | Native — stdio, builtin, streamable_http |
| **Codex CLI** | Rust / Apache-2.0 | App Server: bidirectional JSON-RPC 2.0 + WebSocket, `--remote`, `codex exec-server` | Yes, `config.toml` `model_providers` | Sandbox + approval policy | Yes |
| **OpenHands** | Python / MIT | Agent Server REST API, multi-agent-per-host | Yes — vLLM, Ollama, any OAI-compatible | Sandboxed runtime | Yes |
| **PI** | TS / MIT | RPC over stdio only — no HTTP | Yes, `registerProvider` | `tool_call` hook, DIY | No — community adapter |
| **OpenCode** (current) | TS / MIT | `opencode serve`, OpenAPI | Yes | Declarative bash globs | Native |
| **Continue** (`cn`) | TS / Apache-2.0 | Headless `-p`, weak server story | Yes, first-class Ollama | Declarative `permissions.yaml` | Yes |
| **Claude Agent SDK** | TS / Python | `-p --output-format stream-json`, SDK | **No** — Anthropic-bound | Best-in-class hooks | Native |
| **AgentAPI** (wrapper) | Go / MIT | Unified HTTP over 11 harnesses | Inherits | Inherits | Inherits |

## Candidate notes

### Goose — closest drop-in

Has what PI lacks: a real HTTP API with SSE, many concurrent sessions, and per-session
extension enable/disable, which maps onto a pool where each agent needs a different MCP
surface. The two existing MCP servers move over unchanged.

**Recipes** are YAML bundling instructions, required extensions, parameters and retry
logic — close in shape to the `.chaos.yaml` plus AGENTS.md pattern, with the chaos-retry
loop expressible declaratively.

Risk: the 103-endpoint bespoke API is mid-consolidation into a single `goose serve`
speaking ACP over HTTP/WebSocket. Building against today's surface means building against
something scheduled to change.

### Codex CLI — best-engineered transport

The App Server is a documented bidirectional JSON-RPC 2.0 protocol that OpenAI extracted
so one agent core powers CLI, desktop, IDE and web — a real protocol with real consumers
rather than a bolted-on automation mode. WebSocket transport, a `--remote` flag, and an
experimental `codex exec-server` for headless plus remote. `codex exec --json` gives a
JSONL event stream for the one-shot path.

Sovereignty works via `config.toml` `model_providers` (`base_url`, `env_key`, `wire_api`).
Documented caveat: custom OpenAI-compatible gateways outside Codex's built-in OSS mode
must be *behaviourally* compatible, and troubleshooting cost is higher. A hosted DeepSeek
endpoint should be fine; a homegrown vLLM gateway is where this bites.

### OpenHands — strongest autonomous and forge story

Its Agent Server is a REST API explicitly for running multiple agents on a single machine
— which is `pool-manager`'s job description. Headless `-t` / `--headless` / `--resume`.
MIT, provider-agnostic including vLLM and Ollama.

It already implements the comment-trigger pattern this platform hand-rolls: an
`@openhands-agent` comment or a `fix-me` label fires the resolver.

Two objections. Forgejo/Gitea support is an open request (issue #9354), not a feature —
even self-hosted GitLab still has hardcoded `gitlab.com` references (issue #7055), so the
forge layer stays ours. And it wants a sandbox container plus a headless browser per agent,
which may be redundant given each agent already gets a vCluster.

### PI — best harness to reshape

Covered in full separately; summary of fit:

- `steer` / `follow_up` are first-class RPC commands — exactly the semantics currently
  hand-rolled around the queue-delivery bug.
- `agent_settled` is distinct from `agent_end` and means no retry, compaction or
  continuation is pending — the edge the state machine wants.
- `--provider` / `--model` on argv cannot be silently ignored the way a config file in a
  search path can, which addresses the model-config blocker structurally.
- The `tool_call` hook receives mutable `event.input` and can `return { block: true, reason }`.
  That reimplements the deny-list *and* fixes the YAML-inspection gap, since a hook can open
  the referenced file. Note a native allow/deny policy-file feature is only an open request
  upstream (issue #4459).

Cost: no HTTP server at all. RPC is strictly JSONL over stdin/stdout, so the transport is
ours to build — see [the shim pattern](#kagent--prior-art-for-the-transport).

### kagent — prior art for the transport

Not a harness. A CNCF Sandbox, Kubernetes-native orchestrator *of* harnesses from Solo.io,
which has independently arrived at this platform's design: agents and tools as CRDs driven
by kubectl, and an `AgentHarness` CRD whose entire job is provisioning and
lifecycle-managing a long-running remote coding-agent sandbox.

The load-bearing detail: because its substrate only exposes network ingress, kagent runs an
in-sandbox **`acp-shim` that bridges the agent's stdio ACP server to a WebSocket
endpoint**. That is precisely the missing piece for any stdio-only harness, PI included.
Sessions are multiplexed as ACP sessions inside one long-lived actor.

Caveats: supported backends are OpenClaw and Hermes, not OpenCode, PI or Goose; and it
builds on Solo.io's "Agent Substrate", whose OSS-versus-commercial split needs checking.

Transferable regardless of adoption: **stdio ACP inside the pod, WebSocket out.**

### Continue — keeps permissions declarative

The permission model is close to a 1:1 match for the current OpenCode deny globs:
`--exclude "Bash(npm install*)"`, `--allow "Write(**/*.ts)"`, persisted in
`~/.continue/permissions.yaml`. Headless `cn -p`, first-class Ollama. Weaker remote API
story, so it is the right answer only if declarative permission policy is the thing we most
fear losing.

### AgentAPI — a hedge, not a foundation

Unifies eleven harnesses (Claude Code, Goose, Aider, Gemini, Amp, Codex, OpenCode, Cursor
CLI, Copilot, AmazonQ, Auggie) behind four HTTP endpoints plus an SSE stream.

But it works by running an in-memory terminal emulator, converting API calls to keystrokes
and diffing screen output into messages. There is no structured mode, and its own docs warn
that TUI changes leak into parsed output. For unattended autonomous runs that is a bad
foundation, and it is a strict downgrade from the structured `opencode serve` API already
in use. Only value: A/B-ing harnesses behind one interface during evaluation.

### Ruled out

| Harness | Reason |
|---|---|
| Claude Agent SDK | Anthropic-model-bound; conflicts with the sovereignty requirement. Note also the 2026-06-15 billing split moving programmatic use to a separate credit pool. |
| Aider | Scriptable and local-model friendly, but no server or steering model. |
| SWE-agent / mini-swe-agent | Batch and benchmark-oriented. Useful for *evaluating* harnesses against the thesis, not for long-lived pods. |
| Amp, Cursor CLI, Copilot CLI | Proprietary or hosted-model; sovereignty conflict. |

## Traceability and progress

### The problem

Sessions driven programmatically by `pool-manager` are **not visible in OpenChamber's web
UI**, so there is no way to follow the conversation of a long-running agent that was started
from a Forgejo issue. This is a defect in OpenChamber, not something to design around here.

The generalisable lesson is what to screen candidates on:

> **Is the UI a client of the same session store the automation drives?**

Where the answer is no, the UI keeps a second, competing notion of what a session is — and
any harness with that shape can reproduce this failure in a new costume.

### Scored on that question

| Tool | UI type | Shares sessions with API? | Live progress channel |
|---|---|---|---|
| **AgentAPI** | Web, embedded in binary at `:3284/chat` | **By construction** — one TTY | SSE `/events`, `/status` → stable or running |
| **OpenHands** | Web app | Yes — UI is a client of the Agent Server | WebSocket + configurable webhooks + OTEL |
| **kagent** | Web dashboard, Kubernetes-native | Yes — by design | ACP sessions multiplexed in one actor |
| **Goose** | **Desktop Electron app**, not web | Yes — syncs across clients | REST+SSE via `goosed` |
| **Codex CLI** | Web surface is OpenAI cloud only | Yes across surfaces, but not self-hostable | `codex exec --json` JSONL |
| **PI** | None — TUI only | N/A, but strong raw material | RPC events plus `get_entries` cursor |

### OpenHands — the purpose-built answer

The Agent Server is a REST plus WebSocket server offering full CRUD on conversations *and*
events:

| Surface | Detail |
|---|---|
| Conversations | `POST /conversations`, `GET /conversations/{id}` |
| Events | `GET /conversations/{id}/events`, `POST /conversations/{id}/events` |
| Streaming | WebSocket at `/conversations/{id}/events/socket` |
| Storage | `workspace/conversations/{id}/` containing `metadata.json` and `events.jsonl` |
| Webhooks | Configurable HTTP method, retry logic, buffering, custom headers |
| Auth | Optional session-based API key; `OH_SECRET_KEY` encrypts stored LLM keys |
| Docs | OpenAPI at `/docs` |

Two properties matter for this platform specifically:

- **Webhooks land in infrastructure we already run.** `crates/pool-manager/src/relay.rs`
  already runs an axum listener on `cfg.webhook_port` with a `/webhook` route. Agent progress
  becomes another route rather than a new poller.
- **OTEL tracing is built in**, so agent traces land in the existing LGTM stack next to
  everything else.

The append-only event log is the single source of truth — replaying it reconstructs the whole
conversation, which also gives session restore and debugging. The web app supports trajectory
replay behind the `FEATURE_TRAJECTORY_REPLAY` flag.

**Unverified.** The agent-server docs do not explicitly state that an externally-created
conversation can be opened and followed in the web UI. The architecture implies it, since the
UI is a client of the same server, but this is an inference and is the first thing a spike
must confirm — it is precisely the assumption that failed with OpenChamber.

### AgentAPI — the only structural guarantee

The web chat UI and the HTTP API are two views of the same in-memory terminal. There is one
session because there is one TTY, so API and UI cannot diverge. That is exactly the property
OpenChamber lacks, and AgentAPI wraps OpenCode, so the harness need not change.

The catch: **AgentAPI must become the driver, not merely the view.** `POST /message` replaces
the `opencode run` shell-out. It cannot run alongside the current path and share a session.

This partially reverses the earlier verdict in [AgentAPI — a hedge, not a foundation](#agentapi--a-hedge-not-a-foundation).
The TUI-parsing brittleness argument holds for *control*; for *traceability* the failure mode
is cosmetic, since leaked TUI artifacts in a status view are ugly rather than corrupting. If
it also drives prompts, the brittleness matters again. That is the trade.

### Others

- **Goose** syncs running sessions across clients, but the client is an Electron desktop app.
  The access model here is a browser hitting per-agent `*.{name}.localhost` Ingress, which a
  desktop app cannot serve. The community `goosecode-server` (VS Code server plus Goose in a
  container, session visible in all browser windows) is closer but third-party.
- **PI** has no UI but the best primitives to build one: `export_html` as an RPC command,
  `--export` as a CLI flag, documented tree-structured JSONL sessions, and `get_entries` with
  a cursor `since` parameter explicitly designed for durable incremental polling across
  restarts. Export per turn, serve on the agent's existing Ingress, link from the issue.
- **OpenCode itself** ships more clients than OpenChamber. Verified locally on 1.18.9:
  `opencode web`, `opencode acp`, `opencode session`, `opencode export`. Relevant to the
  adapter design below — an OpenCode adapter can speak ACP like the others instead of being a
  special case.

### Recommended shape: Forgejo is the view

Traceability is being pursued through a chat UI, but the human interface is already Forgejo.
OpenChamber's session list is a second source of truth competing with `pool-manager`'s. The
durable fix is to stop having two.

Consume the harness event stream in `pool-manager`, maintain a single status comment on the
issue — edited in place, not appended, so it does not spam the thread — and link to an
exported HTML transcript on the agent's existing Ingress.

```mermaid
flowchart LR
    A[agent harness] -->|event stream| P[pool-manager]
    P -->|edit status comment| F[Forgejo issue]
    P -->|export transcript| H[HTML on agent Ingress]
    F -->|link| H
```

This yields:

- progress where the human already looks, with no extra UI to keep alive
- state that survives pod restarts, because it lives in Forgejo rather than a UI's memory
- one writer, so nothing can disagree with it

Every candidate supports it: PI's `message_update` / `tool_execution_*` / `agent_settled`,
OpenHands' event log and webhooks, Goose's SSE, Codex's JSONL. Building this makes the choice
of UI much less load-bearing, which is the point.

## Recommendation

> **Note.** The sequencing below was written before the traceability analysis. Weighing
> traceability moves **OpenHands** to the front, since webhooks plus OTEL plus a web UI that
> is a client of the same server addresses the requirement directly. The trait-boundary
> argument is unchanged and is what makes the comparison runnable either way.

Stop coupling `pool-manager` to a harness CLI. Replace the `Agent` impl with an
ACP-shaped trait — `new_session`, `prompt`, `cancel`, plus a permission callback — and make
each harness an adapter behind it. The comparison above then becomes an experiment the
platform can actually run, which is what the platform is for.

```mermaid
flowchart LR
    L[listeners] --> T[AgentHarness trait]
    T --> A1[opencode adapter]
    T --> A2[goose adapter]
    T --> A3[pi adapter]
    A1 --> P1[HTTP - opencode serve]
    A2 --> P2[HTTP plus SSE - goosed]
    A3 --> P3[acp-shim WebSocket to stdio RPC]
```

Sequencing:

1. **Keep OpenCode running.** It is the control arm.
2. **Add an OpenHands adapter first.** It scores highest once traceability is weighted, and
   its webhook plus OTEL surfaces plug into `relay.rs` and the LGTM stack that already exist.
   First task in the spike is confirming the [unverified web-UI assumption](#openhands--the-purpose-built-answer)
   — if an API-created conversation cannot be followed in the UI, the main reason to prefer it
   evaporates and Goose moves up.
3. **Add PI behind the same trait second**, using the acp-shim pattern. This is where the
   steering and reshapeability payoff is, and it is also the test of whether the boundary
   holds for a stdio-only harness.

Goose remains the cheapest pure-transport validation — HTTP today, no shim, no MCP migration
— and is the fallback if OpenHands' runtime weight or its Forgejo gap proves disqualifying.

On transport for stdio-only harnesses, `kubectl exec -i` is a viable substitute for the
`32000 + index` host-port mapping and is arguably better: no exposed port, and it fails
loudly rather than reproducing the silent black hole in `vcluster.rs:95`. A per-prompt
`kubectl exec -- pi --session <id> -p "<text>"` is near 1:1 with today's shell-out and more
durable, since session state lives in on-disk JSONL. It does *not* support steering, which
needs a long-lived attached process — hence the shim.

## Open questions

Confirm before committing:

- Has `goose serve` — the consolidated ACP-over-HTTP/WebSocket surface — actually shipped,
  or is it still only a roadmap item?
- Is ACP's remote transport past "work in progress"? The spec site lists HTTP and WebSocket
  as under development.
- Is Solo.io's "Agent Substrate" fully open source, or does kagent's `AgentHarness` path
  imply a commercial dependency?
- Does `pi-mcp-adapter`'s single-proxy-tool approach (~200 tokens versus loading every tool
  definition upfront) actually hold up with `kubectl-mcp-server` and `mcp-grafana`?
- **Can an OpenHands conversation created via `POST /conversations` be opened and followed in
  the web UI?** This is the load-bearing unverified claim behind the current recommendation.
- Does OpenHands' webhook payload carry enough detail to drive a Forgejo status comment, or
  does it require a follow-up `GET /conversations/{id}/events` per notification?
- What replaces OpenChamber for per-agent UI under any non-OpenCode harness — or does the
  [Forgejo-as-view](#recommended-shape-forgejo-is-the-view) approach remove the need?

## Sources

- [Goose client/server architecture](https://github.com/aaif-goose/goose/discussions/7697)
- [Goose recipe reference](https://block.github.io/goose/docs/guides/recipes/recipe-reference/)
- [Codex App Server guide](https://codex.danielvaughan.com/2026/04/15/codex-app-server-complete-guide/)
- [OpenHands](https://github.com/OpenHands/OpenHands) · [Gitea/Forgejo support request](https://github.com/OpenHands/OpenHands/issues/9354)
- [OpenHands Agent Server source](https://github.com/OpenHands/software-agent-sdk/tree/main/openhands-agent-server/openhands/agent_server) · [observability and tracing](https://docs.openhands.dev/sdk/guides/observability) · [event storage and replay](https://deepwiki.com/All-Hands-AI/OpenHands/12.2-event-storage-and-replay) · [trajectory replay PR](https://github.com/OpenHands/OpenHands/pull/6348)
- [PI sessions](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/sessions.md)
- [Goose server and API layer](https://deepwiki.com/aaif-goose/goose/5-server-and-api-layer-%28goose-server%29) · [goosecode-server](https://github.com/PlatOps-AI/goosecode-server)
- [Coder Tasks](https://coder.com/docs/ai-coder/tasks) — production use of the AgentAPI pattern
- [PI repo](https://github.com/earendil-works/pi) · [RPC mode](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/rpc.md) · [ACP discussion](https://github.com/earendil-works/pi/discussions/4444)
- [kagent AgentHarness](https://kagent.dev/docs/kagent/concepts/agent-harness) · [kagent repo](https://github.com/kagent-dev/kagent)
- [Continue tool permissions](https://docs.continue.dev/cli/tool-permissions)
- [AgentAPI](https://github.com/coder/agentapi)
- [Agent Client Protocol](https://agentclientprotocol.com/)
- [Harness comparison gist](https://gist.github.com/asermax/4fb2be4f6f1fc0d6be1e3966b6e2bb91)

## Outcome — goose migration (2026-08)

The goose migration described in this evaluation landed (see the git history "before
goose migration" tag). What was validated end-to-end:

- Named, persistent, SQLite-backed sessions with per-issue naming (`pool-<index>-i<issue>`),
  resume-by-name, `--output-format json` (status/tokens/cost), and exportable transcripts
  (`goose session export -n <name>`) — closing the "programmatic sessions invisible to the
  UI" gap from the traceability table.
- Native OTel export (HTTP/protobuf) to the collector NodePort **30049** → metrics in
  Mimir (`goose_session_starts`, `goose_cli_commands`, `goose_session_tokens`, …), traces
  in Tempo, logs in Loki — replacing the fork-only `@devtheops/opencode-plugin-otel`.
- `mcp-grafana` and `kubectl-mcp-server` load unchanged as stdio extensions (with
  `args: []`; kubectl-mcp pinned to a compatible tool/server pair).
- `goose serve` (ACP over HTTP/WS + per-agent secret) on the same 32000+index ports the
  opencode API used; `/status` for liveness.
- The pool-manager sends prompts with `docker exec -w /workspace <c> goose run -q -r -n
  <session> -t <text> --output-format json`, serialized per agent, falling back to a fresh
  session when resume reports "No session found".

The operator harness remains on opencode; a goose relay and goose-side permission deny
rules (port-forward etc.) are follow-up work.
