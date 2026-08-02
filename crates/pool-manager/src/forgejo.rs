use crate::config::Config;
use base64::Engine;
use reqwest::Client;
use serde::Deserialize;
use std::os::unix::fs::PermissionsExt;
use tracing::{error, info, warn};

/// Forgejo REST API client. Repo-agnostic — every API method takes `repo: &str`.
pub struct Forgejo {
    client: Client,
    api: String,
    auth64: String,
    /// Separate identity for user-visible automated comments (labels, issue comments,
    /// PR reviews). Uses the envykube platform account so the conversation shows
    /// developer · envykube · pool-NN instead of developer · adminadmin · pool-NN.
    platform_auth64: String,
}

impl Forgejo {
    pub fn new(cfg: &Config) -> Self {
        let user = std::env::var("FORGEJO_PLATFORM_USER")
            .unwrap_or_else(|_| "envykube".into());
        let pass = std::env::var("FORGEJO_PLATFORM_PASSWORD")
            .unwrap_or_else(|_| "envykube-platform-pass".into());
        Self {
            client: Client::new(),
            api: cfg.forgejo_api.clone(),
            auth64: cfg.forgejo_auth64(),
            platform_auth64: base64::engine::general_purpose::STANDARD
                .encode(format!("{user}:{pass}")),
        }
    }

    fn auth_header(&self) -> String {
        format!("Basic {}", self.auth64)
    }

    fn platform_auth_header(&self) -> String {
        format!("Basic {}", self.platform_auth64)
    }

    fn auth_header_for(&self, user: &str, pass: &str) -> String {
        let creds = format!("{user}:{pass}");
        let b64 = base64::engine::general_purpose::STANDARD.encode(creds);
        format!("Basic {b64}")
    }

    // ── repo discovery ──

    pub async fn list_managed_repos(&self, topic: &str) -> Result<Vec<String>, reqwest::Error> {
        let resp = self
            .client
            .get(format!("{}/repos/search?uid=0", self.api))
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        let body: serde_json::Value = resp.json().await?;
        let mut repos = Vec::new();
        if let Some(data) = body["data"].as_array() {
            for repo in data {
                let has_topic = repo["topics"]
                    .as_array()
                    .map(|ts| ts.iter().any(|t| t.as_str() == Some(topic)))
                    .unwrap_or(false);
                if has_topic {
                    if let Some(name) = repo["full_name"].as_str() {
                        repos.push(name.to_string());
                    }
                }
            }
        }
        Ok(repos)
    }

    // ── webhooks ──

    /// Ensure a Forgejo webhook exists on the repo pointing to the relay.
    /// Idempotent — skips if a webhook with the same URL already exists.
    pub async fn ensure_webhook(&self, repo: &str, webhook_url: &str) {
        let Ok(existing) = self.list_webhooks(repo).await else {
            error!(repo, "failed to list webhooks");
            return;
        };
        if existing.iter().any(|h| h.url == webhook_url) {
            return;
        }
        info!(repo, webhook_url, "registering webhook");
        let _ = self
            .client
            .post(format!("{}/repos/{}/hooks", self.api, repo))
            .header("Authorization", self.auth_header())
            .json(&serde_json::json!({
                "type": "forgejo",
                "config": {
                    "url": webhook_url,
                    "content_type": "json",
                },
                "events": ["issue", "pull_request", "repository"],
                "active": true,
            }))
            .send()
            .await;
    }

    async fn list_webhooks(&self, repo: &str) -> Result<Vec<Webhook>, reqwest::Error> {
        let resp = self
            .client
            .get(format!("{}/repos/{}/hooks", self.api, repo))
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        resp.json().await
    }

    // ── labels ──

    pub async fn load_labels(&self, repo: &str) -> Result<Vec<Label>, reqwest::Error> {
        let resp = self
            .client
            .get(format!("{}/repos/{}/labels", self.api, repo))
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        resp.json().await
    }

    pub async fn ensure_labels(&self, repo: &str, labels: &[(String, String)]) {
        let existing = match self.load_labels(repo).await {
            Ok(l) => l,
            Err(e) => {
                error!(repo, error = %e, "failed to load labels");
                return;
            }
        };
        let existing_names: std::collections::HashSet<String> =
            existing.into_iter().map(|l| l.name).collect();

        for (name, desc) in labels {
            if !existing_names.contains(name) {
                info!(repo, name, "creating label");
                let _ = self
                    .client
                    .post(format!("{}/repos/{}/labels", self.api, repo))
                    .header("Authorization", self.auth_header())
                    .json(&serde_json::json!({
                        "name": name,
                        "color": "#2b7489",
                        "description": desc,
                    }))
                    .send()
                    .await;
            }
        }
    }

    pub async fn get_label_ids(
        &self,
        repo: &str,
    ) -> Result<std::collections::HashMap<String, u64>, reqwest::Error> {
        let labels = self.load_labels(repo).await?;
        Ok(labels.into_iter().map(|l| (l.name, l.id)).collect())
    }

    pub async fn set_issue_labels(
        &self,
        repo: &str,
        issue_number: u64,
        label_names: &[String],
    ) -> Result<(), reqwest::Error> {
        let label_map = self.get_label_ids(repo).await.unwrap_or_default();
        let ids: Vec<u64> = label_names
            .iter()
            .filter_map(|n| label_map.get(n).copied())
            .collect();
        if ids.is_empty() {
            return Ok(());
        }
        self.client
            .put(format!(
                "{}/repos/{}/issues/{}/labels",
                self.api, repo, issue_number
            ))
            .header("Authorization", self.platform_auth_header())
            .json(&serde_json::json!({"labels": ids}))
            .send()
            .await?;
        Ok(())
    }

    pub async fn add_issue_labels(
        &self,
        repo: &str,
        issue_number: u64,
        label_names: &[String],
    ) -> Result<(), reqwest::Error> {
        let label_map = self.get_label_ids(repo).await.unwrap_or_default();
        let ids: Vec<u64> = label_names
            .iter()
            .filter_map(|n| label_map.get(n).copied())
            .collect();
        if ids.is_empty() {
            return Ok(());
        }
        self.client
            .post(format!(
                "{}/repos/{}/issues/{}/labels",
                self.api, repo, issue_number
            ))
            .header("Authorization", self.platform_auth_header())
            .json(&serde_json::json!({"labels": ids}))
            .send()
            .await?;
        Ok(())
    }

    pub async fn remove_issue_label(&self, repo: &str, issue_number: u64, label_name: &str) {
        let label_map = self.get_label_ids(repo).await.unwrap_or_default();
        let Some(id) = label_map.get(label_name).copied() else {
            return;
        };
        let _ = self
            .client
            .delete(format!(
                "{}/repos/{}/issues/{}/labels/{}",
                self.api, repo, issue_number, id
            ))
            .header("Authorization", self.platform_auth_header())
            .send()
            .await;
    }

    pub async fn issue_has_label(&self, repo: &str, issue_number: u64, label: &str) -> bool {
        match self.get_issue(repo, issue_number).await {
            Ok(Some(issue)) => issue.labels.iter().any(|l| l.name == label),
            _ => false,
        }
    }

    // ── issues ──

    pub async fn get_issue(
        &self,
        repo: &str,
        issue_number: u64,
    ) -> Result<Option<Issue>, reqwest::Error> {
        let resp = self
            .client
            .get(format!("{}/repos/{}/issues/{}", self.api, repo, issue_number))
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        if !resp.status().is_success() {
            return Ok(None);
        }
        Ok(Some(resp.json().await?))
    }

    pub async fn get_issues(
        &self,
        repo: &str,
        state: &str,
        labels: Option<&str>,
    ) -> Result<Vec<Issue>, reqwest::Error> {
        let mut url = format!("{}/repos/{}/issues?state={state}", self.api, repo);
        if let Some(l) = labels {
            url.push_str(&format!("&labels={l}"));
        }
        let resp = self
            .client
            .get(&url)
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        resp.json().await
    }

    // ── pull requests ──

    pub async fn get_pull_requests(
        &self,
        repo: &str,
        state: &str,
    ) -> Result<Vec<PullRequest>, reqwest::Error> {
        let resp = self
            .client
            .get(format!(
                "{}/repos/{}/pulls?state={state}&sort=desc",
                self.api, repo
            ))
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        resp.json().await
    }

    pub async fn get_reviews(
        &self,
        repo: &str,
        pr_number: u64,
    ) -> Result<Vec<Review>, reqwest::Error> {
        let resp = self
            .client
            .get(format!(
                "{}/repos/{}/pulls/{}/reviews",
                self.api, repo, pr_number
            ))
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        resp.json().await
    }

    pub async fn post_review(
        &self,
        repo: &str,
        pr_number: u64,
        state: &str,
        body: &str,
    ) -> Result<(), reqwest::Error> {
        self.client
            .post(format!(
                "{}/repos/{}/pulls/{}/reviews",
                self.api, repo, pr_number
            ))
            .header("Authorization", self.platform_auth_header())
            .json(&serde_json::json!({"event": state, "body": body}))
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    // ── comments ──

    pub async fn get_issue_comments(
        &self,
        repo: &str,
        issue_number: u64,
    ) -> Result<Vec<Comment>, reqwest::Error> {
        let resp = self
            .client
            .get(format!(
                "{}/repos/{}/issues/{}/comments",
                self.api, repo, issue_number
            ))
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        resp.json().await
    }

    pub async fn post_issue_comment(
        &self,
        repo: &str,
        issue_number: u64,
        body: &str,
    ) -> Result<(), reqwest::Error> {
        self.client
            .post(format!(
                "{}/repos/{}/issues/{}/comments",
                self.api, repo, issue_number
            ))
            .header("Authorization", self.platform_auth_header())
            .json(&serde_json::json!({"body": body}))
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    pub async fn post_comment_as_agent(
        &self,
        repo: &str,
        agent_name: &str,
        index: u32,
        issue_number: u64,
        body: &str,
    ) -> Result<(), reqwest::Error> {
        let pass = format!("pool-agent-{index}-pass");
        let auth = self.auth_header_for(agent_name, &pass);
        self.client
            .post(format!(
                "{}/repos/{}/issues/{}/comments",
                self.api, repo, issue_number
            ))
            .header("Authorization", &auth)
            .json(&serde_json::json!({"body": body}))
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    // ── agent identity management ──

    pub async fn create_agent_user(
        &self,
        repo: &str,
        index: u32,
    ) -> Option<(String, String)> {
        let name = format!("pool-{index}");
        let pass = format!("pool-agent-{index}-pass");

        // A re-claimed member may already have a Forgejo user (e.g. the user
        // owns packages and can't be deleted). Reset the password instead of
        // delete-then-create, which 422s on both calls in that case. The public
        // /users/{name} endpoint is the existence probe — the admin endpoint
        // only supports PATCH/DELETE, not GET.
        let exists = self
            .client
            .get(format!("{}/users/{name}", self.api))
            .header("Authorization", self.auth_header())
            .send()
            .await
            .map(|r| r.status().is_success())
            .unwrap_or(false);

        let status = if exists {
            info!(name, "resetting Forgejo user password");
            self.client
                .patch(format!("{}/admin/users/{name}", self.api))
                .header("Authorization", self.auth_header())
                .json(&serde_json::json!({"password": pass}))
                .send()
                .await
                .map(|r| r.status().as_u16())
        } else {
            info!(name, "creating Forgejo user");
            self.client
                .post(format!("{}/admin/users", self.api))
                .header("Authorization", self.auth_header())
                .json(&serde_json::json!({
                    "username": name,
                    "email": format!("{name}@agent.local"),
                    "password": pass,
                    "login_name": name,
                    "must_change_password": false,
                }))
                .send()
                .await
                .map(|r| r.status().as_u16())
        };

        match status {
            Ok(200) | Ok(201) => {}
            other => {
                error!(name, ?other, "failed to create user");
                return None;
            }
        }

        let _ = self
            .client
            .put(format!("{}/repos/{}/collaborators/{name}", self.api, repo))
            .header("Authorization", self.auth_header())
            .json(&serde_json::json!({"permission": "write"}))
            .send()
            .await;

        let agent_auth = self.auth_header_for(&name, &pass);
        // Drop any previous token with the same name first, so a re-claimed
        // member gets a fresh credential rather than a 422.
        let _ = self
            .client
            .delete(format!("{}/users/{name}/tokens/agent-token", self.api))
            .header("Authorization", &agent_auth)
            .send()
            .await;
        let _ = self
            .client
            .post(format!("{}/users/{name}/tokens", self.api))
            .header("Authorization", &agent_auth)
            .json(&serde_json::json!({
                "name": "agent-token",
                "scopes": ["all"],
            }))
            .send()
            .await;

        info!(name, "Forgejo identity ready");
        Some((name, pass))
    }

    pub async fn delete_agent_user(&self, name: &str) {
        info!(name, "deleting Forgejo user");
        match self
            .client
            .delete(format!("{}/admin/users/{name}", self.api))
            .header("Authorization", self.auth_header())
            .send()
            .await
        {
            Ok(resp) if resp.status().as_u16() == 204 => {
                info!(name, "Forgejo user deleted");
            }
            Ok(resp) => {
                warn!(name, status = resp.status().as_u16(), "unexpected status deleting user");
            }
            Err(e) => {
                error!(name, error = %e, "failed to delete user");
            }
        }
    }

    pub async fn write_agent_creds(&self, workspace: &str, name: &str, index: u32) {
        let pass = format!("pool-agent-{index}-pass");
        let creds_path = std::path::Path::new(workspace).join(".forgejo");
        let content = format!(
            "FORGEJO_USER={name}\nFORGEJO_PASSWORD={pass}\nFORGEJO_URL=http://forgejo:3000\n"
        );
        if let Err(e) = std::fs::write(&creds_path, &content) {
            error!(path = %creds_path.display(), error = %e, "failed to write creds");
        } else {
            let _ = std::fs::set_permissions(&creds_path, std::fs::Permissions::from_mode(0o644));
            info!(name, "wrote creds to workspace");
        }

        self.write_workspace_gitignore(workspace);
    }

    fn write_workspace_gitignore(&self, workspace: &str) {
        let path = std::path::Path::new(workspace).join(".gitignore");
        let gitignore = "\
# Agent workspace files — never commit
.forgejo
.env
.agent-name
.devcontainer/
.agents/
.goosehints
AGENTS.md
";
        if let Err(e) = std::fs::write(&path, gitignore) {
            error!(path = %path.display(), error = %e, "failed to write .gitignore");
        } else {
            info!("wrote .gitignore to workspace");
        }
    }
}

// ── Forgejo API types ──

#[derive(Debug, Clone, Deserialize)]
pub struct Label {
    pub id: u64,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    pub state: String,
    #[serde(default)]
    pub labels: Vec<Label>,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    pub state: String,
    #[serde(default)]
    pub head: Option<BranchRef>,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
pub struct BranchRef {
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub r#ref: Option<String>,
    #[serde(default)]
    pub sha: Option<String>,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
pub struct Review {
    pub id: u64,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub user: Option<User>,
}

#[derive(Debug, Deserialize)]
pub struct Comment {
    pub id: u64,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub user: Option<User>,
}

#[derive(Debug, Deserialize)]
pub struct User {
    #[serde(default)]
    pub login: String,
}

#[derive(Debug, Deserialize)]
struct Webhook {
    #[serde(default)]
    id: u64,
    #[serde(default)]
    url: String,
}
