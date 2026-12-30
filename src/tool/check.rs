//! `nodget check`: one line about a tool before anything runs, and the rest
//! for whoever asks.

use serde_json::{Value, json};

use super::{
    adapter::Options,
    ask,
    flow::Session,
    model::Weight,
    plan::{Action, Judged, Plan, Standing},
    spec::Origin,
    trust::{self, Concern},
};
use crate::{
    contract::{StopCode, answer, json_mode, stop_code},
    display::{shell_quote, terminal_safe},
    error::{NodgetError, Result},
    time,
};

#[derive(Clone, Copy)]
enum Verdict {
    Fine,
    LookFirst,
    Blocked,
    NotChecked,
}

impl Verdict {
    fn key(self) -> &'static str {
        match self {
            Self::Fine => "fine",
            Self::LookFirst => "look_first",
            Self::Blocked => "blocked",
            Self::NotChecked => "not_checked",
        }
    }

    fn words(self) -> &'static str {
        match self {
            Self::Fine => "fine",
            Self::LookFirst => "look first",
            Self::Blocked => "blocked",
            Self::NotChecked => "could not check",
        }
    }

    fn exit_code(self) -> i32 {
        match self {
            Self::Fine => 0,
            Self::LookFirst => StopCode::NeedsApproval.exit_code(),
            Self::Blocked => StopCode::Refused.exit_code(),
            Self::NotChecked => StopCode::SourceUnreachable.exit_code(),
        }
    }
}

struct Checked {
    verdict: Verdict,
    summary: String,
    tool: String,
    version: Option<String>,
    trusted: bool,
    agent_may_trust: bool,
    concerns: Vec<Concern>,
    next: Vec<String>,
}

pub fn check(input: &str, details: bool) -> Result<i32> {
    let session = Session::open()?;
    let mut tool = session.exact_tool(input, Action::Run)?;
    // what is new matters here, not what was approved before
    if tool.requested.is_none() && tool.origin != Origin::Git {
        tool.requested = Some("latest".to_string());
    }
    let options = Options {
        look: true,
        ..Options::default()
    };
    let plan = match session.work_out(Action::Run, &tool, Vec::new(), None, options) {
        Ok(plan) => plan,
        Err(error) => return without_plan(&tool.id(), error),
    };
    let judged = plan.judge(&session.home, &session.rules)?;
    let checked = judge(&session, &plan, &judged);
    let more = details.then(|| {
        let mut document = plan.document(&judged);
        if let Some(fields) = document.as_object_mut() {
            fields.retain(|key, _| {
                !matches!(
                    key.as_str(),
                    "schema" | "plan" | "action" | "args" | "next" | "expires_at"
                )
            });
        }
        (document, ask::facts(&plan, &judged))
    });
    say(&checked, more)
}

/// Too new to pick, or nobody to ask. Any other stop speaks for itself.
fn without_plan(tool: &str, error: NodgetError) -> Result<i32> {
    let (verdict, kind) = match stop_code(&error) {
        Some(StopCode::NeedsApproval) => (Verdict::LookFirst, "new"),
        Some(StopCode::SourceUnreachable) => (Verdict::NotChecked, "unchecked"),
        _ => return Err(error),
    };
    let text = crate::render_error(&error);
    say(
        &Checked {
            verdict,
            summary: text.clone(),
            tool: tool.to_string(),
            version: None,
            trusted: false,
            agent_may_trust: false,
            concerns: vec![Concern {
                kind: kind.to_string(),
                text,
            }],
            next: match error {
                NodgetError::Stop(stop) => stop.next,
                _ => Vec::new(),
            },
        },
        None,
    )
}

fn judge(session: &Session, plan: &Plan, judged: &Judged) -> Checked {
    let pinned = plan.pinned();
    let library = plan.resolved.contents.commands.is_empty();
    let then = |verb: &str| {
        // a library joins a project, and its install scripts stay off there
        let verb = if library { "add" } else { verb };
        vec![format!("nodget {verb} {}", shell_quote(&pinned))]
    };
    let scripts = trust::with_scripts(plan, judged, &session.rules);
    let mut concerns = judged.concerns.clone();
    let (verdict, about, next) = match judged.standing {
        Standing::Allowed => (Verdict::Fine, judged.reasons.join(". "), then("run")),
        Standing::NeedsApproval if concerns.is_empty() => {
            (Verdict::Fine, nothing_unusual(plan), then("trust"))
        }
        Standing::NeedsApproval => {
            let unasked = concerns.iter().all(|concern| concern.kind == "unchecked");
            let verdict = if unasked {
                Verdict::NotChecked
            } else {
                Verdict::LookFirst
            };
            (verdict, joined(&concerns), then("trust"))
        }
        Standing::Refused => {
            let kind = if scripts.is_some() {
                "script"
            } else {
                "refused"
            };
            concerns = judged
                .reasons
                .iter()
                .map(|text| Concern {
                    kind: kind.to_string(),
                    text: text.clone(),
                })
                .collect();
            let verdict = if scripts.is_some() {
                Verdict::LookFirst
            } else {
                Verdict::Blocked
            };
            (
                verdict,
                judged.reasons.join(". "),
                match scripts {
                    Some(_) if library => then("add"),
                    scripts => scripts.into_iter().collect(),
                },
            )
        }
    };
    Checked {
        verdict,
        summary: format!("{pinned}, {about}"),
        tool: plan.resolved.contents.tool.clone(),
        version: Some(plan.resolved.contents.version.clone()),
        trusted: judged.standing == Standing::Allowed,
        agent_may_trust: judged.agent_may_trust() && !library,
        concerns,
        next,
    }
}

fn joined(concerns: &[Concern]) -> String {
    let texts: Vec<_> = concerns.iter().map(|one| one.text.as_str()).collect();
    texts.join(". ")
}

fn nothing_unusual(plan: &Plan) -> String {
    let facts = &plan.resolved.facts;
    let now = time::unix_now();
    let mut text = format!("by {}", facts.who());
    if let Some(at) = facts.published_at {
        let age = time::plain_span(now.saturating_sub(at));
        text.push_str(&format!(", this version {age} ago"));
    }
    let known = facts
        .notices
        .iter()
        .filter(|notice| notice.weight >= Weight::Warn)
        .map(|notice| notice.text.as_str())
        .collect::<Vec<_>>()
        .join(". ");
    if known.is_empty() {
        text.push_str(". Nothing unusual");
    } else {
        text.push_str(&format!(". Worth knowing: {known}"));
    }
    text
}

fn say(checked: &Checked, details: Option<(Value, String)>) -> Result<i32> {
    let (facts, card) = details.unzip();
    let document = json!({
        "schema": "nodget.check/1",
        "verdict": checked.verdict.key(),
        "summary": checked.summary,
        "tool": checked.tool,
        "version": checked.version,
        "trusted": checked.trusted,
        "agent_may_trust": checked.agent_may_trust,
        "concerns": checked.concerns,
        "next": checked.next,
        "details": facts,
    });
    let text = answer(&document, || {
        let mut lines = vec![format!(
            "{}: {}",
            checked.verdict.words(),
            terminal_safe(&checked.summary)
        )];
        lines.extend(card);
        lines.join("\n")
    })?;
    crate::display::write_stdout(&format!("{text}\n"))?;
    if !json_mode() {
        // apart from the answer, which stays one line
        for next in &checked.next {
            let refused = !checked.agent_may_trust && next.starts_with("nodget trust");
            let label = if refused && !ask::at_terminal() {
                "Next, for a person"
            } else {
                "Next"
            };
            eprintln!("{label}: {}", terminal_safe(next));
        }
    }
    Ok(checked.verdict.exit_code())
}
