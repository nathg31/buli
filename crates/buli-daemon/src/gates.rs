use regex::Regex;
use serde_json::{json, Value};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    Push,
    PullRequest,
    GithubComment,
}

impl Gate {
    pub fn label(self) -> &'static str {
        match self {
            Gate::Push => "Push to approve",
            Gate::PullRequest => "Pull request to approve",
            Gate::GithubComment => "GitHub comment to approve",
        }
    }
}

const MAX_NESTING: usize = 8;
const WORDS_BEFORE_COMMAND: &[&str] = &["rtk", "proxy", "env", "command", "time", "timeout", "nice", "nohup", "sudo", "exec", "xargs", "{", "}", "if", "then", "do", "else", "elif", "while", "until", "!"];
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash"];
const GIT_OPTIONS_WITH_VALUE: &[&str] = &["-C", "-c", "--git-dir", "--work-tree", "--namespace", "--super-prefix", "--config-env"];
const PR_ACTIONS_NEEDING_CLICK: &[&str] = &["create", "edit", "ready", "merge", "close", "reopen", "review", "update-branch", "revert"];
const API_OPTIONS_WITH_VALUE: &[&str] = &["-H", "--header", "-q", "--jq", "-t", "--template", "--cache", "--hostname", "-p", "--preview"];
const API_FIELD_OPTIONS: &[&str] = &["-f", "-F", "--field", "--raw-field"];
const FREE_MUTATIONS: &[&str] = &["addPullRequestReviewThreadReply", "resolveReviewThread"];

pub fn gate_for_tool_call(tool: &str, input: &Value) -> Option<Gate> {
    if tool != "Bash" {
        return None;
    }
    gate_for_command(input["command"].as_str()?)
}

pub fn hook_answer(body: &Value) -> Value {
    let Some(gate) = gate_for_tool_call(body["tool_name"].as_str().unwrap_or_default(), &body["tool_input"]) else {
        return json!({});
    };
    json!({ "hookSpecificOutput": { "hookEventName": "PreToolUse", "permissionDecision": "ask", "permissionDecisionReason": gate.label() } })
}

pub fn gate_for_command(command: &str) -> Option<Gate> {
    gate_for_command_at(command, 0)
}

fn gate_for_command_at(command: &str, depth: usize) -> Option<Gate> {
    split_simple_commands(command, depth).iter().find_map(|words| gate_for_words(words, depth))
}

fn split_simple_commands(command: &str, depth: usize) -> Vec<Vec<String>> {
    if depth > MAX_NESTING {
        return vec![];
    }
    let chars: Vec<char> = command.chars().collect();
    let mut commands: Vec<Vec<String>> = vec![];
    let mut words: Vec<String> = vec![];
    let mut word = String::new();
    let mut in_word = false;
    let mut i = 0;
    let end_word = |words: &mut Vec<String>, word: &mut String, in_word: &mut bool| {
        if *in_word {
            words.push(std::mem::take(word));
            *in_word = false;
        }
    };
    while i < chars.len() {
        if let Some((inner, next)) = substitution_at(&chars, i) {
            commands.extend(split_simple_commands(&inner, depth + 1));
            i = next;
            continue;
        }
        let c = chars[i];
        match c {
            '\'' => {
                in_word = true;
                i += 1;
                while i < chars.len() && chars[i] != '\'' {
                    word.push(chars[i]);
                    i += 1;
                }
            }
            '"' => {
                in_word = true;
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' && i + 1 < chars.len() {
                        i += 1;
                    } else if let Some((inner, next)) = substitution_at(&chars, i) {
                        commands.extend(split_simple_commands(&inner, depth + 1));
                        i = next;
                        continue;
                    }
                    word.push(chars[i]);
                    i += 1;
                }
            }
            '\\' if chars.get(i + 1) == Some(&'\n') => i += 1,
            '\\' => {
                in_word = true;
                if let Some(next) = chars.get(i + 1) {
                    word.push(*next);
                    i += 1;
                }
            }
            '#' if !in_word => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            ';' | '&' | '|' | '\n' | '(' | ')' => {
                end_word(&mut words, &mut word, &mut in_word);
                if !words.is_empty() {
                    commands.push(std::mem::take(&mut words));
                }
            }
            c if c.is_whitespace() => end_word(&mut words, &mut word, &mut in_word),
            c => {
                in_word = true;
                word.push(c);
            }
        }
        i += 1;
    }
    end_word(&mut words, &mut word, &mut in_word);
    if !words.is_empty() {
        commands.push(words);
    }
    commands
}

fn substitution_at(chars: &[char], i: usize) -> Option<(String, usize)> {
    match chars[i] {
        '$' if chars.get(i + 1) == Some(&'(') => Some(text_in_dollar_parentheses(chars, i + 2)),
        '`' => Some(text_in_backticks(chars, i + 1)),
        _ => None,
    }
}

fn text_in_dollar_parentheses(chars: &[char], start: usize) -> (String, usize) {
    let mut depth = 1;
    let mut i = start;
    while i < chars.len() {
        match chars[i] {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        i += 1;
    }
    (chars[start..i.min(chars.len())].iter().collect(), i + 1)
}

fn text_in_backticks(chars: &[char], start: usize) -> (String, usize) {
    let end = chars[start..].iter().position(|c| *c == '`').map_or(chars.len(), |p| start + p);
    (chars[start..end].iter().collect(), end + 1)
}

fn is_variable_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !name.starts_with(|c: char| c.is_ascii_digit()))
}

fn gate_for_words(words: &[String], depth: usize) -> Option<Gate> {
    let mut after_wrapper = false;
    let start = words.iter().position(|w| {
        if WORDS_BEFORE_COMMAND.contains(&w.as_str()) {
            after_wrapper = true;
            return false;
        }
        !is_variable_assignment(w) && !(after_wrapper && (w.starts_with('-') || w.chars().all(|c| c.is_ascii_digit())))
    })?;
    let program = words[start].rsplit('/').next().unwrap_or_default();
    let args = &words[start + 1..];
    match program {
        "git" => gate_for_git(args),
        "gh" => gate_for_gh(args),
        "eval" => gate_for_command_at(&args.join(" "), depth + 1),
        shell if SHELLS.contains(&shell) => {
            let script_at = args.iter().position(|a| a.starts_with('-') && !a.starts_with("--") && a.contains('c'))? + 1;
            gate_for_command_at(args.get(script_at)?, depth + 1)
        }
        _ => None,
    }
}

fn gate_for_git(args: &[String]) -> Option<Gate> {
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if GIT_OPTIONS_WITH_VALUE.contains(&arg) {
            i += 2;
        } else if arg.starts_with('-') {
            i += 1;
        } else {
            return (arg == "push").then_some(Gate::Push);
        }
    }
    None
}

fn option_value<'a>(args: &'a [String], names: &[&str]) -> Option<&'a str> {
    args.iter().enumerate().find_map(|(i, arg)| {
        if names.contains(&arg.as_str()) {
            return args.get(i + 1).map(String::as_str);
        }
        names.iter().filter(|n| n.starts_with("--")).find_map(|n| arg.strip_prefix(&format!("{n}=")))
    })
}

fn gate_for_gh(args: &[String]) -> Option<Gate> {
    let mut positional: Vec<&str> = vec![];
    let mut i = 0;
    while i < args.len() && positional.len() < 2 {
        let arg = args[i].as_str();
        if arg == "-R" || arg == "--repo" {
            i += 1;
        } else if !arg.starts_with('-') {
            positional.push(arg);
        }
        i += 1;
    }
    let rest = &args[i.min(args.len())..];
    match positional.as_slice() {
        ["pr", action] if PR_ACTIONS_NEEDING_CLICK.contains(action) => Some(Gate::PullRequest),
        ["pr", "comment"] => (!is_coderabbit_command(option_value(rest, &["-b", "--body"]))).then_some(Gate::GithubComment),
        ["issue", "comment"] => Some(Gate::GithubComment),
        ["api", ..] => gate_for_gh_api(&args[args.iter().position(|a| a == "api")? + 1..]),
        _ => None,
    }
}

fn is_coderabbit_command(body: Option<&str>) -> bool {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = PATTERN.get_or_init(|| Regex::new(r"^@coderabbitai (review|pause|resume)$").unwrap());
    body.is_some_and(|b| pattern.is_match(b.trim()))
}

fn gate_for_gh_api(args: &[String]) -> Option<Gate> {
    let mut method: Option<String> = None;
    let mut endpoint: Option<&str> = None;
    let mut sends_body = false;
    let mut fields: Vec<&str> = vec![];
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "-X" || arg == "--method" {
            method = args.get(i + 1).cloned();
            i += 1;
        } else if let Some(attached) = ["--method=", "-X"].iter().find_map(|p| arg.strip_prefix(p)).filter(|m| !m.is_empty()) {
            method = Some(attached.to_string());
        } else if API_FIELD_OPTIONS.contains(&arg) {
            sends_body = true;
            fields.extend(args.get(i + 1).map(String::as_str));
            i += 1;
        } else if let Some(attached) = ["--field=", "--raw-field=", "-f", "-F"].iter().find_map(|p| arg.strip_prefix(p)).filter(|f| !f.is_empty()) {
            sends_body = true;
            fields.push(attached);
        } else if arg == "--input" {
            sends_body = true;
            i += 1;
        } else if arg.starts_with("--input=") {
            sends_body = true;
        } else if API_OPTIONS_WITH_VALUE.contains(&arg) {
            i += 1;
        } else if !arg.starts_with('-') && endpoint.is_none() {
            endpoint = Some(arg);
        }
        i += 1;
    }
    let is_write = match &method {
        Some(m) => !m.eq_ignore_ascii_case("GET"),
        None => sends_body,
    };
    if !is_write {
        return None;
    }
    let endpoint = endpoint.unwrap_or_default().trim_matches('/');
    let segments: Vec<&str> = endpoint.split('/').collect();
    let is_review_thread_reply = matches!(segments.as_slice(), [.., "pulls", _, "comments", _, "replies"]);
    let is_old_review_thread_reply = matches!(segments.as_slice(), [.., "pulls", _, "comments"]) && fields.iter().any(|f| f.starts_with("in_reply_to="));
    let is_free_graphql = endpoint == "graphql" && graphql_mutations_are_free(&fields);
    (!is_review_thread_reply && !is_old_review_thread_reply && !is_free_graphql).then_some(Gate::GithubComment)
}

fn graphql_mutations_are_free(fields: &[&str]) -> bool {
    static ROOT: OnceLock<Regex> = OnceLock::new();
    let root = ROOT.get_or_init(|| Regex::new(r"(\w+)\(input:").unwrap());
    let Some(query) = fields.iter().find_map(|f| f.strip_prefix("query=")) else {
        return false;
    };
    if query.starts_with('@') {
        return false;
    }
    let query: String = query.split_whitespace().collect();
    if (query.starts_with('{') || query.starts_with("query")) && !query.contains("mutation") {
        return true;
    }
    let mut roots = root.captures_iter(&query).map(|c| c[1].to_string()).peekable();
    roots.peek().is_some() && roots.all(|r| FREE_MUTATIONS.contains(&r.as_str()))
}
