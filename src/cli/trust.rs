use clap::Args;

use crate::{
    error::Result,
    tool::{self, manage, trust},
};

#[derive(Debug, Args)]
pub(super) struct CheckArgs {
    /// Such as npm:prettier, pypi:ruff@0.14.0 or github:owner/repo.
    tool: String,

    /// Also show the publisher, its age, scripts, known problems and what changed since the version allowed here.
    #[arg(short = 'd', long)]
    details: bool,
}

#[derive(Debug, Args)]
pub(super) struct TrustArgs {
    /// A tool such as npm:prettier, or a plan number. Lists what is trusted when left out.
    #[arg(value_name = "TOOL")]
    tools: Vec<String>,

    /// Kept with it, for whoever reads the list later.
    #[arg(long, requires = "tools")]
    reason: Option<String>,

    /// Take trust back, whoever gave it.
    #[arg(long, value_name = "TOOL", conflicts_with = "tools")]
    forget: Option<String>,
}

impl CheckArgs {
    pub(super) fn execute(&self) -> Result<Option<String>> {
        match tool::check(&self.tool, self.details)? {
            0 => Ok(None),
            // the answer is already printed, only the code is left
            code => std::process::exit(code),
        }
    }
}

impl TrustArgs {
    pub(super) fn execute(&self) -> Result<String> {
        match &self.forget {
            Some(tool) => manage::forget(tool),
            None if self.tools.is_empty() => trust::show(),
            None => trust::trust(&self.tools, self.reason.as_deref()),
        }
    }
}
