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
const WRAPPER_OPTIONS_WITH_VALUE: &[&str] = &["-u", "-g", "-h", "-p", "-C", "-r", "-t", "-U", "-D"];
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
    let chars: Vec<char> = command.chars().collect();
    let parsed = parse_commands(&chars, 0, depth, false);
    parsed.commands.iter().find_map(|words| gate_for_words(words, depth)).or_else(|| if parsed.complete { None } else { gate_in_loose_text(command) })
}

struct ParsedCommands {
    commands: Vec<Vec<String>>,
    complete: bool,
    next: usize,
}

struct Heredoc {
    delimiter: String,
    strips_tabs: bool,
}

fn parse_commands(chars: &[char], start: usize, depth: usize, in_substitution: bool) -> ParsedCommands {
    if depth > MAX_NESTING {
        return ParsedCommands { commands: vec![], complete: false, next: chars.len() };
    }
    let mut commands: Vec<Vec<String>> = vec![];
    let mut complete = true;
    let mut words: Vec<String> = vec![];
    let mut word = String::new();
    let mut in_word = false;
    let mut group_depth = 0;
    let mut heredocs: Vec<Heredoc> = vec![];
    let mut i = start;
    let end_word = |words: &mut Vec<String>, word: &mut String, in_word: &mut bool| {
        if *in_word {
            words.push(std::mem::take(word));
            *in_word = false;
        }
    };
    while i < chars.len() {
        if let Some(inside) = parse_substitution(chars, i, depth) {
            commands.extend(inside.commands);
            complete &= inside.complete;
            i = inside.next;
            continue;
        }
        match chars[i] {
            '\'' => {
                in_word = true;
                i += 1;
                while i < chars.len() && chars[i] != '\'' {
                    word.push(chars[i]);
                    i += 1;
                }
                complete &= i < chars.len();
            }
            '"' => {
                in_word = true;
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' && i + 1 < chars.len() {
                        i += 1;
                    } else if let Some(inside) = parse_substitution(chars, i, depth) {
                        commands.extend(inside.commands);
                        complete &= inside.complete;
                        i = inside.next;
                        continue;
                    }
                    word.push(chars[i]);
                    i += 1;
                }
                complete &= i < chars.len();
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
            '<' if chars.get(i + 1) == Some(&'<') && chars.get(i + 2) != Some(&'<') => {
                let (heredoc, next) = read_heredoc_start(chars, i + 2);
                heredocs.push(heredoc);
                i = next;
                continue;
            }
            '\n' => {
                end_word(&mut words, &mut word, &mut in_word);
                if !words.is_empty() {
                    commands.push(std::mem::take(&mut words));
                }
                let (next, terminated) = skip_heredoc_bodies(chars, i + 1, &mut heredocs);
                complete &= terminated;
                i = next;
                continue;
            }
            ')' if group_depth == 0 && in_substitution => {
                end_word(&mut words, &mut word, &mut in_word);
                if !words.is_empty() {
                    commands.push(std::mem::take(&mut words));
                }
                return ParsedCommands { commands, complete: complete && heredocs.is_empty(), next: i + 1 };
            }
            ';' | '&' | '|' | '(' | ')' => {
                if chars[i] == '(' {
                    group_depth += 1;
                } else if chars[i] == ')' && group_depth > 0 {
                    group_depth -= 1;
                }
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
    ParsedCommands { commands, complete: complete && !in_substitution && heredocs.is_empty(), next: chars.len() }
}

fn parse_substitution(chars: &[char], i: usize, depth: usize) -> Option<ParsedCommands> {
    match chars[i] {
        '$' if chars.get(i + 1) == Some(&'(') => Some(parse_commands(chars, i + 2, depth + 1, true)),
        '`' => {
            let end = chars[i + 1..].iter().position(|c| *c == '`').map(|p| i + 1 + p);
            let inner: Vec<char> = chars[i + 1..end.unwrap_or(chars.len())].to_vec();
            let inside = parse_commands(&inner, 0, depth + 1, false);
            Some(ParsedCommands { commands: inside.commands, complete: inside.complete && end.is_some(), next: end.map_or(chars.len(), |e| e + 1) })
        }
        _ => None,
    }
}

fn read_heredoc_start(chars: &[char], start: usize) -> (Heredoc, usize) {
    let mut i = start;
    let strips_tabs = chars.get(i) == Some(&'-');
    if strips_tabs {
        i += 1;
    }
    while i < chars.len() && (chars[i] == ' ' || chars[i] == '\t') {
        i += 1;
    }
    let mut delimiter = String::new();
    let quote = chars.get(i).copied().filter(|c| *c == '\'' || *c == '"');
    if quote.is_some() {
        i += 1;
    }
    while i < chars.len() {
        let c = chars[i];
        if quote.is_some_and(|q| q == c) {
            i += 1;
            break;
        }
        if quote.is_none() && (c.is_whitespace() || ";&|()<>".contains(c)) {
            break;
        }
        if c != '\\' || quote.is_some() {
            delimiter.push(c);
        }
        i += 1;
    }
    (Heredoc { delimiter, strips_tabs }, i)
}

fn skip_heredoc_bodies(chars: &[char], start: usize, heredocs: &mut Vec<Heredoc>) -> (usize, bool) {
    let mut i = start;
    for heredoc in heredocs.drain(..) {
        loop {
            if i >= chars.len() {
                return (chars.len(), false);
            }
            let end = chars[i..].iter().position(|c| *c == '\n').map_or(chars.len(), |p| i + p);
            let line: String = chars[i..end].iter().collect();
            i = (end + 1).min(chars.len());
            let line = if heredoc.strips_tabs { line.trim_start_matches('\t') } else { line.as_str() };
            if line == heredoc.delimiter {
                break;
            }
        }
    }
    (i, true)
}

fn gate_in_loose_text(text: &str) -> Option<Gate> {
    let loose: String = text.chars().map(|c| if "'\"`\\$".contains(c) { ' ' } else { c }).collect();
    loose.split(|c| ";&|()<>\n".contains(c)).find_map(|segment| {
        let words: Vec<String> = segment.split_whitespace().map(String::from).collect();
        (0..words.len()).find_map(|at| match words[at].rsplit('/').next().unwrap_or_default() {
            "git" => gate_for_git(&words[at + 1..]),
            "gh" => gate_for_gh(&words[at + 1..]),
            _ => None,
        })
    })
}

fn is_variable_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !name.starts_with(|c: char| c.is_ascii_digit()))
}

fn gate_for_words(words: &[String], depth: usize) -> Option<Gate> {
    let mut start = 0;
    let mut after_wrapper = false;
    while let Some(word) = words.get(start) {
        if WORDS_BEFORE_COMMAND.contains(&word.as_str()) {
            after_wrapper = true;
            start += 1;
        } else if is_variable_assignment(word) || (after_wrapper && word.starts_with(|c: char| c.is_ascii_digit())) {
            start += 1;
        } else if after_wrapper && word.starts_with('-') {
            start += if WRAPPER_OPTIONS_WITH_VALUE.contains(&word.as_str()) { 2 } else { 1 };
        } else {
            break;
        }
    }
    let program = words.get(start)?.rsplit('/').next().unwrap_or_default();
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
