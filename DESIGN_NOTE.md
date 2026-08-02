# DESIGN_NOTE — Migrate agent harness from opencode to goose

## Approach

Replace opencode as the coding-agent harness inside per-agent DevContainers with
[goose](https://goose-docs.ai) (AAIF, Apache-2.0). Goose gives us what opencode could not:

1. **Real, persistent, named sessions.** Sessions live in a SQLite DB
   (`~/.local/share/goose/sessions/sessions.db`) with stable IDs, names, timestamps and
   full transcripts. The pool-manager can create, resume, list and export them
   (`goose session list|export`). This closes the traceability gap where opencode's
   programmatic `run` invocations were invisible to the UI and produced no session record.
2. **Structured output.** `goose run --output-format json` returns the full message list,
   session id, token usage and cost — parseable by the Rust pool-manager for observability.
3. **One session per issue.** Prompts are routed to `pool-<index>-i<issue>` sessions and
   resumed with `goose run -r -n`, so every issue gets a continuous, exportable
   conversation that maps 1:1 to the Forgejo issue.
4. **Native OTel export.** `otel_exporter_otlp_endpoint` in config.yaml replaces the
   `@devtheops/opencode-plugin-otel` plugin (a fork-specific npm package).
5. **Native MCP.** The same `mcp-grafana` + `kubectl-mcp-server` stdio servers work
   unchanged, declared as stdio extensions in goose config.
6. **ACP server.** `goose serve` exposes the agent over the Agent Client Protocol
   (HTTP/WebSocket + secret auth) on the same port opencode serve used, so humans can
   connect goose Desktop to any agent and the pool-manager's port-based liveness probe
   keeps working.
7. **Upstream, maintained CLI.** opencode came from the `anomalyco/opencode` fork; goose
   is pinned upstream (`GOOSE_VERSION=v1.45.0`).

## Decisions & defaults

| Decision | Default | Why |
|---|---|---|
| Runtime | `docker exec -w /workspace <c> goose run -r -n <session> -t <text> --output-format json`, fall back to fresh session when resume says "No session found" | Same transport as today (reliable, no TTY needed); verified end-to-end against DeepSeek in an isolated HOME. |
| Session naming | `pool-<index>-i<issue>` | Every listener resolves an issue number; session ↔ issue traceability for free. |
| Provider | Custom provider `deepseek.json` (engine `openai`, `api_key_env: DEEPSEEK_API_KEY`), model `deepseek-v4-flash` via `GOOSE_MODEL` | goose ignores keys in config.yaml; env-var-keyed custom provider avoids keyring and secrets.yaml in the container. |
| Config layout | `~/.local/share/agent-goose/<name>/` on the host → mounted read-only at `/home/agent/.config/goose` | Mirrors the old opencode config mount; verified goose runs fine with a read-only config dir in auto mode. |
| Permissions | `GOOSE_MODE: auto` | Headless parity with opencode's blanket-allow; the kubectl deny-list from opencode config is a documented follow-up (permission.yaml patterns). |
| ACP server | `goose serve --host 0.0.0.0 --port 4096` + per-agent `acp-secret` | Published as `32000+index` (same as opencode serve) so `is_alive` and port conventions stay put. |
| UI | OpenChamber removed; humans connect goose Desktop to the ACP URL, or just use Forgejo | OpenChamber is opencode-only; goose Desktop is the supported remote-server client. |
| Skills | `.agents/skills/agentic-k8s-platform/SKILL.md` copied into each workspace (project-level discovery) + `.goosehints` derived from AGENTS.md | goose auto-discovers both; no image rebuild needed to update skill content. |
| Operator harness | Stays on opencode | The operator's custom tools (`.opencode/tools/*.ts`) have no goose equivalent; out of scope for this migration. |
| `oc-relay` | Dangling recipe removed | `scripts/oc-relay.py` was never committed; a goose relay is follow-up work. |

## Would change if

- **Per-issue sessions grow unbounded** → per-agent session naming with auto-compaction
  (goose compacts at 80% by default) or per-PR sessions (`pool-<i>-pr-<n>`).
- **The ACP UI isn't wanted** → `goose serve` can be dropped and only the CLI path kept;
  nothing in the pool-manager depends on the ACP port being alive.
- **Concurrent prompts race on the SQLite session DB** → pool-manager already serializes
  per-agent via a mutex added in this migration; if a second pool-manager instance ever
  runs, that protection would need to move into goose (server-side session API).

## Discovered during validation (all resolved)

- **stdio MCP extensions silently fail to load without `args`** — goose 1.45.0 requires the
  `args` field (empty array is fine). Config generation includes `args: []`.
- **kubectl-mcp-server was broken at image build time** (pre-existing, latent): the latest
  tool/server pair is incompatible (`MCPServer(non_destructive=...)` was removed) and
  fastmcp 4.x pulls an mcp 2.0 beta that drops `mcp.types`. Pinned to
  `kubectl-mcp-tool==1.11.0 kubectl-mcp-server==1.16.0 fastmcp<4 mcp<2` — verified working.
- **goose 1.45.0's OTLP exporter is HTTP-only** (no grpc-tonic feature). Setting
  `OTEL_EXPORTER_OTLP_PROTOCOL=grpc` **disables telemetry entirely**; the collector's HTTP
  OTLP receiver on NodePort **30049** is the correct endpoint
  (`otel_exporter_otlp_endpoint: http://host.docker.internal:30049`). Metrics land in
  Mimir (`goose_session_starts`, `goose_cli_commands`, `goose_session_tokens`, …), traces
  in Tempo, logs in Loki.
- **`env_keys` passthrough for MCP secrets works** — GRAFANA_SERVICE_ACCOUNT_TOKEN is passed
  from container env into mcp-grafana without touching disk.
