# API Endpoints

Key API endpoints used across the platform.

## Forgejo REST API

Base URL: `http://forgejo:3000/api/v1`

### Labels

- `GET /repos/{repo}/labels` — list labels
- `POST /repos/{repo}/labels` — create label

### Issues

- `GET /repos/{repo}/issues` — list issues (`state=open`, optional `labels` filter)
- `GET /repos/{repo}/issues/{n}` — get issue (includes labels array)
- `POST /repos/{repo}/issues/{n}/comments` — create comment
- `PUT /repos/{repo}/issues/{n}/labels` — set labels (replaces entire set)
- `POST /repos/{repo}/issues/{n}/labels` — add labels (does not remove existing)
- `DELETE /repos/{repo}/issues/{n}/labels/{id}` — remove label by ID

### Pull Requests

- `GET /repos/{repo}/pulls` — list PRs (`state=open`, `sort=desc`)
- `POST /repos/{repo}/pulls` — create PR
- `GET /repos/{repo}/pulls/{n}/reviews` — list reviews
- `POST /repos/{repo}/pulls/{n}/reviews` — create review (`event`:
  `APPROVE`/`REQUEST_CHANGES`/`COMMENT`)
- `POST /repos/{repo}/pulls/{n}/merge` — merge PR

### Admin / User Management

- `POST /admin/users` — create user (admin only, `must_change_password: false`)
- `PUT /repos/{repo}/collaborators/{user}` — add collaborator (`permission: write`)
- `POST /users/{user}/tokens` — create API token (`scopes: ["all"]`)

## Goose Sessions & ACP

Per-agent goose ACP server on port `32000 + index`.

- **ACP server** — `goose serve`, ACP over HTTP/WebSocket. Per-agent secret from
  `~/.local/share/agent-goose/<name>/acp-secret`.
- `GET /status` — unauthenticated health/liveness check
- `GET /acp` — ACP endpoint, requires the `X-Secret-Key` header

The pool-manager checks agent liveness via `GET /status` and delivers prompts by
shelling out to `docker exec goose run`.

### Prompt Delivery (pool-manager → agent)

```bash
docker exec -w /workspace <container> goose run -q -r -n pool-<index>-i<issue> -t <text> --output-format json
```

- Named per-issue session `pool-<index>-i<issue>`, resumable by name; runs serialize
  per agent.
- A fresh session is started when resume reports "No session found".
- stdout JSON carries the assistant's messages plus metadata: status, total_tokens,
  cost_usd.

### Session Traceability

- `goose session list --format json` — list all sessions
- `goose session export -n <name> --format markdown|json` — session id, name,
  working_dir, created/updated timestamps

### Observability

goose exports OTLP over HTTP (http/protobuf) to `host.docker.internal:30049`:

- metrics → Mimir (`goose_session_starts`, `goose_cli_commands`,
  `goose_session_tokens`, `goose_session_completions`, `goose_session_duration_ms`)
- traces → Tempo
- logs → Loki

## Goose Relay

Planned follow-up work — a goose relay aggregating every agent's ACP server behind
one port (`30999`) is not yet implemented.

## Grafana

URL: `http://grafana.platform.localhost`

### Dashboards

- `POST /api/dashboards/db` — create/update dashboard (`overwrite: true`)
- `GET /api/dashboards/uid/{uid}` — get dashboard
- `DELETE /api/dashboards/uid/{uid}` — delete dashboard
- `GET /api/search` — search dashboards (with tag filters)

Used by `scripts/sync-dashboards.py` for the dashboard-as-CM sync.

### Service Accounts

- `GET /api/serviceaccounts/search` — list service accounts
- `POST /api/serviceaccounts` — create service account
- `PATCH /api/serviceaccounts/{id}` — update service account
- `GET /api/serviceaccounts/{id}/tokens` — list tokens
- `POST /api/serviceaccounts/{id}/tokens` — create token (key returned once)
- `DELETE /api/serviceaccounts/{id}/tokens/{tokenId}` — revoke token

Managed by `just grafana-token` in the justfile.

### MCP Servers

- **Grafana** — read-only telemetry queries (Prometheus, Loki, Tempo, Pyroscope,
  dashboards)
- **Kubernetes** — cluster operations (context from `$KUBECONFIG`)
