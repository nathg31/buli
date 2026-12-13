use buli_daemon::gates::{gate_for_command, gate_for_tool_call, hook_answer, Gate};
use serde_json::json;

const PUSH: Option<Gate> = Some(Gate::Push);
const PULL_REQUEST: Option<Gate> = Some(Gate::PullRequest);
const COMMENT: Option<Gate> = Some(Gate::GithubComment);

fn check(cases: &[(&str, Option<Gate>)]) {
    for (command, expected) in cases {
        assert_eq!(gate_for_command(command), *expected, "{command}");
    }
}

#[test]
fn every_form_of_git_push_needs_a_click() {
    check(&[
        ("git push", PUSH),
        ("git push origin main", PUSH),
        ("git push --force-with-lease -u origin HEAD", PUSH),
        ("rtk git push", PUSH),
        ("rtk proxy git push", PUSH),
        ("git -C ../other push", PUSH),
        ("git -c user.name=x push", PUSH),
        ("git --no-pager push", PUSH),
        ("/usr/bin/git push", PUSH),
        ("FOO=1 git push", PUSH),
        ("env GIT_SSH_COMMAND=ssh git push", PUSH),
        ("cd x && git push", PUSH),
        ("git add . && git commit -m x; git push", PUSH),
        ("git fetch || git push", PUSH),
        ("echo done | git push", PUSH),
        ("git status\ngit push", PUSH),
        ("(cd x; git push)", PUSH),
        ("if true; then git push; fi", PUSH),
        ("sh -c 'git push'", PUSH),
        ("git add -A && \\\ngit push", PUSH),
        ("git add -A && \\\n  git push", PUSH),
        ("git commit -m x && \\\ngh pr create", PULL_REQUEST),
        ("# don't amend\ngit commit -m x\ngit push", PUSH),
        ("echo a #b\ngit push", PUSH),
        ("timeout 120 git push", PUSH),
        ("timeout 30s git push", PUSH),
        ("sudo -u me git push", PUSH),
        ("sudo -E -g staff git push", PUSH),
        ("env -u HOME git push", PUSH),
        ("cat > /tmp/body.md <<'EOF'\nWe don't retry here.\nEOF\ngh pr create --title x --body-file /tmp/body.md", PULL_REQUEST),
        ("cat > notes.md <<'EOF'\nIt's done\nEOF\ngit push", PUSH),
        ("cat > notes.md <<EOF\nIt's done\nEOF\ngit push", PUSH),
        ("cat > notes.md <<\"EOF\"\nIt's done\nEOF\ngit push", PUSH),
        ("cat > notes.md <<-EOF\n\tIt's done\n\tEOF\ngit push", PUSH),
        ("cat <<'A' > a.md <<'B'\nit's\nA\ndon't\nB\ngit push", PUSH),
        ("git commit -m \"$(cat <<'EOF'\nfix (edge\nEOF\n)\" && git push", PUSH),
        ("git commit -m \"$(cat <<'EOF'\nfix: don't crash\n\nbody )\nEOF\n)\" && git push", PUSH),
        ("git commit -m \"$(echo 'a (b')\" && git push", PUSH),
        ("echo \"it's\" && git push", PUSH),
        ("echo 'don\\'t'; git push", PUSH),
        ("echo $((1 + 2)) && git push", PUSH),
        ("echo \"unclosed ; git push", PUSH),
        ("echo 'unclosed ; git push", PUSH),
        ("echo $(unclosed ; git push", PUSH),
        ("echo `unclosed ; git push", PUSH),
        ("cat <<EOF\nnever ends\ngit push", PUSH),
        ("cat <<EOF", None),
        ("echo $(echo a; echo git push", PUSH),
        ("echo git push <<EOF", PUSH),
        ("x=$(echo git push <<EOF) && true", PUSH),
        ("echo `echo git push", PUSH),
        ("echo ' gh pr create", PULL_REQUEST),
        ("echo ' gh issue comment 3", COMMENT),
        ("echo ' gh api x -f a=b", COMMENT),
        ("echo ' git -C x push", PUSH),
        ("nice -n 5 git push", PUSH),
        ("env -i git push", PUSH),
        ("{ git push; }", PUSH),
        ("echo origin | xargs git push", PUSH),
        ("bash -c \"cd x && git push origin main\"", PUSH),
        ("bash -lc 'git push'", PUSH),
        ("sh -c \"bash -c 'git push'\"", PUSH),
        ("eval \"git push\"", PUSH),
        ("echo $(git push)", PUSH),
        ("echo \"$(git push)\"", PUSH),
        ("echo `git push`", PUSH),
        ("\"git\" 'push'", PUSH),
    ]);
}

#[test]
fn pull_request_changes_need_a_click() {
    check(&[
        ("gh pr create --title x --body y", PULL_REQUEST),
        ("rtk gh pr create", PULL_REQUEST),
        ("gh pr edit 12 --body y", PULL_REQUEST),
        ("gh pr ready 12", PULL_REQUEST),
        ("gh pr merge 12 --squash", PULL_REQUEST),
        ("gh pr close 12", PULL_REQUEST),
        ("gh pr reopen 12", PULL_REQUEST),
        ("gh pr review 12 --approve", PULL_REQUEST),
        ("gh pr update-branch 12", PULL_REQUEST),
        ("gh pr revert 12", PULL_REQUEST),
        ("gh -R volubileai/cts pr create", PULL_REQUEST),
        ("cd x && gh pr merge 12", PULL_REQUEST),
        ("sh -c 'gh pr create'", PULL_REQUEST),
    ]);
}

#[test]
fn comments_and_api_writes_need_a_click() {
    check(&[
        ("gh pr comment 12 --body hello", COMMENT),
        ("gh pr comment 12", COMMENT),
        ("gh pr comment 12 --body-file notes.md", COMMENT),
        ("gh pr comment 12 --body '@coderabbitai review please and fix it'", COMMENT),
        ("gh pr comment 12 --body 'hello @coderabbitai review'", COMMENT),
        ("gh pr comment 12 --body 'run @coderabbitai review'", COMMENT),
        ("gh issue comment 3 --body hello", COMMENT),
        ("gh issue comment 3 --body '@coderabbitai review'", COMMENT),
        ("gh api repos/o/r/issues/3/comments -f body=hello", COMMENT),
        ("gh api repos/o/r/issues/3/comments -F body=hello", COMMENT),
        ("gh api repos/o/r/issues/3/comments -fbody=hello", COMMENT),
        ("gh api repos/o/r/issues/3/comments --field body=hello", COMMENT),
        ("gh api repos/o/r/issues/3/comments --field=body=hello", COMMENT),
        ("gh api repos/o/r/issues/3/comments --raw-field body=hello", COMMENT),
        ("gh api repos/o/r/issues/3/comments --input body.json", COMMENT),
        ("gh api repos/o/r/issues/3/comments --input=body.json", COMMENT),
        ("gh api -X POST repos/o/r/issues/3/comments", COMMENT),
        ("gh api repos/o/r/issues/comments/9 --method PATCH", COMMENT),
        ("gh api repos/o/r/issues/comments/9 --method=DELETE", COMMENT),
        ("gh api repos/o/r/issues/comments/9 -XDELETE", COMMENT),
        ("gh api repos/o/r/pulls/3/comments -f body=x -f commit_id=y", COMMENT),
        ("gh api graphql -f query='mutation { addComment(input: {subjectId: \"x\", body: \"y\"}) { clientMutationId } }'", COMMENT),
        ("gh api graphql -f query='mutation { addPullRequestReviewThreadReply(input: {}) { clientMutationId } addComment(input: {}) { clientMutationId } }'", COMMENT),
        ("gh api graphql -f query='mutation { deleteIssue(input: {}) { clientMutationId } }'", COMMENT),
        ("gh api graphql -f query='mutation { addComment }'", COMMENT),
        ("gh api graphql -F query=@reply.graphql", COMMENT),
        ("gh api graphql -f query=\"$(cat add_comment.graphql)\"", COMMENT),
        ("gh api graphql -f query=\"$MUTATION\"", COMMENT),
        ("gh api repos/o/r/issues/3/comments \\\n-f body=x", COMMENT),
        ("gh api repos/o/r/pulls/3/comments -f body=x", COMMENT),
        ("gh api graphql --input query.json", COMMENT),
        ("gh api graphql -f other=1", COMMENT),
    ]);
}

#[test]
fn replies_to_review_threads_and_coderabbit_commands_stay_free() {
    check(&[
        ("gh api repos/o/r/pulls/3/comments/9/replies -f body='Done in abc.'", None),
        ("gh api -X POST repos/o/r/pulls/3/comments/9/replies -f body=ok", None),
        ("gh api /repos/o/r/pulls/3/comments/9/replies/ --method POST -f body=ok", None),
        ("gh api graphql -f query='mutation($id: ID!, $body: String!) { addPullRequestReviewThreadReply(input: {pullRequestReviewThreadId: $id, body: $body}) { comment { id } } }' -f id=x -f body=y", None),
        ("gh api graphql -f query='mutation { resolveReviewThread(input: {threadId: \"x\"}) { thread { id } } }'", None),
        ("gh api graphql -f query='mutation { resolveReviewThread(input: {threadId: \"x\"}) { thread { id } } addPullRequestReviewThreadReply(input: {}) { clientMutationId } }'", None),
        ("gh api repos/o/r/pulls/3/comments -f body=x -F in_reply_to=9", None),
        ("gh api \\\n  repos/o/r/pulls/3/comments/9/replies -f body=x", None),
        ("gh pr comment 12 --body '@coderabbitai review'", None),
        ("gh pr comment 12 -b '@coderabbitai pause'", None),
        ("gh pr comment 12 --body=\"@coderabbitai resume\"", None),
        ("gh pr comment 12 --body '  @coderabbitai review  '", None),
        ("rtk gh pr comment 12 --body '@coderabbitai review'", None),
    ]);
}

#[test]
fn reads_stay_free() {
    check(&[
        ("git status", None),
        ("git log --grep push", None),
        ("git log --oneline -5", None),
        ("git diff origin/main...HEAD", None),
        ("git -C x status", None),
        ("git commit -m 'git push later'", None),
        ("git checkout -b push", None),
        ("git stash push -m x", None),
        ("echo push", None),
        ("cat <<-EOF\n\tgit push\n\tEOF\ngit status", None),
        ("cat > a.md <<'EOF'\ngit push\ngh pr create\nEOF\ngit status", None),
        ("git commit -m \"$(cat <<'EOF'\nrun git push later (maybe\nEOF\n)\"", None),
        ("echo 'it's fine", None),
        ("echo \"unclosed git status", None),
        ("timeout 30s git status", None),
        ("sudo -u me ls", None),
        ("echo 'it'\\''s' git push", None),
        ("git status # git push", None),
        ("echo git push", None),
        ("echo 'git push'", None),
        ("echo \"git push origin main\"", None),
        ("grep -rn 'git push' docs", None),
        ("sh -c 'echo git push'", None),
        ("bash script.sh push", None),
        ("pnpm test", None),
        ("gh pr view 12", None),
        ("gh pr list --state open", None),
        ("gh pr diff 12", None),
        ("gh pr checks 12", None),
        ("gh pr status", None),
        ("gh issue view 3", None),
        ("gh api repos/o/r/pulls/3", None),
        ("gh api repos/o/r/pulls/3 -X GET", None),
        ("gh api repos/o/r/pulls --method get -f state=open", None),
        ("gh api repos/o/r/pulls -X GET -f state=open", None),
        ("gh api repos/o/r/pulls/3/comments --jq '.[].body'", None),
        ("gh api repos/o/r/pulls -H 'Accept: application/vnd.github+json'", None),
        ("gh api graphql -f query='{ viewer { login } }'", None),
        ("gh api graphql -f query='query($n: Int!) { repository(owner: \"o\", name: \"r\") { pullRequest(number: $n) { reviewThreads(first: 50) { nodes { id } } } } }' -F n=3", None),
    ]);
}

#[test]
fn hostile_commands_do_not_crash_and_stay_free_when_nothing_matches() {
    check(&[
        ("", None),
        ("   \n\t ", None),
        (";;;&&&|||", None),
        ("'", None),
        ("\"", None),
        ("$(", None),
        ("`", None),
        ("\\", None),
        ("git", None),
        ("git -C", None),
        ("gh", None),
        ("gh api", None),
        ("gh pr", None),
        ("gh -R", None),
        ("bash -c", None),
        ("sh -c ''", None),
        ("eval", None),
    ]);
    assert_eq!(gate_for_command("echo \"unterminated git push"), PUSH);
    assert_eq!(gate_for_command("git push '"), PUSH);
}

#[test]
fn a_very_long_command_is_read_to_the_end() {
    let long_echo = format!("echo {}", "a ".repeat(200_000));
    assert_eq!(gate_for_command(&long_echo), None);
    assert_eq!(gate_for_command(&format!("{long_echo}; git push")), PUSH);
    assert_eq!(gate_for_command(&format!("{}git push{}", "$(".repeat(100_000), ")".repeat(100_000))), PUSH, "nesting past the limit falls back to scanning the text");
    assert_eq!(gate_for_command(&format!("{}git status{}", "$(".repeat(100_000), ")".repeat(100_000))), None);
    assert_eq!(gate_for_command(&format!("{}git push{}", "$(".repeat(5), ")".repeat(5))), PUSH);
    let mut nested_eval = "git push".to_string();
    for _ in 0..12 {
        nested_eval = format!("eval '{}'", nested_eval.replace('\'', "'\\''"));
    }
    assert_eq!(gate_for_command(&nested_eval), PUSH);
}

#[test]
fn only_the_bash_tool_is_gated() {
    assert_eq!(gate_for_tool_call("Bash", &json!({ "command": "git push" })), PUSH);
    assert_eq!(gate_for_tool_call("Write", &json!({ "command": "git push" })), None);
    assert_eq!(gate_for_tool_call("Bash", &json!({})), None);
    assert_eq!(gate_for_tool_call("Bash", &json!({ "command": 12 })), None);
    assert_eq!(gate_for_tool_call("Bash", &json!(null)), None);
}

#[test]
fn the_hook_asks_when_a_command_needs_a_click_and_stays_silent_otherwise() {
    let ask = |label: &str| json!({ "hookSpecificOutput": { "hookEventName": "PreToolUse", "permissionDecision": "ask", "permissionDecisionReason": label } });
    assert_eq!(hook_answer(&json!({ "tool_name": "Bash", "tool_input": { "command": "git push" } })), ask("Push to approve"));
    assert_eq!(hook_answer(&json!({ "tool_name": "Bash", "tool_input": { "command": "gh pr create" } })), ask("Pull request to approve"));
    assert_eq!(hook_answer(&json!({ "tool_name": "Bash", "tool_input": { "command": "gh pr comment 1 -b hi" } })), ask("GitHub comment to approve"));
    assert_eq!(hook_answer(&json!({ "tool_name": "Bash", "tool_input": { "command": "git status" } })), json!({}));
    assert_eq!(hook_answer(&json!({ "tool_name": "Write", "tool_input": { "command": "git push" } })), json!({}));
    assert_eq!(hook_answer(&json!({ "tool_name": "Bash" })), json!({}));
    assert_eq!(hook_answer(&json!({ "tool_input": { "command": "git push" } })), json!({}));
    assert_eq!(hook_answer(&json!({ "tool_name": 1, "tool_input": [] })), json!({}));
    assert_eq!(hook_answer(&json!(null)), json!({}));
}
