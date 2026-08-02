# Issue Claiming

How a `ready`-labeled Forgejo issue gets claimed by an agent.

## Flow

Issue detection has two paths: the **reconciler** (primary, always active) polls
Forgejo every `pollInterval` seconds. An optional **webhook relay** (`relay.rs`) listens
on `:30990` and translates Forgejo webhooks into the same events, but no webhook is
currently registered because the Forgejo container cannot route back into the host.
The flow below shows the primary polling path.

```mermaid
sequenceDiagram
    participant Reconciler
    participant Relay as Relay (:30990)
    participant Bus
    participant IssueClaimer
    participant Forgejo
    participant VCluster
    participant Agent

    Note over Reconciler,Relay: Primary path: polling (webhook relay is optional accelerator)

    Reconciler->>Forgejo: poll for open, ready-labeled issues
    Forgejo-->>Reconciler: issue found
    Reconciler->>Bus: publish Event::IssueLabeled { label: "ready" }

    Note over Relay: Alternative: Forgejo webhook → relay (not currently registered)

    Bus-->>IssueClaimer: deliver event

    IssueClaimer->>IssueClaimer: guard against double-claim (find_by_issue)

    alt No idle members
        IssueClaimer->>Forgejo: post "No idle agent available"
        IssueClaimer->>Bus: publish Event::PoolNeedsRefill
    else Idle member available
        IssueClaimer->>IssueClaimer: reserve Idle → Claiming, reset_for_issue()
        IssueClaimer->>Forgejo: post "Claimed by pool-N" (as admin)
        IssueClaimer->>Forgejo: set issue label "in-progress"
        IssueClaimer->>VCluster: claim_member() → just workspace

        alt Workspace fails
            VCluster-->>IssueClaimer: failure
            IssueClaimer->>IssueClaimer: set member status to WorkspaceFailed
            IssueClaimer->>Forgejo: post "workspace setup failed"
        else Workspace succeeds
            VCluster-->>IssueClaimer: workspace ready
            IssueClaimer->>Forgejo: create agent user (pool-{index}), write creds to /workspace/.forgejo
            IssueClaimer->>IssueClaimer: set member status to Claimed
            IssueClaimer->>Bus: publish Event::MemberClaimed
            IssueClaimer->>Forgejo: post as agent: "Issue #N claimed by pool-N. Workspace ready, agent starting work."
            IssueClaimer->>Agent: send initial prompt into goose session (pool-<index>-i<issue>)
        end
    end
```

## Event Sources

Events flow from two sources into the broadcast bus, but only one is active in
practice:

1. **Reconciler (polling, primary)** — polls Forgejo every `pollInterval` seconds
   (default 10s) for open issues with the `ready` label, plus comments, PRs, and
   reviews on claimed issues. This is the primary path because Forgejo sits on the
   k3d Docker network with no stable route back to the host. Polling costs a handful
   of requests per tick and requires no container networking at all.

2. **Relay (webhook, optional accelerator)** — an axum HTTP server on `:30990`
   (`relay.rs`) that translates Forgejo webhook payloads into the same `Event`
   variants. Currently no webhook is registered on the Forgejo repo because
   Forgejo cannot reach `host:30990` from within Docker. If the networking gap
   is bridged (e.g., `--add-host` or a sidecar proxy), the relay provides
   sub-second event latency.

Both publish to the same `Bus`; listeners don't distinguish the source.

## Double-Claim Guard

Before reserving a member, the `issue_claimer` checks `find_by_issue` on the shared state. This queries all members with status `Claiming` or `Claimed` to ensure no member already holds this issue.

## Member Reservation

An Idle member is reserved by:

1. Setting status to `Claiming`
2. Calling `reset_for_issue(issue_number)`, which clears:
   - All nudge flags (`nudge_create_pr`, `nudge_changes_requested`, `nudge_merge`)
   - Chaos status and run counter (`chaos_status`, `chaos_runs`)
   - Poll watermarks (`last_comment_seen`, `seen_pr`, `last_review_seen`, `pr_head_sha`)
   - Health tick (`last_health_tick`)

## Workspace Setup

`claim_member()` shells out to `just workspace`, which:

1. Clones the repository from Forgejo
2. Creates an ephemeral Forgejo user (`pool-{index}`) with write access to the repo
3. Writes agent credentials to `/workspace/.forgejo` (sourced by the agent's prompts)
4. Builds and launches the DevContainer

If workspace setup fails, the member is set to `WorkspaceFailed` and the pool refiller creates a replacement on the next tick.

## Initial Prompt

After claiming, the pool manager sends the agent its initial prompt into its goose
session (`pool-<index>-i<issue>`). The prompt has 6 ordered steps:

1. **Source credentials**: `source /workspace/.forgejo`
2. **Create branch**: `git checkout -b issue-{n}`
3. **Implement**: write the fix or feature, commit with `Fixes #{n}: ...`, and push to `issue-{n}`
4. **Pass the chaos gate**: create `/workspace/.chaos.yaml` describing how the work is deployed, readied, and verified. Commit and push it, then trigger the suite by commenting `/chaos` on the issue via curl. If it fails, fix and retry. After 5 failed runs the gate stops and asks for a human.
5. **Create PR**: only after chaos passes, open a PR via curl to the Forgejo API
6. **Comment**: post the PR number on the issue

The prompt ends with: *"After completing all steps, report 'DONE: steps 1-6 completed, chaos passed, PR #`num` created.'"*
