use std::{fs, path::Path};

use serde::{Deserialize, Serialize};

use crate::{error::Result, time};

use super::{
    changes::changes,
    home::{self, Home},
    model::{Resolved, Weight},
    plan::Plan,
    rules::Rules,
    spec::ToolRef,
    trust,
};

const SCHEMA: &str = "nodget.decision/2";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Scope {
    /// these exact files
    Exact,
    /// later versions too, while nothing risky changes
    SafeUpdates,
}

/// How the yes was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Via {
    Terminal,
    Page,
    Flag,
    /// an agent, for one project
    Agent,
    /// an earlier "and safe updates" that still held
    SafeUpdate,
}

/// One yes, and exactly what it was for.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Decision {
    pub schema: String,
    pub tool_id: String,
    pub tool: String,
    pub version: String,
    pub scope: Scope,
    pub via: Via,
    pub who: String,
    pub at: u64,
    /// the name it was installed under, when one was picked
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub resolved: Resolved,
}

impl Decision {
    pub fn new(plan: &Plan, scope: Scope, via: Via) -> Self {
        let resolved = &plan.resolved;
        Self {
            schema: SCHEMA.to_string(),
            tool_id: resolved.contents.id(),
            tool: resolved.contents.tool.clone(),
            version: resolved.contents.version.clone(),
            scope,
            via,
            who: std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .unwrap_or_else(|_| "unknown".to_string()),
            at: time::unix_now(),
            name: plan.name.clone(),
            resolved: resolved.clone(),
        }
    }

    /// Trust from 0.5.0, which had no file to be listed in and still counts.
    pub fn is_earlier_trust(&self) -> bool {
        self.scope == Scope::SafeUpdates && self.schema != SCHEMA
    }

    pub fn sentence(&self) -> String {
        format!("you approved it on {}", time::plain_date(self.at))
    }
}

fn file_name(tool: &str, tool_id: &str) -> String {
    format!("{}{tool_id}.json", prefix(tool))
}

/// Lets one tool be looked up without reading every approval.
fn prefix(tool: &str) -> String {
    format!("{}~", crate::cache::sanitize_key(tool))
}

pub fn record(home: &Home, decision: &Decision) -> Result<()> {
    let name = file_name(&decision.tool, &decision.tool_id);
    home::write_json(&home.decisions_dir().join(name), decision)
}

pub fn all(home: &Home) -> Result<Vec<Decision>> {
    read(home, "")
}

fn of(home: &Home, tool: &str) -> Result<Vec<Decision>> {
    let mut found = read(home, &prefix(tool))?;
    found.retain(|decision| decision.tool == tool);
    Ok(found)
}

/// Newest first.
fn read(home: &Home, start: &str) -> Result<Vec<Decision>> {
    let dir = home.decisions_dir();
    let mut found = Vec::new();
    for entry in fs::read_dir(&dir)
        .map_err(home::io(&dir, "reading"))?
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(start) || !name.ends_with(".json") {
            continue;
        }
        match home::read_json::<Decision>(&entry.path(), "approval") {
            // the name on disk has to be the hash of what is inside, so an
            // edited approval approves nothing
            Ok(Some(decision))
                if decision.resolved.contents.id() == decision.tool_id
                    && name == file_name(&decision.tool, &decision.tool_id) =>
            {
                found.push(decision);
            }
            Ok(_) => eprintln!("note: ignoring approval {name}, it does not match its contents"),
            Err(error) => eprintln!("note: {}", crate::render_error(&error)),
        }
    }
    found.sort_by_key(|decision| std::cmp::Reverse(decision.at));
    Ok(found)
}

/// The newest approved release, which a plain `nodget run` uses again. By
/// release date, so trying an old version once does not move you back to it.
pub fn latest_for(home: &Home, tool: &str) -> Result<Option<Decision>> {
    Ok(of(home, tool)?
        .into_iter()
        .max_by_key(|decision| (decision.resolved.facts.published_at, decision.at)))
}

/// The newest yes for this tool, and for the version when one was named.
pub fn latest_matching(home: &Home, tool: &ToolRef) -> Result<Option<Decision>> {
    let id = tool.id();
    if tool.requested.is_none() {
        return latest_for(home, &id);
    }
    let wanted = tool
        .requested
        .as_deref()
        .map(|requested| requested.trim_start_matches('#'));
    Ok(of(home, &id)?
        .into_iter()
        .find(|decision| wanted.is_none_or(|wanted| wanted == decision.version)))
}

/// Routine means newer. An old release can have the hole a later one closed.
fn is_newer(new: &Resolved, old: &Resolved) -> bool {
    let number = |resolved: &Resolved| {
        semver::Version::parse(resolved.contents.version.trim_start_matches('v')).ok()
    };
    if let (Some(new), Some(old)) = (number(new), number(old)) {
        return new >= old;
    }
    new.facts
        .published_at
        .zip(old.facts.published_at)
        .is_some_and(|(new, old)| new >= old)
}

/// The yes that lets a tool run.
pub struct Cover {
    pub decision: Decision,
    pub sentence: String,
    /// an agent gave it, so it is worth nothing outside this project
    pub project_only: bool,
}

impl Cover {
    /// Nothing when the trust behind it was taken back or belongs elsewhere.
    fn of(decision: Decision, trusted: &[trust::Entry], here: &Path) -> Option<Self> {
        let entry = trust::behind(trusted, &decision, here);
        if entry.is_none() && decision.scope == Scope::SafeUpdates && !decision.is_earlier_trust() {
            return None;
        }
        // a yes to exact files stands on its own
        let entry = entry.filter(|_| decision.scope == Scope::SafeUpdates);
        Some(Self {
            sentence: entry.map_or_else(|| decision.sentence(), trust::Entry::sentence),
            project_only: entry.is_some_and(|entry| entry.project.is_some()),
            decision,
        })
    }
}

/// A yes that covers this exact tool, or a "safe updates" yes that still
/// holds for it.
pub fn covering(
    home: &Home,
    rules: &Rules,
    resolved: &Resolved,
    routine: bool,
) -> Result<Option<Cover>> {
    let id = resolved.contents.id();
    let mut trusted = trust::entries()?;
    if !rules.agents_may_trust() {
        trusted.retain(|entry| entry.given_by != trust::Giver::Agent);
    }
    let here = trust::project_here()?;
    let known: Vec<_> = of(home, &resolved.contents.tool)?
        .into_iter()
        .filter_map(|decision| Cover::of(decision, &trusted, &here))
        .collect();
    if let Some(exact) = known.iter().position(|cover| cover.decision.tool_id == id) {
        return Ok(known.into_iter().nth(exact));
    }
    let Some(cover) = known
        .into_iter()
        .find(|cover| routine && cover.decision.scope == Scope::SafeUpdates)
    else {
        return Ok(None);
    };
    let standing = &cover.decision;
    let risky = changes(&standing.resolved, resolved)
        .iter()
        .any(|change| change.risky);
    let same_reach = standing.resolved.contents.scripts == resolved.contents.scripts
        && standing
            .resolved
            .contents
            .commands
            .contains(&resolved.command);
    let whose_scripts = |of: &Resolved| -> Vec<String> {
        let scripts = of.facts.notices.iter().filter(|one| one.kind == "script");
        scripts.map(|one| one.text.clone()).collect()
    };
    let same_scripts = whose_scripts(&standing.resolved) == whose_scripts(resolved);
    // install scripts are compared by themselves, the rest is about this release
    let unusual = resolved
        .facts
        .notices
        .iter()
        .any(|notice| notice.weight >= Weight::Ask && notice.kind != "script");
    if risky || unusual || !same_reach || !same_scripts || !is_newer(resolved, &standing.resolved) {
        return Ok(None);
    }
    let sentence = format!(
        "a safe update to {}, which {}",
        standing.version, cover.sentence
    );
    Ok(Some(Cover { sentence, ..cover }))
}

pub fn forget(home: &Home, tool: &str) -> Result<usize> {
    let mut removed = 0;
    for decision in all(home)?
        .into_iter()
        .filter(|decision| decision.tool == tool || decision.tool_id == tool)
    {
        let path = home
            .decisions_dir()
            .join(file_name(&decision.tool, &decision.tool_id));
        fs::remove_file(&path).map_err(home::io(&path, "removing"))?;
        removed += 1;
    }
    Ok(removed)
}
