//! What may run again without a question, who said so and where it counts. All
//! of it is in one file, so a person can read it and take any of it back.

use std::{
    collections::BTreeSet,
    env, fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    contract::{Stop, StopCode, answer, json_mode},
    display::terminal_safe,
    error::{NodgetError, Result},
    prompt, time,
};

use super::{
    adapter::Options,
    ask,
    decisions::{self, Decision, Scope, Via},
    flow::Session,
    home::{self, Home},
    model::{Resolved, Weight},
    plan::{Action, Judged, Plan, Standing, tool_of},
    rules::{self, Rules},
    spec::Origin,
};

const HEADER: &str = "\
# What Nodget runs again without asking, together with its routine updates.
# Delete an entry to be asked again. An entry with a `project` counts only there.

";
/// Names made up by a model get registered by strangers, and those are young.
const SETTLED: u64 = 90 * 24 * 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Giver {
    Person,
    Agent,
    /// `--yes`, where a person's rules let that count
    Flag,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub tool: String,
    /// the first version it was given for, and who had published that
    pub version: String,
    pub publisher: String,
    pub given_by: Giver,
    pub name: String,
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TrustFile {
    #[serde(default, rename = "trust", skip_serializing_if = "Vec::is_empty")]
    entries: Vec<Entry>,
}

impl Entry {
    pub fn sentence(&self) -> String {
        let who = match self.given_by {
            Giver::Person => "you",
            Giver::Agent => self.name.as_str(),
            Giver::Flag => "--yes",
        };
        let day = time::parse_rfc3339(&self.at).map_or_else(|| self.at.clone(), time::plain_date);
        let place = if self.project.is_some() {
            " in this project"
        } else {
            ""
        };
        format!("{who} trusted it{place} on {day}")
    }
}

/// Beside your rules, so both can be made read-only together.
pub fn path() -> Result<PathBuf> {
    Ok(rules::user_path()?.with_file_name("trust.toml"))
}

pub fn entries() -> Result<Vec<Entry>> {
    let path = path()?;
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(home::io(&path, "reading what is trusted in")(error)),
    };
    toml::from_str::<TrustFile>(&text)
        .map(|file| file.entries)
        .map_err(|error| {
            Stop::new(
                StopCode::Refused,
                format!(
                    "{} could not be read, so nothing in it counts: {}",
                    path.display(),
                    error.message()
                ),
            )
            .into()
        })
}

/// Change the file while no other Nodget does.
fn edit(home: &Home, change: impl FnOnce(&mut Vec<Entry>)) -> Result<()> {
    let _lock = home.lock("trust-file")?;
    let mut file = TrustFile {
        entries: entries()?,
    };
    change(&mut file.entries);
    let body = toml::to_string_pretty(&file).map_err(|error| {
        NodgetError::Message(format!("could not write what is trusted: {error}"))
    })?;
    home::write_atomic(&path()?, format!("{HEADER}{body}").as_bytes(), false)
}

/// The repository you are in, or this very folder when there is none.
pub fn project_here() -> Result<PathBuf> {
    let here = env::current_dir()
        .and_then(|folder| folder.canonicalize())
        .map_err(home::io(Path::new("."), "finding"))?;
    Ok(here
        .ancestors()
        .find(|folder| folder.join(".git").exists())
        .unwrap_or(&here)
        .to_path_buf())
}

/// The entry that lets a saved yes count here. One given before the entry was
/// made belongs to trust that somebody took back.
pub fn behind<'a>(entries: &'a [Entry], decision: &Decision, here: &Path) -> Option<&'a Entry> {
    entries
        .iter()
        .filter(|entry| {
            entry.tool == decision.tool
                && entry
                    .project
                    .as_deref()
                    .is_none_or(|project| project == here)
                && time::parse_rfc3339(&entry.at).is_some_and(|at| decision.at >= at)
        })
        .min_by_key(|entry| entry.project.is_some())
}

/// Save a yes, and put it in the file when it reaches past these exact files.
pub fn record(
    home: &Home,
    plan: &Plan,
    scope: Scope,
    via: Via,
    reason: Option<String>,
) -> Result<()> {
    let mut decision = Decision::new(plan, scope, via);
    if via == Via::Agent {
        decision.who = ask::agent().unwrap_or("an agent").to_string();
    }
    decisions::record(home, &decision)?;
    if scope == Scope::Exact {
        return Ok(());
    }
    let entry = Entry {
        tool: decision.tool.clone(),
        version: decision.version.clone(),
        publisher: plan.resolved.facts.publisher_name(),
        given_by: match via {
            Via::Agent => Giver::Agent,
            Via::Flag => Giver::Flag,
            Via::Terminal | Via::Page | Via::SafeUpdate => Giver::Person,
        },
        name: decision.who.clone(),
        at: time::rfc3339(decision.at),
        project: (via == Via::Agent).then(project_here).transpose()?,
        reason,
    };
    edit(home, |entries| {
        entries.retain(|old| {
            old.tool != entry.tool || (entry.project.is_some() && old.project != entry.project)
        });
        entries.push(entry);
    })
}

/// True when there was something to take back.
pub fn forget(home: &Home, tool: &str) -> Result<bool> {
    if !entries()?.iter().any(|entry| entry.tool == tool) {
        return Ok(false);
    }
    edit(home, |entries| entries.retain(|entry| entry.tool != tool))?;
    Ok(true)
}

/// Something a person should look at before this runs.
#[derive(Debug, Clone, Serialize)]
pub struct Concern {
    pub kind: String,
    pub text: String,
}

/// Why this is not for an agent to decide, or nothing when it is. A page an
/// agent has read can talk it into any name, and these are the facts such a
/// page cannot change.
pub fn concerns(plan: &Plan, rules: &Rules) -> Result<Vec<Concern>> {
    let Resolved {
        contents, facts, ..
    } = &plan.resolved;
    let tool = tool_of(&plan.resolved)?;
    let mut found = Vec::new();
    let mut add = |kind: &str, text: String| {
        found.push(Concern {
            kind: kind.to_string(),
            text,
        });
    };
    for notice in &facts.notices {
        // retired is worth knowing and no danger, so it does not stop anyone
        let stops = notice.weight >= Weight::Ask && notice.kind != "retired";
        if stops || matches!(notice.kind.as_str(), "lookalike" | "unchecked") {
            add(&notice.kind, notice.text.clone());
        }
    }
    for change in plan.changes.iter().filter(|change| change.risky) {
        add("changed", change.text.clone());
    }
    // a registry of your own was a person's choice already
    let public = tool.origin != Origin::Nodget && rules.bound_source(&tool)?.is_none();
    match facts.publisher.first_release {
        _ if !public => {}
        None => add(
            "age",
            "its source does not say how long it has existed".to_string(),
        ),
        Some(first) => {
            let age = time::unix_now().saturating_sub(first);
            if age < SETTLED {
                add(
                    "young",
                    format!("it has existed for only {}", time::plain_span(age)),
                );
            }
        }
    }
    if contents.builds && tool.origin == Origin::Pypi {
        add("builds", "it runs code while it is being built".to_string());
    }
    if plan.action == Action::Install {
        add(
            "install",
            "an installed command is for the whole computer, not one project".to_string(),
        );
    }
    if rules.names(&contents.tool) {
        add(
            "rule",
            "a rule about it wants a person to decide".to_string(),
        );
    }
    if !rules.agents_may_trust() {
        add("rule", "your rules leave trust to people".to_string());
    }
    Ok(found)
}

/// Someone here says this is trustworthy. A person's word counts everywhere
/// and an agent's in this project, for what holds no surprise.
pub fn give(session: &Session, plan: &Plan, reason: Option<String>) -> Result<String> {
    let judged = plan.judge(&session.home, &session.rules)?;
    let person = ask::at_terminal();
    match judged.standing {
        Standing::Refused => return Err(session.refusal(plan, &judged)),
        Standing::Allowed if !(person && judged.project_only) => {
            return Ok(judged.reasons.join(". "));
        }
        Standing::Allowed | Standing::NeedsApproval => {}
    }
    let via = if person {
        eprintln!("{}\n{}.", ask::card(plan, &judged), ask::ROUTINE);
        prompt::confirm(
            "Trust it everywhere, with routine updates?",
            Stop::new(StopCode::NeedsApproval, "nobody answered"),
        )?;
        Via::Terminal
    } else if judged.concerns.is_empty() {
        Via::Agent
    } else {
        return Err(ask::needs_approval(plan, &judged, false));
    };
    record(&session.home, plan, Scope::SafeUpdates, via, reason)?;
    Ok(plan
        .judge(&session.home, &Rules::load()?)?
        .reasons
        .join(". "))
}

/// `nodget trust`, for plans and for tools by name.
pub fn trust(targets: &[String], reason: Option<&str>) -> Result<String> {
    let session = Session::open()?;
    let mut given = Vec::new();
    for target in targets {
        let (plan, next) = if target.starts_with("p_") {
            let plan = Plan::load(&session.home, target)?;
            (plan, format!("nodget apply {target}"))
        } else {
            let tool = session.exact_tool(target, Action::Run)?;
            // which of its commands is meant can wait until one is started
            let options = Options {
                look: true,
                ..Options::default()
            };
            let plan = session.work_out(Action::Run, &tool, Vec::new(), None, options)?;
            if plan.resolved.contents.commands.is_empty() {
                return Err(Stop::new(
                    StopCode::NotFound,
                    format!("{tool} is a library. It has no command to run"),
                )
                .next(format!("nodget add {tool}"))
                .into());
            }
            let next = format!("nodget run {}", crate::display::shell_quote(&tool.id()));
            // kept, so a stop can name a plan for a person to approve
            plan.save(&session.home)?;
            (plan, next)
        };
        let because = give(&session, &plan, reason.map(super::one_line))?;
        given.push((plan.pinned(), because, next));
    }
    let rows: Vec<_> = given
        .iter()
        .map(|(tool, because, next)| json!({"tool": tool, "because": because, "next": [next]}))
        .collect();
    answer(
        &json!({"schema": "nodget.trusted/1", "path": path()?, "trusted": rows}),
        || {
            let lines = given.iter().map(|(tool, because, next)| {
                format!("Trusted {}: {because}\nNext: {next}", terminal_safe(tool))
            });
            lines.collect::<Vec<_>>().join("\n")
        },
    )
}

/// Everything that is trusted, and by whom.
pub fn show() -> Result<String> {
    let home = Home::open()?;
    let entries = entries()?;
    // Nodget 0.5.0 kept these with the approvals
    let mut earlier: Vec<_> = decisions::all(&home)?
        .into_iter()
        .filter(Decision::is_earlier_trust)
        .collect();
    let mut listed = BTreeSet::new();
    earlier.retain(|decision| listed.insert(decision.tool.clone()));
    let path = path()?;
    let document = json!({
        "schema": "nodget.trust/1",
        "path": path,
        "trusted": entries,
        "from_0_5_0": earlier.iter().map(|one| json!({"tool": one.tool, "version": one.version})).collect::<Vec<_>>(),
    });
    if json_mode() {
        return answer(&document, String::new);
    }
    let mut lines = vec![format!("Trusted in {}", path.display())];
    if entries.is_empty() && earlier.is_empty() {
        lines.push("  nothing yet".to_string());
    }
    for entry in &entries {
        let who = match entry.given_by {
            Giver::Person => "a person".to_string(),
            Giver::Agent => format!("{}, an agent", entry.name),
            Giver::Flag => "--yes".to_string(),
        };
        let place = entry
            .project
            .as_ref()
            .map_or("everywhere".to_string(), |project| {
                format!("only in {}", project.display())
            });
        lines.push(format!(
            "  {} since {}, from {}. Trusted by {who}, {place}",
            terminal_safe(&entry.tool),
            ask::short_version(&entry.version),
            terminal_safe(&entry.publisher)
        ));
        if let Some(reason) = &entry.reason {
            lines.push(format!("    {}", terminal_safe(reason)));
        }
    }
    for decision in &earlier {
        lines.push(format!(
            "  {} since {}, by a person, everywhere, before this file existed",
            terminal_safe(&decision.tool),
            ask::short_version(&decision.version)
        ));
    }
    if let Some(tool) = entries
        .first()
        .map(|entry| &entry.tool)
        .or(earlier.first().map(|decision| &decision.tool))
    {
        lines.push(format!("Take one back: nodget trust --forget {tool}"));
    }
    Ok(lines.join("\n"))
}

/// Whether a plan was refused only because it leaves its install script out.
pub fn with_scripts(plan: &Plan, judged: &Judged, rules: &Rules) -> Option<String> {
    let mut refusals = plan
        .resolved
        .facts
        .notices
        .iter()
        .filter(|notice| notice.weight == Weight::Refuse)
        .peekable();
    let only_that = judged.standing == Standing::Refused
        && !plan.resolved.contents.scripts
        && refusals.peek().is_some()
        && refusals.all(|notice| notice.kind == "script")
        && tool_of(&plan.resolved).is_ok_and(|tool| rules.forbid(&tool).is_ok());
    only_that.then(|| {
        let mut with = plan.clone();
        with.resolved.contents.scripts = true;
        // the version whose script was seen, not one that comes out in between
        with.requested = with.requested.filter(|requested| requested != "latest");
        with.make_again()
    })
}
