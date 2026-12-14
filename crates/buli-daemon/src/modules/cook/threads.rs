use super::files::Thread;
use super::pull_requests::{cached, owner_and_name, store};
use super::tickets::Ticket;
use crate::git::run_in;
use crate::util::truncate;
use anyhow::{anyhow, Result};
use regex::Regex;
use futures_util::future::join_all;
use serde::Serialize;
use serde_json::Value;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Instant;

const COMMENT_EXCERPT_CHARS: usize = 300;
const REVIEW_THREADS_QUERY: &str = "query($o:String!,$r:String!,$n:Int!){repository(owner:$o,name:$r){pullRequest(number:$n){reviewThreads(first:100){nodes{id isResolved isOutdated path line comments(first:20){nodes{author{login} body url}}}}}}}";

#[derive(Serialize)]
pub struct OpenThread {
    pub id: String,
    pub author: String,
    pub path: String,
    pub line: Option<i64>,
    pub excerpt: String,
    pub verdict: Option<String>,
    pub severity: Option<String>,
    pub reason: Option<String>,
    pub fix_sha: Option<String>,
    pub reply: Option<String>,
    pub reply_posted: bool,
}

#[derive(Serialize)]
pub struct PullRequestThreads {
    pub repo: String,
    pub number: u64,
    pub error: Option<String>,
    pub threads: Vec<OpenThread>,
}

fn readable_text(comment_body: &str) -> String {
    static MARKUP: OnceLock<Regex> = OnceLock::new();
    let markup = MARKUP.get_or_init(|| Regex::new(r"(?s)<details>.*?</details>|<!--.*?-->|<[^>]*>|\*\*").unwrap());
    markup.replace_all(comment_body, " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

fn review_thread_nodes(review_threads: &Value) -> Result<&Vec<Value>> {
    review_threads["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"].as_array().ok_or_else(|| anyhow!("GitHub answered without review threads"))
}

pub fn join_open_threads(review_threads: &Value, triage_threads: &[Thread]) -> Result<Vec<OpenThread>> {
    Ok(review_thread_nodes(review_threads)?
        .iter()
        .filter(|node| node["isResolved"] == false)
        .map(|node| {
            let id = node["id"].as_str().expect("GitHub always sends the id of a review thread").to_string();
            let first_comment = &node["comments"]["nodes"][0];
            let triaged = triage_threads.iter().find(|t| t.id == id);
            OpenThread {
                author: first_comment["author"]["login"].as_str().unwrap_or("ghost").to_string(),
                path: node["path"].as_str().unwrap_or_default().to_string(),
                line: node["line"].as_i64(),
                excerpt: truncate(&readable_text(first_comment["body"].as_str().unwrap_or_default()), COMMENT_EXCERPT_CHARS),
                verdict: triaged.map(|t| t.verdict.clone()),
                severity: triaged.and_then(|t| t.severity.clone()),
                reason: triaged.map(|t| t.reason.clone()),
                fix_sha: triaged.and_then(|t| t.fix_sha.clone()),
                reply: triaged.and_then(|t| t.reply.clone()),
                reply_posted: triaged.is_some_and(|t| t.reply_posted),
                id,
            }
        })
        .collect())
}

async fn review_threads_of(ticket_dir: &Path, url: &str, number: u64, refresh: bool) -> Result<Value> {
    let cache_key = format!("{url}#review-threads");
    if !refresh {
        if let Some(review_threads) = cached(&cache_key, Instant::now()) {
            return Ok(review_threads);
        }
    }
    let (owner, name) = owner_and_name(url)?;
    let args = ["api", "graphql", "-f", &format!("query={REVIEW_THREADS_QUERY}"), "-f", &format!("o={owner}"), "-f", &format!("r={name}"), "-F", &format!("n={number}")];
    let review_threads: Value = serde_json::from_str(&run_in(ticket_dir, "gh", &args).await?)?;
    review_thread_nodes(&review_threads)?;
    store(&cache_key, Instant::now(), &review_threads);
    Ok(review_threads)
}

pub async fn open_threads(ticket_dir: &Path, ticket: &Ticket, refresh: bool) -> Vec<PullRequestThreads> {
    let ship_pull_requests = ticket.ship.iter().flat_map(|ship| &ship.pull_requests);
    let mut pull_requests: Vec<(&str, u64, &[Thread])> = ticket.triage.iter().flat_map(|triage| &triage.pull_requests).map(|pr| (pr.repo.as_str(), pr.number, pr.threads.as_slice())).collect();
    for pr in ship_pull_requests.clone() {
        if !pull_requests.iter().any(|(repo, number, _)| *repo == pr.repo && *number == pr.number) {
            pull_requests.push((pr.repo.as_str(), pr.number, &[]));
        }
    }
    join_all(pull_requests.into_iter().map(|(repo, number, triage_threads)| {
        let url = ship_pull_requests.clone().find(|pr| pr.repo == repo && pr.number == number).map(|pr| pr.url.as_str());
        async move {
            let threads_or_error = match url {
                Some(url) => review_threads_of(ticket_dir, url, number, refresh).await.and_then(|review_threads| join_open_threads(&review_threads, triage_threads)),
                None => Err(anyhow!("ship.json has no url for {repo} #{number}.")),
            };
            match threads_or_error {
                Ok(threads) => PullRequestThreads { repo: repo.to_string(), number, error: None, threads },
                Err(e) => PullRequestThreads { repo: repo.to_string(), number, error: Some(e.to_string()), threads: vec![] },
            }
        }
    }))
    .await
}
