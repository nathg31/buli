use super::files::{ShipFile, ShipPullRequest};
use crate::git::pr_details;
use anyhow::{bail, Result};
use futures_util::future::join_all;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

const CACHE_LIFETIME: Duration = Duration::from_secs(60);
static CACHE: LazyLock<Mutex<HashMap<String, (Instant, Value)>>> = LazyLock::new(Default::default);

pub fn cached(url: &str, now: Instant) -> Option<Value> {
    CACHE.lock().get(url).filter(|(stored_at, _)| now.duration_since(*stored_at) < CACHE_LIFETIME).map(|(_, details)| details.clone())
}

pub fn store(url: &str, now: Instant, details: &Value) {
    CACHE.lock().insert(url.to_string(), (now, details.clone()));
}

pub fn owner_and_name(url: &str) -> Result<(String, String)> {
    let path = url.strip_prefix("https://github.com/").unwrap_or_default();
    let mut parts = path.split('/');
    match (parts.next(), parts.next()) {
        (Some(owner), Some(name)) if !owner.is_empty() && !name.is_empty() => Ok((owner.to_string(), name.to_string())),
        _ => bail!("Cannot read the GitHub repository from {url}."),
    }
}

fn owner_and_repo(url: &str) -> Result<String> {
    let (owner, name) = owner_and_name(url)?;
    Ok(format!("{owner}/{name}"))
}

async fn live_details(ticket_dir: &Path, pr: &ShipPullRequest, refresh: bool) -> Result<Value> {
    if !refresh {
        if let Some(details) = cached(&pr.url, Instant::now()) {
            return Ok(details);
        }
    }
    let details = pr_details(ticket_dir, &owner_and_repo(&pr.url)?, pr.number).await?;
    store(&pr.url, Instant::now(), &details);
    Ok(details)
}

pub async fn live_pull_requests(ticket_dir: &Path, ship: &ShipFile, refresh: bool) -> Vec<Value> {
    join_all(ship.pull_requests.iter().map(|pr| async move {
        match live_details(ticket_dir, pr, refresh).await {
            Ok(details) => json!({ "repo": pr.repo, "number": pr.number, "details": details, "error": null }),
            Err(e) => json!({ "repo": pr.repo, "number": pr.number, "details": null, "error": e.to_string() }),
        }
    }))
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cached_pull_request_is_kept_for_sixty_seconds() {
        let url = "https://github.com/acme/cache-test/pull/1";
        let stored_at = Instant::now();
        store(url, stored_at, &json!({ "title": "kept" }));
        assert_eq!(cached(url, stored_at + Duration::from_secs(59)), Some(json!({ "title": "kept" })));
        assert_eq!(cached(url, stored_at + Duration::from_secs(61)), None);
        assert_eq!(cached("https://github.com/acme/cache-test/pull/2", stored_at), None);
    }

    #[test]
    fn the_repository_is_read_from_the_pull_request_url() {
        assert_eq!(owner_and_repo("https://github.com/volubileai/cts/pull/1234").unwrap(), "volubileai/cts");
        assert!(owner_and_repo("https://gitlab.com/volubileai/cts/pull/1234").is_err());
        assert!(owner_and_repo("https://github.com/volubileai").is_err());
    }
}
