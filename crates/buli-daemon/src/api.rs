//! RPC surface used by the UI: `POST /rpc { method, params }`.

use crate::util::{now_ms, str_of};
use crate::{git, phases, Core};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

pub(crate) fn need<'a>(p: &'a Value, key: &str) -> Result<&'a str> {
    str_of(p, key).ok_or_else(|| anyhow!("Missing parameter: {key}"))
}

pub async fn dispatch(buli: &Core, method: &str, p: &Value) -> Result<Value> {
    if let Some(m) = crate::modules::owner(method) {
        if !buli.module_enabled(m.id) {
            bail!("The {} module is turned off. Turn it on in Settings → Modules.", m.name);
        }
        return (m.rpc)(buli, method, p).await;
    }
    Ok(match method {
        "snapshot" => buli.snapshot()?,
        "daemon.info" => json!({ "version": env!("CARGO_PKG_VERSION"), "startedAt": buli.started_at, "agents": buli.agents.active_count(), "dataDir": buli.data_dir }),

        // ---------------------------------------------------------------- structure
        "project.create" => buli.project_create(p)?,
        "project.update" => { buli.project_update(p)?; json!({}) }
        "project.delete" => { buli.project_delete(need(p, "id")?)?; json!({}) }
        // Names only: a value goes in and never comes back out.
        "project.envList" => buli.project_env_list(need(p, "projectId")?)?,
        "project.envSet" => { buli.project_env_set(need(p, "projectId")?, need(p, "name")?, p["value"].as_str().unwrap_or(""))?; json!({}) }
        "project.envDelete" => { buli.project_env_delete(need(p, "projectId")?, need(p, "name")?)?; json!({}) }
        "space.create" => buli.space_create(p)?,
        "space.update" => { buli.space_update(p)?; json!({}) }
        "space.delete" => { buli.space_delete(need(p, "id")?)?; json!({}) }
        "section.create" => buli.section_create(p)?,
        "section.update" => { buli.section_update(p)?; json!({}) }
        "section.delete" => { buli.section_delete(need(p, "id")?)?; json!({}) }

        // ---------------------------------------------------------------- integrations
        "integration.connect" => buli.integration_connect(need(p, "projectId")?, str_of(p, "kind").unwrap_or("sentry")).await?,
        "integration.disconnect" => { buli.integration_disconnect(need(p, "id")?)?; json!({}) }
        "integration.setOrg" => { buli.integration_set_org(need(p, "id")?, need(p, "org")?)?; json!({}) }
        "integration.sentryProjects" => json!(buli.sentry_projects(need(p, "projectId")?).await?),

        // ---------------------------------------------------------------- sessions
        "session.create" => buli.session_create(p).await?,
        "session.update" => {
            // Renaming an untitled session also gives its provisional branch a matching name.
            if let (Some(id), Some(title)) = (str_of(p, "id"), str_of(p, "title")) {
                if buli.session(id)?["provisional"] == 1 {
                    buli.name_session(id, title).await?;
                }
            }
            buli.session_update(p)?;
            json!({})
        }
        "ephemeral.create" => buli.ephemeral_create(p)?,
        "session.delete" => { buli.session_delete(need(p, "id")?, p["removeWorktree"] == true).await?; json!({}) }
        "session.archive" => { buli.session_archive(need(p, "id")?).await?; json!({}) }
        "session.restore" => { buli.session_restore(need(p, "id")?)?; json!({}) }
        "session.close" => { buli.session_close(need(p, "id")?)?; json!({}) }
        "session.get" => {
            let id = need(p, "id")?;
            let s = buli.session(id)?;
            let draft = buli.draft_get(id)?;
            json!({
                "session": s,
                "meta": buli.agents.meta(id),
                // Ephemeral chats run in safe mode: none of the project's or the user's commands apply.
                "customCommands": if s["surface"] == "ephemeral" { json!([]) } else {
                    json!(crate::custom_commands::scan(&buli.session_cwd(&s), std::env::var_os("HOME").map(std::path::PathBuf::from).as_deref()))
                },
                "alive": buli.agents.is_alive(id),
                "draft": draft.0,
                "draftAttachments": draft.1,
                "gates": buli.store.rows("SELECT phase, status, requested_at, decided_at, note FROM gates WHERE session_id = ?", &[json!(id)])?,
                "lastSeq": s["lastSeq"],
                "interrupted": buli.store.scalar_i64("SELECT COUNT(*) FROM turns t WHERE t.session_id = ? AND t.status = 'interrupted' AND t.started_at = (SELECT MAX(started_at) FROM turns WHERE session_id = ?)", &[json!(id), json!(id)])? > 0,
                "queued": buli.store.scalar_i64("SELECT COUNT(*) FROM outbox WHERE session_id = ? AND state = 'queued'", &[json!(id)])?,
                "queue": buli.queue_list(id)?,
            })
        }
        "session.send" => {
            let id = need(p, "id")?;
            let attachments = crate::attachments::normalize(&p["attachments"])?;
            let excerpts = crate::attachments::normalize_excerpts(&p["excerpts"])?;
            let text = p["text"].as_str().unwrap_or("");
            if text.trim().is_empty() && attachments.is_empty() && excerpts.is_empty() {
                bail!("Missing parameter: text");
            }
            // Which conversation the message is for: a follow-up thread, or the phased one (null / absent).
            if !buli.session(id)?["worktreeRemovedAt"].is_null() {
                bail!("The worktree was removed — this session is read-only.");
            }
            let thread = str_of(p, "thread");
            buli.activate_conversation(id, thread)?;
            let s = buli.session(id)?;
            let preamble = match thread {
                // The first message of a follow-up carries the session's summary.
                Some(t) => {
                    let seen = buli.store.scalar_i64("SELECT COUNT(*) FROM journal WHERE session_id = ? AND kind = 'user' AND thread = ?", &[json!(id), json!(t)])?;
                    if seen == 0 { Some(buli.followup_preamble(&s)?) } else { None }
                }
                // The first message of a phase carries that phase's instructions.
                None => match (s["spaceKind"].as_str(), s["phase"].as_str()) {
                    (Some("dev"), Some(phase)) if s["automationRunId"].is_null() => {
                        let seen = buli.store.scalar_i64("SELECT COUNT(*) FROM journal WHERE session_id = ? AND kind = 'user' AND phase = ? AND thread IS NULL", &[json!(id), json!(phase)])?;
                        if seen == 0 { Some(phases::instructions(phase).to_string()) } else { None }
                    }
                    _ => None,
                },
            };
            buli.send_message_with(id, text, &attachments, &excerpts, preamble.as_deref(), false, str_of(p, "whenBusy")).await?;
            json!({})
        }
        "queue.remove" => buli.queue_remove(need(p, "id")?)?,
        "queue.sendNow" => { buli.queue_send_now(need(p, "id")?)?; json!({}) }
        "session.interrupt" => { buli.interrupt(need(p, "id")?).await?; json!({}) }
        "session.resume" => { buli.resume(need(p, "id")?).await?; json!({}) }
        "session.setOptions" => {
            let id = need(p, "id")?;
            // Model and effort are launch flags, and an ephemeral chat cannot be relaunched: its
            // conversation only lives in its process.
            let ephemeral = buli.session(id)?["surface"] == "ephemeral";
            if ephemeral && ["model", "effort", "fast"].iter().any(|k| !p[*k].is_null()) {
                return Err(anyhow!("An ephemeral chat keeps the model it started with. Start over to change it."));
            }
            buli.session_update(p)?;
            if let Some(mode) = str_of(p, "permissionMode") {
                buli.apply_permission_mode(id, mode);
            }
            if !ephemeral {
                buli.restart_if_idle(id)?;
            }
            json!({})
        }
        // `/clear`: a fresh Claude conversation; the Buli transcript above is kept for reference.
        "session.clear" => {
            let id = need(p, "id")?;
            buli.agents.stop(id);
            buli.mark_interrupted(id)?;
            buli.reset_conversation(id)?;
            buli.system_note(id, "Conversation cleared — Claude starts from a fresh context. The history above is kept for reference.")?;
            json!({})
        }
        "thread.create" => buli.thread_create(need(p, "sessionId")?)?,
        "thread.list" => json!(buli.thread_list(need(p, "sessionId")?)?),
        "thread.rename" => { buli.thread_rename(need(p, "id")?, p["title"].as_str().unwrap_or(""))?; json!({}) }
        "session.turns" => json!(buli.store.rows(
            "SELECT id, phase, thread, started_at, ended_at, status, cost_usd, input_tokens, output_tokens, model FROM turns WHERE session_id = ? ORDER BY started_at DESC LIMIT 50",
            &[json!(need(p, "id")?)],
        )?),
        "journal.list" => json!(buli.journal_list(need(p, "sessionId")?, p["after"].as_i64().unwrap_or(0))?),
        "draft.set" => {
            let attachments = crate::attachments::normalize(&p["attachments"])?;
            buli.draft_set(need(p, "sessionId")?, p["text"].as_str().unwrap_or(""), &attachments)?;
            json!({})
        }
        "permission.answer" => { buli.answer_permission(need(p, "id")?, p["allow"] == true, str_of(p, "message"), str_of(p, "remember"), Some(&p["answers"]).filter(|a| !a.is_null()))?; json!({}) }
        "permission.rules" => json!(buli.permission_rules(need(p, "projectId")?)?),
        "permission.removeRule" => { buli.permission_rule_remove(need(p, "projectId")?, need(p, "rule")?)?; json!({}) }
        "question.answer" => {
            let answer = need(p, "answer")?;
            let sid = buli.question_answer(need(p, "id")?, answer)?;
            buli.send_message(&sid, answer, Some("[Buli] The user answered your question:"), false).await?;
            json!({})
        }

        // ---------------------------------------------------------------- phases
        "gate.approve" => buli.gate_approve(need(p, "sessionId")?).await?,
        "gate.requestChanges" => { buli.gate_request_changes(need(p, "sessionId")?, p["note"].as_str().unwrap_or("")).await?; json!({}) }
        "artifacts.list" => json!(buli.artifacts_list(need(p, "sessionId")?)?),
        "artifact.setStatus" => {
            let id = need(p, "id")?;
            let status = need(p, "status")?;
            buli.artifact_set_status(id, status)?;
            if status == "changes" {
                let a = buli.store.row("SELECT session_id, title FROM artifacts WHERE id = ?", &[json!(id)])?.ok_or_else(|| anyhow!("Artifact not found"))?;
                let note = p["note"].as_str().unwrap_or("").trim();
                if !note.is_empty() {
                    let text = format!("Changes requested on “{}”: {note}", a["title"].as_str().unwrap_or("the mockup"));
                    buli.send_message(a["sessionId"].as_str().unwrap_or_default(), &text, None, false).await?;
                }
            }
            json!({})
        }
        "review.get" => buli.review_get(need(p, "sessionId")?).await?,
        "review.skipE2e" => { buli.e2e_skip(need(p, "sessionId")?)?; json!({}) }
        "review.setAutoE2e" => { buli.e2e_set_auto(need(p, "sessionId")?, p["auto"] == true)?; json!({}) }
        "review.rerun" => buli.e2e_start(need(p, "sessionId")?, false).await?,
        "review.chatCreate" => buli.review_chat_create(p)?,
        "manual.toggle" => { buli.manual_toggle(need(p, "id")?)?; json!({}) }
        "summary.get" => buli.summary_get(need(p, "sessionId")?).await?,

        // ---------------------------------------------------------------- git
        "git.changes" => {
            let s = buli.session(need(p, "sessionId")?)?;
            if s["spaceKind"] != "dev" || !s["worktreeRemovedAt"].is_null() { json!([]) } else { json!(git::changes(&buli.session_cwd(&s), str_of(&s, "base"), p["uncommitted"] == true).await?) }
        }
        "git.sessionCommits" => {
            let s = buli.session(need(p, "sessionId")?)?;
            if s["spaceKind"] != "dev" || !s["worktreeRemovedAt"].is_null() || s["workspace"] != "worktree" { json!([]) } else { json!(git::branch_commits(&buli.session_cwd(&s), str_of(&s, "base")).await?) }
        }
        "ship.status" => buli.ship_status(need(p, "sessionId")?).await?,
        "git.commit" => buli.ship_commit(need(p, "sessionId")?, p["message"].as_str().unwrap_or("")).await?,
        "git.push" => buli.ship_push(need(p, "sessionId")?).await?,
        "git.mergeLocal" => buli.ship_merge_local(need(p, "sessionId")?).await?,
        "session.cleanup" => buli.ship_cleanup(need(p, "sessionId")?).await?,
        // Git Tree: graph, refs and working copies of a space's repository.
        "git.branches" => {
            let space = buli.space(need(p, "spaceId")?)?;
            let repo = std::path::PathBuf::from(str_of(&space, "repoPath").ok_or_else(|| anyhow!("This space has no repository"))?);
            if !repo.join(".git").exists() {
                return Ok(json!({ "current": null, "default": null, "branches": [] }));
            }
            json!({ "current": git::current_branch(&repo).await?, "default": git::default_branch(&repo).await?, "branches": git::branches(&repo).await? })
        }
        "git.diff" => {
            let s = buli.session(need(p, "sessionId")?)?;
            json!(git::file_diff(&buli.session_cwd(&s), str_of(&s, "base"), need(p, "path")?, p["uncommitted"] == true).await?)
        }
        "pr.status" => {
            let id = need(p, "sessionId")?;
            let s = buli.session(id)?;
            if s["spaceKind"] != "dev" {
                return Ok(json!({ "pr": null }));
            }
            let cwd = buli.session_cwd(&s);
            let pr = git::pr_status(&cwd).await;
            if let Some(pr) = &pr {
                if pr["number"] != s["pr"] {
                    buli.store.exec("UPDATE sessions SET pr_number = ?, pr_url = ? WHERE id = ?", &[pr["number"].clone(), pr["url"].clone(), json!(id)])?;
                    buli.changed();
                }
            }
            json!({ "pr": pr, "hasRemote": git::has_remote(&cwd).await })
        }
        "pr.create" => {
            let id = need(p, "sessionId")?;
            let s = buli.session(id)?;
            if s["workspace"] != "worktree" {
                bail!("Pull requests are opened from a worktree session. This one works on the current branch.");
            }
            let body = buli
                .store
                .row("SELECT v.content FROM artifacts a JOIN artifact_versions v ON v.artifact_id = a.id WHERE a.session_id = ? AND a.kind IN ('summary','spec','intent') ORDER BY (a.kind = 'summary') DESC, (a.kind = 'spec') DESC, v.v DESC LIMIT 1", &[json!(id)])?
                .and_then(|r| crate::util::string_of(&r, "content"))
                .unwrap_or_else(|| format!("Opened from Buli session “{}”.", s["title"].as_str().unwrap_or("")));
            let pr = git::pr_create(&buli.session_cwd(&s), s["title"].as_str().unwrap_or("Changes"), &body, str_of(&s, "base")).await?;
            buli.store.exec("UPDATE sessions SET pr_number = ?, pr_url = ? WHERE id = ?", &[pr["number"].clone(), pr["url"].clone(), json!(id)])?;
            buli.system_note(id, &format!("Opened pull request {}", pr["url"].as_str().unwrap_or("")))?;
            buli.changed();
            pr
        }
        "pr.merge" => {
            let id = need(p, "sessionId")?;
            let s = buli.session(id)?;
            git::pr_merge(&buli.session_cwd(&s)).await?;
            buli.ship_mark_merged(id)?;
            buli.system_note(id, &format!("Merged pull request #{}", s["pr"]))?;
            buli.changed();
            json!({})
        }

        // ---------------------------------------------------------------- files
        "files.tree" => buli.file_tree(need(p, "spaceId")?, p["checkoutId"].as_str().unwrap_or("main")).await?,
        "files.read" => buli.file_read(need(p, "spaceId")?, p["checkoutId"].as_str().unwrap_or("main"), need(p, "path")?).await?,
        "files.stat" => {
            let paths: Vec<&str> = p["paths"].as_array().map(|a| a.iter().filter_map(|v| v.as_str()).collect()).unwrap_or_default();
            json!(buli.stat_paths(&paths))
        }
        "files.reveal" => { buli.reveal(need(p, "abs")?).await?; json!({}) }
        "files.open" => { buli.open_external(need(p, "target")?).await?; json!({}) }

        // ---------------------------------------------------------------- run
        "run.targets" => json!(buli.run_targets(need(p, "sessionId")?)?),
        "run.start" => {
            let id = need(p, "sessionId")?;
            let s = buli.session(id)?;
            let mut opts = p.clone();
            opts["cwd"] = json!(buli.session_cwd(&s));
            opts["spaceId"] = s["spaceId"].clone();
            opts["branch"] = s["branch"].clone();
            buli.env_start(&opts)?
        }
        "run.stop" => { buli.env_stop(need(p, "id")?)?; json!({}) }
        "run.output" => buli.env_output(need(p, "id")?, p["after"].as_i64().unwrap_or(0))?,
        "run.latest" => json!(buli.env_latest(need(p, "sessionId")?)?),
        "run.write" => { buli.runs.write(need(p, "id")?, p["data"].as_str().unwrap_or(""))?; json!({}) }
        "run.resize" => { buli.runs.resize(need(p, "id")?, p["cols"].as_u64().unwrap_or(100) as u16, p["rows"].as_u64().unwrap_or(30) as u16)?; json!({}) }
        "run.freePort" => {
            let l = std::net::TcpListener::bind("127.0.0.1:0")?;
            json!({ "port": l.local_addr()?.port() })
        }
        // Whether something answers on a local port: the in-app browser waits for the dev server.
        "run.probe" => {
            let port = p["port"].as_u64().filter(|p| (1..=65535).contains(p)).ok_or_else(|| anyhow!("port required"))? as u16;
            let up = tokio::time::timeout(std::time::Duration::from_millis(400), tokio::net::TcpStream::connect(("127.0.0.1", port))).await.map(|r| r.is_ok()).unwrap_or(false);
            json!({ "up": up })
        }

        // ---------------------------------------------------------------- simulator
        "sim.status" => buli.sim_status(p["recheck"] == true),
        "sim.devices" => buli.sim_devices(need(p, "sessionId")?).await?,
        "sim.connect" => buli.sim_connect(need(p, "sessionId")?, need(p, "udid")?).await?,
        "sim.disconnect" => { buli.sim_release(need(p, "sessionId")?); json!({}) }
        "sim.shutdown" => { buli.sim_shutdown(need(p, "sessionId")?).await?; json!({}) }
        "sim.appearance" => buli.sim_appearance(need(p, "sessionId")?, str_of(p, "value")).await?,
        "sim.screenshot" => buli.sim_screenshot(need(p, "sessionId")?).await?,

        // ---------------------------------------------------------------- overview
        "attention.list" => json!(buli.attention_list(str_of(p, "projectId")).await?),
        "search" => json!(buli.search(p["q"].as_str().unwrap_or(""), p)?),

        // ---------------------------------------------------------------- automations
        "automation.save" => buli.automation_save(p)?,
        "automation.toggle" => { buli.automation_toggle(need(p, "id")?)?; json!({}) }
        "automation.delete" => { buli.automation_delete(need(p, "id")?)?; json!({}) }
        "automation.run" => buli.automation_run(need(p, "id")?).await?,

        // ---------------------------------------------------------------- settings
        "agent.detect" => buli.agent_detect(need(p, "id")?, str_of(p, "path")).await?,
        "agent.validate" => buli.agent_validate(need(p, "id")?).await?,
        "agent.setDefault" => { buli.store.set_setting("default_agent", &json!(need(p, "id")?))?; buli.changed(); json!({}) }
        "usage.get" => buli.usage_summary()?,
        "session.context" => buli.context_usage(need(p, "id")?).await,
        "settings.set" => {
            let key = need(p, "key")?;
            if key == "autoCompactWindow" {
                let ok = p["value"] == "auto" || p["value"].as_i64().is_some_and(|n| (100_000..=1_000_000).contains(&n));
                if !ok {
                    bail!("The autocompact window is \"auto\" or between 100k and 1M tokens.");
                }
            }
            if key == "modules" {
                buli.modules_set(&p["value"])?;
            } else {
                buli.store.set_setting(key, &p["value"])?;
            }
            if key == "autoCompactWindow" {
                // A launch flag: idle processes restart with it on the next message.
                for sid in buli.agents.alive_sessions() {
                    buli.restart_if_idle(&sid)?;
                }
            }
            buli.changed();
            json!({})
        }
        "daemon.shutdown" => {
            buli.stop_all_agents();
            buli.runs.stop_all();
            buli.sims.stop_all();
            let _ = std::fs::remove_file(buli.data_dir.join("buli-daemon.json"));
            tokio::spawn(async {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                std::process::exit(0);
            });
            json!({ "stoppedAt": now_ms() })
        }
        other => bail!("Unknown method: {other}"),
    })
}
