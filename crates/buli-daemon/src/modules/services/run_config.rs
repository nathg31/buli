use regex::Regex;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::LazyLock;

pub struct RunConfig {
    pub name: String,
    pub working_dir: String,
    pub env: BTreeMap<String, String>,
    pub port: Option<u16>,
    pub command: Option<String>,
}

static NAME_AND_TYPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"<configuration [^>]*?name="([^"]*)" type="([^"]*)""#).unwrap());
static NAMED_VALUE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"<(option|env) name="([^"]*)" value="([^"]*)""#).unwrap());
static PLAIN_VALUE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"<(package-json|command|script) value="([^"]*)""#).unwrap());
static PORT_FLAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"--port (\d+)").unwrap());

fn unescape(value: &str) -> String {
    value.replace("&quot;", "\"").replace("&apos;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

fn vol_port_in(working_dir: &str) -> Option<u16> {
    let text = std::fs::read_to_string(Path::new(working_dir).join(".env.development.local")).ok()?;
    text.lines().find_map(|line| line.strip_prefix("VOL_PORT=")?.trim().parse().ok())
}

pub fn parse(xml: &str, ticket_folder: &Path) -> Option<RunConfig> {
    let xml = xml.replace("$PROJECT_DIR$", &ticket_folder.to_string_lossy());
    let header = NAME_AND_TYPE.captures(&xml)?;
    let mut options = BTreeMap::new();
    let mut env = BTreeMap::new();
    for found in NAMED_VALUE.captures_iter(&xml) {
        let target = if &found[1] == "env" { &mut env } else { &mut options };
        target.insert(unescape(&found[2]), unescape(&found[3]));
    }
    let plain: BTreeMap<String, String> = PLAIN_VALUE.captures_iter(&xml).map(|found| (found[1].to_string(), unescape(&found[2]))).collect();
    let option = |key: &str| options.get(key).map(String::as_str).unwrap_or("");

    let working_dir = match plain.get("package-json") {
        Some(package_json) => Path::new(package_json).parent().unwrap_or(Path::new("")).to_string_lossy().to_string(),
        None => option("WORKING_DIRECTORY").to_string(),
    };
    let command = match &header[2] {
        "PythonConfigurationType" => {
            let python = if Path::new(&working_dir).join(".venv/bin/python").exists() { ".venv/bin/python" } else { "python3" };
            let script = option("SCRIPT_NAME");
            let target = if option("MODULE_MODE") == "true" { format!("-m {script}") } else { shell_quote(script) };
            Some(format!("{python} {target} {}", option("PARAMETERS")).trim_end().to_string())
        }
        "js.build_tools.npm" => plain.get("command").zip(plain.get("script")).map(|(command, script)| format!("npm {command} {script}")),
        "SpringBootApplicationConfigurationType" => {
            let profiles = option("ACTIVE_PROFILES");
            let flag = if profiles.is_empty() { String::new() } else { format!(" -Dspring-boot.run.profiles={profiles}") };
            Some(format!("./mvnw spring-boot:run{flag}"))
        }
        _ => None,
    };
    let port = env
        .get("SERVER_PORT")
        .and_then(|port| port.parse().ok())
        .or_else(|| PORT_FLAG.captures(option("PARAMETERS")).and_then(|found| found[1].parse().ok()))
        .or_else(|| vol_port_in(&working_dir));
    Some(RunConfig { name: unescape(&header[1]), working_dir, env, port, command })
}

#[cfg(test)]
mod tests {
    use super::*;

    const AIHUB: &str = include_str!("../../../tests/fixtures/run-configurations/aihub.server.xml");
    const AIHUB_SLOT_3: &str = include_str!("../../../tests/fixtures/run-configurations/aihub.server.slot-3.xml");
    const API: &str = include_str!("../../../tests/fixtures/run-configurations/api.Application.xml");
    const BACKOFFICE_CHAT_SDK: &str = include_str!("../../../tests/fixtures/run-configurations/backoffice.chat-sdk.xml");
    const BACKOFFICE_DEV: &str = include_str!("../../../tests/fixtures/run-configurations/backoffice.dev.xml");
    const CALL_DECORATOR: &str = include_str!("../../../tests/fixtures/run-configurations/call-decorator.server.xml");
    const CCS: &str = include_str!("../../../tests/fixtures/run-configurations/ccs.webapp.xml");
    const CHAT_SERVER: &str = include_str!("../../../tests/fixtures/run-configurations/chat-server.server.xml");
    const CTS: &str = include_str!("../../../tests/fixtures/run-configurations/cts.Application.xml");
    const CTS_SLOT_3: &str = include_str!("../../../tests/fixtures/run-configurations/cts.Application.slot-3.xml");

    fn parsed(xml: &str) -> RunConfig {
        parse(xml, Path::new("/ws/VOL-1")).unwrap()
    }

    #[test]
    fn each_template_gives_its_name_working_dir_and_command() {
        let rows = [
            (AIHUB, "aihub", "/ws/VOL-1/aihub", "python3 -m uvicorn aihub.app:app --port 5004 --reload"),
            (API, "api", "/ws/VOL-1/api", "./mvnw spring-boot:run -Dspring-boot.run.profiles=development"),
            (BACKOFFICE_CHAT_SDK, "chat-sdk", "/ws/VOL-1/backoffice/packages/chat-sdk", "npm run demo"),
            (BACKOFFICE_DEV, "backoffice", "/ws/VOL-1/backoffice", "npm run dev"),
            (CALL_DECORATOR, "call-decorator", "/ws/VOL-1/call-decorator", "python3 '/ws/VOL-1/call-decorator/server.py'"),
            (CCS, "ccs", "/ws/VOL-1/ccs", "python3 -m apps.ccs_webapp.server"),
            (CHAT_SERVER, "chat-server", "/ws/VOL-1/chat-server", "python3 '/ws/VOL-1/chat-server/server.py'"),
            (CTS, "cts", "/ws/VOL-1/cts", "./mvnw spring-boot:run -Dspring-boot.run.profiles=development"),
        ];
        for (xml, name, working_dir, command) in rows {
            let config = parsed(xml);
            assert_eq!((config.name.as_str(), config.working_dir.as_str(), config.command.as_deref()), (name, working_dir, Some(command)));
        }
    }

    #[test]
    fn spring_boot_port_and_environment_come_from_the_rendered_slot() {
        let config = parsed(CTS_SLOT_3);
        assert_eq!(config.port, Some(8002));
        assert_eq!(config.env["SPRING_DATA_REDIS_DATABASE"], "4");
        assert_eq!(config.env["CTS_AIHUB_URL"], "http://localhost:8004");
        assert_eq!(parsed(CTS).port, None);
    }

    #[test]
    fn python_port_comes_from_the_port_flag() {
        assert_eq!(parsed(AIHUB).port, Some(5004));
        let config = parsed(AIHUB_SLOT_3);
        assert_eq!(config.port, Some(8004));
        assert_eq!(config.command.as_deref(), Some("python3 -m uvicorn aihub.app:app --port 8004 --reload"));
        assert_eq!(parsed(CCS).port, None);
    }

    #[test]
    fn npm_port_comes_from_the_backoffice_env_file() {
        let ticket = tempfile::tempdir().unwrap();
        let backoffice = ticket.path().join("backoffice");
        std::fs::create_dir_all(&backoffice).unwrap();
        std::fs::write(backoffice.join(".env.development.local"), "VOL_PORT=8082\nVOL_BASE_URL=http://localhost:8082\n").unwrap();
        assert_eq!(parse(BACKOFFICE_DEV, ticket.path()).unwrap().port, Some(8082));
        assert_eq!(parse(BACKOFFICE_CHAT_SDK, ticket.path()).unwrap().port, None);
        assert_eq!(parsed(BACKOFFICE_DEV).port, None);
    }

    #[test]
    fn python_uses_the_virtualenv_of_its_working_dir_when_there_is_one() {
        let ticket = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(ticket.path().join("ccs/.venv/bin")).unwrap();
        std::fs::write(ticket.path().join("ccs/.venv/bin/python"), "").unwrap();
        assert_eq!(parse(CCS, ticket.path()).unwrap().command.as_deref(), Some(".venv/bin/python -m apps.ccs_webapp.server"));
        assert_eq!(parse(AIHUB, ticket.path()).unwrap().command.as_deref(), Some("python3 -m uvicorn aihub.app:app --port 5004 --reload"));
    }

    #[test]
    fn a_script_path_is_quoted_for_the_shell() {
        let config = parse(CHAT_SERVER, Path::new("/ws/it's here")).unwrap();
        assert_eq!(config.command.as_deref(), Some(r"python3 '/ws/it'\''s here/chat-server/server.py'"));
    }

    #[test]
    fn spring_boot_without_profiles_has_no_profiles_flag() {
        let config = parsed(&CTS.replace(r#"<option name="ACTIVE_PROFILES" value="development" />"#, r#"<option name="ACTIVE_PROFILES" value="" />"#));
        assert_eq!(config.command.as_deref(), Some("./mvnw spring-boot:run"));
    }

    #[test]
    fn xml_escapes_in_values_are_undone() {
        let config = parsed(&CCS.replace(r#"name="PARAMETERS" value="""#, r#"name="PARAMETERS" value="--title &quot;a &amp; b&quot;""#));
        assert_eq!(config.command.as_deref(), Some(r#"python3 -m apps.ccs_webapp.server --title "a & b""#));
    }

    #[test]
    fn an_unknown_type_is_listed_without_a_command() {
        let xml = CTS.replace("SpringBootApplicationConfigurationType", "JarApplication");
        let config = parsed(&xml);
        assert_eq!((config.name.as_str(), config.command), ("cts", None));
    }

    #[test]
    fn a_file_that_is_not_a_run_configuration_is_skipped() {
        assert!(parse("<project />", Path::new("/ws/VOL-1")).is_none());
    }
}
