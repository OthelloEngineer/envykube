use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

/// Strongly-typed issue identifier. Cannot be accidentally used as a PR number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct IssueNumber(pub u64);

/// Strongly-typed pull-request identifier. Cannot be accidentally used as an issue number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PrNumber(pub u64);

/// Strongly-typed repository identifier (e.g. "owner/repo").
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RepoName(pub String);

impl std::fmt::Display for IssueNumber {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{}", self.0)
    }
}

impl std::fmt::Display for PrNumber {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{}", self.0)
    }
}

impl std::fmt::Display for RepoName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl From<u64> for IssueNumber {
    fn from(n: u64) -> Self {
        Self(n)
    }
}

impl From<u64> for PrNumber {
    fn from(n: u64) -> Self {
        Self(n)
    }
}

impl From<String> for RepoName {
    fn from(s: String) -> Self {
        Self(s)
    }
}

impl From<&str> for RepoName {
    fn from(s: &str) -> Self {
        Self(s.to_owned())
    }
}

/// Events flow from the relay (Forgejo webhooks) and reconciler (periodic polls)
/// to listeners that act on them.
#[derive(Clone, Debug)]
pub enum Event {
    // ── Forgejo webhook / polling events ──
    IssueOpened {
        repo: RepoName,
        number: IssueNumber,
        title: String,
    },
    IssueLabeled {
        repo: RepoName,
        number: IssueNumber,
        label: String,
    },
    IssueUnlabeled {
        repo: RepoName,
        number: IssueNumber,
        label: String,
    },
    IssueClosed {
        repo: RepoName,
        number: IssueNumber,
    },
    IssueComment {
        repo: RepoName,
        issue_number: IssueNumber,
        comment_id: u64,
        user: String,
        body: String,
    },
    PrComment {
        repo: RepoName,
        pr_number: PrNumber,
        comment_id: u64,
        user: String,
        body: String,
    },
    PullRequestOpened {
        repo: RepoName,
        pr_number: PrNumber,
        title: String,
        head_branch: String,
    },
    PullRequestReview {
        repo: RepoName,
        pr_number: PrNumber,
        state: String,
        body: String,
    },
    PullRequestSynchronized {
        repo: RepoName,
        pr_number: PrNumber,
    },
    PullRequestMerged {
        repo: RepoName,
        pr_number: PrNumber,
    },

    // ── vCluster lifecycle events ──
    MemberProvisioned {
        name: String,
        index: u32,
    },
    MemberReady {
        name: String,
        index: u32,
    },
    MemberDestroyed {
        name: String,
    },
    MemberClaimed {
        name: String,
        index: u32,
        repo: RepoName,
        issue: IssueNumber,
    },

    // ── Agent communication events ──
    AgentPromptSent {
        name: String,
        repo: RepoName,
        issue: IssueNumber,
    },

    // ── Internal / reconciliation ──
    PoolNeedsRefill {
        current: usize,
        target: usize,
    },
    ReconciliationTick,
    Shutdown,
}

/// Wraps a `broadcast::Sender` for fanout pub/sub within the process.
#[derive(Clone)]
pub struct Bus {
    tx: broadcast::Sender<Event>,
}

impl Bus {
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity);
        Self { tx }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }

    pub fn publish(&self, event: Event) {
        let _ = self.tx.send(event);
    }
}
