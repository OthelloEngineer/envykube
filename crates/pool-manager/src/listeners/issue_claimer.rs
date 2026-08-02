use crate::agent::Agent;
use crate::config::Config;
use crate::event::{Bus, Event, IssueNumber, RepoName};
use crate::forgejo::Forgejo;
use crate::state::MemberStatus;
use crate::vcluster;
use super::{SharedState, EventRx};
use std::sync::Arc;
use tracing::{info, warn};

pub async fn run(bus: Bus, mut events: EventRx, state: SharedState, cfg: Arc<Config>) {
    let forgejo = Forgejo::new(&cfg);
    let agent = Agent::new();
    let state_path = crate::config::resolve_state_path(&cfg.state_dir);

    loop {
        let event = match events.recv().await {
            Ok(e) => e,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                warn!(skipped = n, "issue_claimer fell behind");
                continue;
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        };

        let (number, repo) = match event {
            Event::IssueLabeled { number, label, repo, .. } if label == cfg.labels.ready => (number, repo.0),
            Event::Shutdown => break,
            _ => continue,
        };

        claim_if_idle(&bus, &forgejo, &agent, &state, &cfg, &state_path, number, &repo).await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn claim_if_idle(
    bus: &Bus,
    forgejo: &Forgejo,
    agent: &Agent,
    state: &SharedState,
    cfg: &Config,
    state_path: &std::path::Path,
    number: IssueNumber,
    repo: &str,
) {
    // Guard: already claimed by any member (across all repos)?
    {
        let st = state.read().await;
        let already_claimed = st.members
            .iter()
            .filter(|m| m.status == MemberStatus::Claimed || m.status == MemberStatus::Claiming)
            .any(|m| m.repo.as_deref() == Some(repo) && m.issue == Some(number));
        if already_claimed {
            return;
        }
    }

    // Reserve an idle member
    let (name, index) = match reserve_idle(state, state_path, repo, number) {
        Some(r) => r,
        None => {
            let st = state.read().await;
            warn!(issue = number.0, "no idle members available");
            let _ = forgejo
                .post_issue_comment(
                    repo,
                    number.0,
                    &format!("No idle agent available for issue #{num}. Requesting pool expansion...", num = number.0),
                )
                .await;
            bus.publish(Event::PoolNeedsRefill {
                current: st.idle_count(),
                target: cfg.min_available,
            });
            return;
        }
    };

    info!(name, index, "claiming issue #{num}", num = number.0);
    // Posted as admin — agent identity doesn't exist yet.
    let _ = forgejo
        .post_issue_comment(
            repo,
            number.0,
            &format!("Claimed by {name} for issue #{num}.", num = number.0),
        )
        .await;

    // Set in-progress label
    let _ = forgejo
        .set_issue_labels(repo, number.0, std::slice::from_ref(&cfg.labels.in_progress))
        .await;

    // Claim workspace
    let ok = claim_workspace_and_identity(forgejo, repo, &name, index, cfg, state, state_path).await;

    if !ok {
        // Agent identity may not exist yet — post as admin.
        let _ = forgejo
            .post_issue_comment(
                repo,
                number.0,
                &format!("Failed to claim issue #{num} — workspace setup failed.", num = number.0),
            )
            .await;
        return;
    }

    bus.publish(Event::MemberClaimed {
        name: name.clone(),
        index,
        repo: RepoName::from("adminadmin/board-integration-test"),
        issue: number,
    });

    // Agent identity now exists — post as the agent for traceability.
    let _ = forgejo
        .post_comment_as_agent(
            repo,
            &name,
            index,
            number.0,
            &format!("Issue #{num} claimed by {name}. Workspace ready, agent starting work.", num = number.0),
        )
        .await;

    send_initial_prompt(agent, forgejo, cfg, repo, &name, index, number).await;
}

fn reserve_idle(
    state: &SharedState,
    state_path: &std::path::Path,
    repo: &str,
    number: IssueNumber,
) -> Option<(String, u32)> {
    let mut st = tokio::task::block_in_place(|| state.blocking_write());
    let member = st.members.iter_mut().find(|m| m.status == MemberStatus::Idle)?;
    member.status = MemberStatus::Claiming;
    member.reset_for_issue(repo, number);
    let name = member.name.clone();
    let index = member.index;
    let _ = st.save(state_path);
    Some((name, index))
}

async fn claim_workspace_and_identity(
    forgejo: &Forgejo,
    repo: &str,
    name: &str,
    index: u32,
    cfg: &Config,
    state: &SharedState,
    state_path: &std::path::Path,
) -> bool {
    let repo_url = cfg.forgejo_clone_url(repo);
    let (ok, ws_path) = vcluster::claim_member(name, index, &repo_url).await;

    if !ok {
        let mut st = state.write().await;
        if let Some(m) = st.find_member_mut(name) {
            m.status = MemberStatus::Failed;
        }
        let _ = st.save(state_path);
        return false;
    }

    if let Some((agent_user, _)) = forgejo.create_agent_user(repo, index).await {
        if let Some(ref ws) = ws_path {
            forgejo.write_agent_creds(ws, &agent_user, index).await;
        }
    }

    let mut st = state.write().await;
    if let Some(m) = st.find_member_mut(name) {
        m.status = MemberStatus::Claimed;
    }
    let _ = st.save(state_path);
    true
}

async fn send_initial_prompt(
    agent: &Agent,
    forgejo: &Forgejo,
    _cfg: &Config,
    repo: &str,
    name: &str,
    index: u32,
    issue_num: IssueNumber,
) {
    let issues = forgejo.get_issues(repo, "open", None).await.unwrap_or_default();
    let issue = issues.into_iter().find(|i| i.number == issue_num.0);

    let title = issue.as_ref().map(|i| i.title.clone()).unwrap_or_default();
    let body = issue.and_then(|i| i.body).unwrap_or_default();
    let escaped_title = super::escape_quotes(&title);
    let n = issue_num.0;

    let fj_url = "http://forgejo:3000";
    let agent_user = format!("pool-{index}");

    let prompt = format!(
        r#"You are {agent_user}, assigned to issue #{n} in {repo}: "{title}".

Issue description:
{body_limited}

Steps — complete each step before moving on:
1. Source your credentials: source /workspace/.forgejo
2. Create a branch: cd /workspace; git checkout -b issue-{n}
3. WRITE YOUR DESIGN NOTE BEFORE IMPLEMENTING — this is what a reviewer will hold you to.
   Create /workspace/DESIGN_NOTE.md with exactly three sections:
   - ## Approach — one or two sentences: what you will build and how it will run.
   - ## Decisions & defaults — every choice where the issue left room to choose, and
     the default you picked. If a senior engineer reviewing your PR would ask "why?",
     the choice belongs here: where content and state live (single source of truth vs
     copied), http vs https, how credentials are stored, hard-coded values, test
     coverage, resource limits. These are examples of the "why?" test, not a checklist
     — the rule is the test, not the list.
   - ## Would change if — one line per decision: the fact or instruction that would
     make you choose differently.
   Post the note on issue #{n} BEFORE implementing, using the comment curl pattern from
   step 5b (body: the note's three sections). Commit DESIGN_NOTE.md with your code so it
   ships in the PR diff.
   If a decision materially affects security, data loss, durability or the deliverable
   itself AND the issue does not specify it, also ask on the issue — but never wait:
   proceed immediately with your stated default, and adjust only if an answer arrives
   before you finish. Stylistic or reversible choices: state the default, do not ask.
   Posting the note is mandatory; a missing note fails review.
4. Implement the fix or feature described in the issue. Deliver what you would accept
   from a senior engineer on your own team: if a choice would not survive a reviewer
   asking "why?", change it or justify it in the note. Commit with:
   git add . && git commit -m "Fixes #{n}: {title}" && git push origin issue-{n}
5. PASS THE CHAOS GATE — do this BEFORE creating a PR. You trigger it, not a human.
   Your work is tested under deliberate faults: the same deploy run twice, pods killed
   mid-apply, the Kubernetes API rejecting a write with 409/500/429, the dependency scaled
   away underneath you. Code that only works on the happy path fails here.
    a. Make sure /workspace/.chaos.yaml exists and describes how YOUR work is deployed,
       readied and verified — the suite cannot test what it cannot drive. The deploy
       command MUST be idempotent (safe to run twice). Use this pattern:
         namespace: default
         deploy:  "(for i in 1 2 3 4 5; do kubectl create deploy <name> --image=<image> --port=<port> --dry-run=client -o yaml | kubectl apply -f - && break || sleep 2; done) && (for i in 1 2 3 4 5; do kubectl create service clusterip <name> --tcp=80:80 --dry-run=client -o yaml | kubectl apply -f - && break || sleep 2; done) && (for i in 1 2 3 4 5; do kubectl create ingress <name> --rule=\"<name>.{name}.localhost/*=<name>:80\" --dry-run=client -o yaml | kubectl apply -f - && break || sleep 2; done)"
         ready:   "kubectl rollout status deploy/<name> --timeout=120s"
         verify:  "curl -fsS http://<name>.{name}.localhost"
         selector: "app=<name>"
       The --dry-run=client | kubectl apply pattern ensures idempotency — the same
       command can run twice without errors. Commit and push it with your work.
    b. Trigger the suite by commenting `/chaos` on issue #{n}:
       source /workspace/.forgejo
       curl -s -X POST "{fj_url}/api/v1/repos/{repo}/issues/{n}/comments" \
         -u "$FORGEJO_USER:$FORGEJO_PASSWORD" -H "Content-Type: application/json" \
         -d '{{"body":"/chaos"}}'
    c. The operator runs the suite (this takes a few minutes) and sends you a prompt with the
       result. The full report is also posted as a comment on issue #{n}.
       If it FAILS: each failure names the behaviour that was wrong — read it, fix the cause,
       commit and push to issue-{n}, then repeat step 5b to re-run. After 5 failed runs the
       gate stops and asks for a human, so if two attempts change nothing, change the approach.
       If it PASSES: proceed to step 6.
6. ONLY after the chaos suite PASSES, create a PR via curl:
    curl -s -X POST "{fj_url}/api/v1/repos/{repo}/pulls" \
      -u "$FORGEJO_USER:$FORGEJO_PASSWORD" -H "Content-Type: application/json" \
      -d '{{"title":"[#{n}] {escaped_title}","head":"issue-{n}","base":"main","body":"Closes #{n}\n\nDesign note: see DESIGN_NOTE.md"}}'
    Save the returned PR number — you'll need it.
    A PR opened before the gate is green is blocked with a REQUEST_CHANGES review, and pushing
    new commits after a pass invalidates it — so run the suite last, not early.
7. Post a comment on the issue:
    curl -s -X POST "{fj_url}/api/v1/repos/{repo}/issues/{n}/comments" \
      -u "$FORGEJO_USER:$FORGEJO_PASSWORD" -H "Content-Type: application/json" \
      -d '{{"body":"PR ready at {fj_url}/{repo}/pulls/<PR_NUM> — waiting for review."}}'

After completing all steps, report "DONE: steps 1-7 completed, chaos passed, PR #<num> created."

Credentials are at /workspace/.forgejo. This repo is already cloned at /workspace. Start working."#,
        body_limited = &super::truncate(&body, 2000),
    );

    info!(name, "sending initial prompt for issue #{n}");
    agent.create_and_send(index, &Agent::issue_session(index, issue_num.0), &prompt).await;
}
