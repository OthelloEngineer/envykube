use std::collections::HashMap;
use std::process::Command;
use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::{error, info};

/// Sends prompts by shelling out to `docker exec -w /workspace <container> goose run`.
///
/// goose sessions are named and persistent (SQLite-backed). Each prompt targets the
/// session for its issue — `pool-<index>-i<issue>` — resumed with `goose run -r -n`.
/// If no such session exists yet, the prompt starts it fresh. `--output-format json`
/// yields structured results (status, token usage, cost) for traceability, and the
/// named session itself is exportable at any time (`goose session export -n <name>`).
///
/// Runs are serialized per agent: concurrent `goose run` processes would race on the
/// session SQLite database and interleave prompt turns.
///
/// When the agent runtime moves from Docker to Kubernetes, replace `docker exec` with
/// `kubectl exec <pod> -n vc-<name> --`.
pub struct Agent {
    locks: Mutex<HashMap<u32, Arc<Mutex<()>>>>,
}

struct RunResult {
    ok: bool,
    status: String,
    cost: f64,
}

impl Agent {
    pub fn new() -> Self {
        Self {
            locks: Mutex::new(HashMap::new()),
        }
    }

    pub fn port(index: u32) -> u16 {
        (32000 + index) as u16
    }

    /// Canonical session name for an issue — the traceability key that maps a goose
    /// session 1:1 to a Forgejo issue (`pool-3-i42`).
    pub fn issue_session(index: u32, issue: impl Into<u64>) -> String {
        format!("pool-{index}-i{}", issue.into())
    }

    fn container_by_port(index: u32) -> Option<String> {
        let port = Self::port(index);
        let output = Command::new("docker")
            .args(["ps", "-q", "--filter", &format!("publish={port}")])
            .output()
            .ok()?;
        let id = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if id.is_empty() { None } else { Some(id) }
    }

    async fn lock_for(&self, index: u32) -> Arc<Mutex<()>> {
        let mut locks = self.locks.lock().await;
        locks.entry(index).or_insert_with(|| Arc::new(Mutex::new(()))).clone()
    }

    pub async fn send_prompt(&self, index: u32, session: &str, text: &str) -> bool {
        let session = if session.trim().is_empty() {
            format!("pool-{index}")
        } else {
            session.to_string()
        };
        let text = text.to_string();
        // Serialize per agent — one goose run at a time per session DB.
        let guard = self.lock_for(index).await;
        let result = tokio::task::spawn_blocking(move || {
            let container = match Self::container_by_port(index) {
                Some(c) => c,
                None => {
                    error!(index, "no container found for agent");
                    return false;
                }
            };

            info!(index, session = %session, container = %&container[..12.min(container.len())], "sending prompt via docker exec (goose run)");
            let mut run = Self::run_goose(&container, &session, &text, true);
            if !run.ok && run.status.contains("No session found") {
                info!(index, session = %session, "session not found — starting fresh session");
                run = Self::run_goose(&container, &session, &text, false);
            }

            if run.ok {
                info!(
                    index,
                    session = %session,
                    goose_status = %run.status,
                    cost_usd = run.cost,
                    "prompt completed"
                );
            } else {
                error!(
                    index,
                    session = %session,
                    goose_status = %run.status,
                    "goose run failed"
                );
            }
            run.ok
        })
        .await
        .unwrap_or(false);
        drop(guard);
        result
    }

    /// One `goose run` invocation. The logo banner is suppressed with `-q` so stdout
    /// is pure JSON. Resume mode (`-r`) continues the named session when it exists.
    fn run_goose(container: &str, session: &str, text: &str, resume: bool) -> RunResult {
        let mut cmd = Command::new("docker");
        cmd.args(["exec", "-w", "/workspace", container, "goose", "run", "-q"]);
        if resume {
            cmd.arg("-r");
        }
        cmd.args(["-n", session, "-t", text, "--output-format", "json"]);

        let output = cmd.output();
        match output {
            Ok(out) => {
                let stdout = String::from_utf8_lossy(&out.stdout);
                let stderr = String::from_utf8_lossy(&out.stderr);
                if out.status.success() {
                    let (status, cost) = Self::parse_run_json(&stdout);
                    RunResult { ok: true, status, cost }
                } else {
                    let combined = format!("{stdout}{stderr}");
                    // goose prints "Error: No session found with name '<s>'" on resume
                    // of a nonexistent session — the caller uses this to fall back, so
                    // it's an expected path for the first prompt, not an error.
                    if combined.contains("No session found") {
                        info!(session = %session, "no existing session to resume");
                    } else {
                        error!(session = %session, %combined, "goose run failed");
                    }
                    RunResult { ok: false, status: combined, cost: 0.0 }
                }
            }
            Err(e) => {
                error!(session = %session, error = %e, "docker exec failed");
                RunResult {
                    ok: false,
                    status: format!("docker exec failed: {e}"),
                    cost: 0.0,
                }
            }
        }
    }

    /// Extract status/cost from goose's `--output-format json` stdout. Best-effort —
    /// missing or malformed JSON is not fatal for the caller.
    fn parse_run_json(stdout: &str) -> (String, f64) {
        let json: serde_json::Value = match serde_json::from_str(stdout) {
            Ok(v) => v,
            Err(_) => return ("unknown".into(), 0.0),
        };
        let meta = json.get("metadata").cloned().unwrap_or_default();
        let status = meta
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();
        let cost = meta.get("cost_usd").and_then(|v| v.as_f64()).unwrap_or(0.0);
        (status, cost)
    }

    pub async fn create_and_send(&self, index: u32, session: &str, text: &str) -> bool {
        self.send_prompt(index, session, text).await
    }

    pub async fn is_alive(&self, index: u32) -> bool {
        let port = Self::port(index);
        tokio::task::spawn_blocking(move || {
            Command::new("docker")
                .args(["ps", "-q", "--filter", &format!("publish={port}")])
                .output()
                .map(|o| !String::from_utf8_lossy(&o.stdout).trim().is_empty())
                .unwrap_or(false)
        })
        .await
        .unwrap_or(false)
    }
}

impl Default for Agent {
    fn default() -> Self {
        Self::new()
    }
}
