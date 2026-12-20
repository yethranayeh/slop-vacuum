use serde::Serialize;

const MAX_NAME_LEN: usize = 32;
const GENERIC_AGENT: &str = "agent";

/// An agent client that was found in the environment.
/// Any program can set these variables, so this is a label and not proof.
#[derive(Debug, PartialEq, Serialize)]
pub struct Agent {
    pub client: String,
    pub session: Option<String>,
}

struct KnownClient {
    name: &'static str,
    /// Variables the client sets in the shells it runs
    markers: &'static [&'static str],
    sessions: &'static [&'static str],
}

const KNOWN_CLIENTS: [KnownClient; 3] = [
    KnownClient {
        name: "claude-code",
        markers: &["CLAUDECODE"],
        sessions: &["CLAUDE_CODE_SESSION_ID"],
    },
    KnownClient {
        name: "codex",
        markers: &["CODEX_THREAD_ID", "CODEX_SANDBOX"],
        sessions: &["CODEX_SESSION_ID", "CODEX_THREAD_ID"],
    },
    KnownClient {
        name: "opencode",
        markers: &["OPENCODE"],
        sessions: &["OPENCODE_SESSION_ID"],
    },
];

/// Finds every agent client that left its mark in the environment.
// An agent can start another one, which then inherits the variables of the
//  first. They do not show which one is running now, so all are reported.
pub fn detect(variable: impl Fn(&str) -> Option<String>) -> Vec<Agent> {
    let read = |name: &&str| {
        variable(name)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };

    let mut agents: Vec<Agent> = KNOWN_CLIENTS
        .iter()
        .filter(|client| client.markers.iter().any(|marker| read(marker).is_some()))
        .map(|client| Agent {
            client: client.name.to_string(),
            session: client.sessions.iter().find_map(read),
        })
        .collect();

    // Other tools can name themselves here. Claude Code adds its version to the name.
    if let Some(name) = read(&"AI_AGENT").and_then(|value| clean_name(&value)) {
        let is_listed = agents.iter().any(|agent| name.starts_with(&agent.client));
        let adds_nothing = name == GENERIC_AGENT && !agents.is_empty();
        if !is_listed && !adds_nothing {
            agents.push(Agent {
                client: name,
                session: None,
            });
        }
    }
    agents
}

/// The clients as one part of a folder name
pub fn label(agents: &[Agent]) -> Option<String> {
    if agents.is_empty() {
        return None;
    }

    let names: Vec<&str> = agents.iter().map(|agent| agent.client.as_str()).collect();
    Some(names.join("+"))
}

/// Keeps only characters that are harmless in a folder name.
fn clean_name(value: &str) -> Option<String> {
    let lower = value.to_ascii_lowercase();
    if lower == "true" || lower.chars().all(|c| c.is_ascii_digit()) {
        return Some(GENERIC_AGENT.to_string());
    }

    let words: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let name: String = words.join("-").chars().take(MAX_NAME_LEN).collect();
    let name = name.trim_end_matches('-');

    (!name.is_empty()).then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detected(variables: &[(&str, &str)]) -> Vec<(String, Option<String>)> {
        let agents = detect(|name| {
            variables
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        });
        agents
            .into_iter()
            .map(|agent| (agent.client, agent.session))
            .collect()
    }

    fn agent(client: &str, session: Option<&str>) -> (String, Option<String>) {
        (client.to_string(), session.map(str::to_string))
    }

    #[test]
    fn known_clients_are_found_with_their_session() {
        assert_eq!(
            detected(&[
                ("CLAUDECODE", "1"),
                ("CLAUDE_CODE_SESSION_ID", "abc"),
                ("AI_AGENT", "claude-code_2-1-353_agent"),
            ]),
            [agent("claude-code", Some("abc"))]
        );
        assert_eq!(
            detected(&[("CODEX_THREAD_ID", "thread")]),
            [agent("codex", Some("thread"))]
        );
        assert_eq!(
            detected(&[("CODEX_THREAD_ID", "thread"), ("CODEX_SESSION_ID", "top")]),
            [agent("codex", Some("top"))]
        );
        assert_eq!(
            detected(&[("CODEX_SANDBOX", "seatbelt")]),
            [agent("codex", None)]
        );
        assert_eq!(
            detected(&[("OPENCODE", "1"), ("OPENCODE_SESSION_ID", "ses")]),
            [agent("opencode", Some("ses"))]
        );
    }

    #[test]
    fn an_agent_started_by_another_is_listed_with_it() {
        assert_eq!(
            detected(&[
                ("CLAUDECODE", "1"),
                ("CLAUDE_CODE_SESSION_ID", "outer"),
                ("OPENCODE", "1"),
                ("OPENCODE_SESSION_ID", "inner"),
            ]),
            [
                agent("claude-code", Some("outer")),
                agent("opencode", Some("inner")),
            ]
        );
        assert_eq!(
            detected(&[("CLAUDECODE", "1"), ("AI_AGENT", "hermes-agent")]),
            [agent("claude-code", None), agent("hermes-agent", None)]
        );
    }

    #[test]
    fn other_tools_are_taken_from_ai_agent() {
        for (value, expected) in [
            ("Hermes Agent", "hermes-agent"),
            ("../../x/y@1.2", "x-y-1-2"),
            ("1", "agent"),
            ("true", "agent"),
        ] {
            assert_eq!(detected(&[("AI_AGENT", value)]), [agent(expected, None)]);
        }

        let long = detected(&[("AI_AGENT", &"a".repeat(100))]);
        assert_eq!(long, [agent(&"a".repeat(MAX_NAME_LEN), None)]);
    }

    #[test]
    fn nothing_is_made_up_without_a_usable_value() {
        assert!(detected(&[]).is_empty());
        assert!(detected(&[("CLAUDECODE", " "), ("AI_AGENT", "/")]).is_empty());
        assert_eq!(
            detected(&[("OPENCODE", "1"), ("AI_AGENT", "1")]),
            [agent("opencode", None)]
        );
    }

    #[test]
    fn the_label_joins_every_client() {
        let both = detect(|name| {
            ["CLAUDECODE", "OPENCODE"]
                .contains(&name)
                .then(|| "1".to_string())
        });

        assert_eq!(label(&both).as_deref(), Some("claude-code+opencode"));
        assert_eq!(label(&[]), None);
    }
}
