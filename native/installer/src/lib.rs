//! Unprivileged installation policy, durable recovery, and narrow system adapters.
pub mod engine;
pub mod inspect;
pub mod journal;
pub mod plan;
pub mod runner;
pub mod snapshot;

use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::PathBuf};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommandSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    #[serde(default)]
    pub interactive: bool,
}
impl CommandSpec {
    pub fn new(
        program: impl Into<String>,
        args: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
            ..Self::default()
        }
    }
    pub fn at(mut self, path: &std::path::Path) -> Self {
        self.cwd = Some(path.into());
        self
    }
    pub fn interactive(mut self) -> Self {
        self.interactive = true;
        self
    }
}

#[derive(Clone, Debug, Default)]
pub struct Output {
    pub success: bool,
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}
pub trait Runner {
    fn run(&mut self, command: &CommandSpec) -> Result<Output, String>;
}
pub fn checked(runner: &mut dyn Runner, command: &CommandSpec) -> Result<Output, String> {
    let out = runner.run(command)?;
    if out.success {
        Ok(out)
    } else {
        Err(format!(
            "{} {:?} failed (exit {:?}): {}",
            command.program,
            command.args,
            out.code,
            out.stderr.trim()
        ))
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Standard,
    All,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Request {
    pub mode: Mode,
    pub module: Option<String>,
    pub profile: String,
    pub no_packages: bool,
    pub packages_only: bool,
    pub greeter: bool,
    pub approvals: BTreeSet<String>,
}
impl Default for Request {
    fn default() -> Self {
        Self {
            mode: Mode::Standard,
            module: None,
            profile: "default".into(),
            no_packages: false,
            packages_only: false,
            greeter: true,
            approvals: BTreeSet::new(),
        }
    }
}
