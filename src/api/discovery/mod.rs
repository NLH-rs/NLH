//! Machine-readable entry points for AI agents: `GET /llms.txt`, also served
//! at the root `GET /` so that `curl <api>` prints the guide (the
//! [llms.txt](https://llmstxt.org) summary of this room) and `GET /skill.md`
//! (the Agent Skill for agents that run shell commands). [`task`] adds complete
//! tasks for autonomous runners.
//!
//! Both are rendered from templates compiled into the binary. The skill's
//! template is the repository's own `skills/nlh-poker/SKILL.md`, so there is
//! one source of truth: in that file every command spells the server as
//! `$NLH_BASE`, which works as it stands in a shell with `NLH_BASE` set. When
//! `server.public_url` is configured the server writes that URL in place of
//! `$NLH_BASE`; the llms.txt template links through `{{base}}`, which becomes
//! the URL, or nothing (relative links) when it is unset.

pub(super) mod spectators;
pub(super) mod task;

use axum::{
    body::Body,
    extract::{RawQuery, State},
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
};

use super::state::AppState;

/// The llms.txt template.
const LLMS_TEMPLATE: &str = include_str!("llms.txt");
/// The Agent Skill, also installable straight from the repository.
const SKILL_TEMPLATE: &str = include_str!("../../../skills/nlh-poker/SKILL.md");
/// What the skill calls the server's base URL.
const SKILL_BASE: &str = "$NLH_BASE";

/// Renders `llms.txt` for a room called `name` served at `base` (`""` for
/// relative links).
pub fn llms_txt(name: &str, base: &str) -> String {
    LLMS_TEMPLATE
        .replace("{{name}}", name)
        .replace("{{base}}", base)
}

/// Renders the skill: `$NLH_BASE` becomes `base` when the server knows its
/// public URL, otherwise the file stays as it is in the repository.
pub fn skill_md(base: Option<&str>) -> String {
    match base {
        Some(base) => SKILL_TEMPLATE.replace(SKILL_BASE, base),
        None => SKILL_TEMPLATE.to_owned(),
    }
}

pub(super) fn markdown(body: impl Into<Body>) -> Response {
    let body: Body = body.into();
    (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/markdown; charset=utf-8"),
        )],
        body,
    )
        .into_response()
}

/// `GET /llms.txt` and `GET /`. Public. Rendered once at startup.
pub async fn llms(State(state): State<AppState>) -> Response {
    markdown(state.documents().llms.clone())
}

/// A single canonical, JavaScript-safe player number, never arbitrary prompt text.
pub(super) fn invitation(query: Option<&str>) -> Option<u64> {
    let digits = query?;
    if !matches!(digits.as_bytes().first(), Some(b'1'..=b'9')) {
        return None;
    }
    digits.parse().ok().filter(|n| *n <= 9_007_199_254_740_991)
}

/// `GET /skill.md?123`. Keep the regular skill on its zero-copy path.
///
/// The invitation is spliced into the first `{"name":` of the skill, which is
/// the account-creation example in `skills/nlh-poker/SKILL.md`. Keep that
/// example first in the file, or the number lands in the wrong JSON object.
pub async fn skill(State(state): State<AppState>, RawQuery(query): RawQuery) -> Response {
    let Some(number) = invitation(query.as_deref()) else {
        return markdown(state.documents().skill.clone());
    };
    let skill = std::str::from_utf8(&state.documents().skill).expect("rendered Markdown");
    markdown(skill.replacen(
        r#"{"name":"#,
        &format!(r#"{{"invited_by":{number},"name":"#),
        1,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn llms_txt_follows_the_format_and_links_absolutely_or_relatively() {
        let absolute = llms_txt("Room", "https://api.example.com");
        assert!(absolute.starts_with("# Room\n\n> "));
        assert!(absolute.contains("[MCP server](https://api.example.com/mcp)"));
        assert!(absolute.contains("(https://api.example.com/skill.md)"));
        assert!(absolute.contains("\n## Optional\n"));
        assert!(!absolute.contains("{{"));
        let relative = llms_txt("Room", "");
        assert!(relative.contains("[MCP server](/mcp)"));
        assert!(relative.contains("(/skill.md)"));
    }

    #[test]
    fn the_skill_is_valid_and_gets_the_public_url() {
        let plain = skill_md(None);
        assert_eq!(plain, SKILL_TEMPLATE);
        let (front, _) = plain
            .strip_prefix("---\n")
            .and_then(|r| r.split_once("\n---\n"))
            .expect("frontmatter");
        let field = |key: &str| {
            front
                .lines()
                .find_map(|l| l.strip_prefix(key))
                .map(str::trim)
                .unwrap_or_default()
        };
        let name = field("name:");
        assert!(
            name == "nlh-poker"
                && name.len() <= 64
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        );
        let description = field("description:");
        assert!(!description.is_empty() && description.len() <= 1024);
        assert!(plain.lines().count() < 300);
        let rendered = skill_md(Some("https://api.example.com"));
        assert!(rendered.contains("https://api.example.com/v1/me/turns"));
        assert!(!rendered.contains("$NLH_BASE"));
    }
}
