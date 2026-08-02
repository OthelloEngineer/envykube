use std::process::Command;
use tracing::{error, info};

/// Sends prompts by shelling out to `docker exec <container> opencode run --dir /workspace`.
///
/// The host's `opencode run` cannot set `--dir /workspace` (the directory only exists inside
/// the container), and the HTTP session API queues prompts without triggering model execution.
/// `docker exec` is the reliable path: it runs opencode inside the agent's container where
/// `/workspace` is mounted, the credentials file exists, and git/kubectl are available.
///
/// When the agent runtime moves from Docker to Kubernetes, replace `docker exec` with
/// `kubectl exec <pod> -n vc-<name> --`.
pub struct Agent;

impl Agent {
    pub fn new() -> Self {
        Self
    }

    pub fn port(index: u32) -> u16 {
        (32000 + index) as u16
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

    pub async fn send_prompt(
        &self,
        index: u32,
        _session_id: &str,
        text: &str,
    ) -> bool {
        let text = text.to_string();
        tokio::task::spawn_blocking(move || {
            let container = match Self::container_by_port(index) {
                Some(c) => c,
                None => {
                    error!(index, "no container found for agent");
                    return false;
                }
            };

            let escaped = text.replace('\'', "'\\''");

            info!(index, container = %&container[..12.min(container.len())], "sending prompt via docker exec");
            let output = Command::new("docker")
                .args([
                    "exec",
                    &container,
                    "opencode",
                    "run",
                    "--dir",
                    "/workspace",
                    &escaped,
                    "--print-logs",
                ])
                .output();

            match output {
                Ok(out) => {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    if out.status.success() {
                        info!(index, "prompt completed");
                        if !stdout.is_empty() {
                            let last = stdout.trim().lines().last().unwrap_or("");
                            info!(index, output = %last, "agent response");
                        }
                        true
                    } else {
                        let combined = format!("{stdout}{stderr}");
                        error!(index, %combined, "opencode run failed");
                        false
                    }
                }
                Err(e) => {
                    error!(index, error = %e, "docker exec failed");
                    false
                }
            }
        })
        .await
        .unwrap_or(false)
    }

    pub async fn create_and_send(
        &self,
        index: u32,
        _name: &str,
        text: &str,
    ) -> bool {
        self.send_prompt(index, "cli", text).await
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
