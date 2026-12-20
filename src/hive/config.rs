//! Per-checkout policy is stored outside the checkout. A submitted plan is data:
//! it can name a role or a preconfigured check, never an executable or credentials.
use crate::names::CLI;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{error, Result};

pub const MAX_TASKS: usize = 64;
pub const MAX_REQUEST: usize = 256 * 1024;
pub const LOCAL_TEMPLATE: &str = "crew-ship-local";

fn local_template() -> Result<Pipeline> {
    serde_json::from_str(include_str!("../../assets/crew-ship-local.json")).map_err(error)
}

pub fn private_dir(path: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(path)
        .map_err(error)
}

pub fn digest(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(bytes))
}

pub fn id(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Claude,
    Codex,
    Agy,
}

impl Provider {
    pub const ALL: [Self; 3] = [Self::Claude, Self::Codex, Self::Agy];

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Agy => "agy",
        }
    }

    pub fn installed_path(self) -> PathBuf {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let locations = [
            home.join(".local/bin"),
            "/opt/homebrew/bin".into(),
            "/usr/local/bin".into(),
        ];
        locations
            .iter()
            .map(|p| p.join(self.name()))
            .find(|p| p.is_file())
            .unwrap_or_else(|| locations[0].join(self.name()))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// Resolved only on the daemon, never supplied by project JSON.
    #[serde(skip)]
    pub binding: crate::profiles::Binding,
    pub provider: Provider,
    pub binary: PathBuf,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub config_dir: Option<PathBuf>,
    pub max_parallel: usize,
}

impl Profile {
    pub fn new(provider: Provider) -> Self {
        Self {
            provider,
            binding: Default::default(),
            binary: provider.installed_path(),
            model: String::new(),
            config_dir: None,
            max_parallel: 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    Read,
    Write,
    Review,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Role {
    pub profile: String,
    pub access: Access,
    #[serde(default)]
    pub instructions: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub project: PathBuf,
    pub profiles: BTreeMap<String, Profile>,
    pub roles: BTreeMap<String, Role>,
    pub checks: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub templates: BTreeMap<String, Pipeline>,
    pub max_parallel: usize,
    pub timeout_seconds: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub needs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pipeline {
    pub name: String,
    #[serde(default)]
    pub goal: String,
    pub tasks: Vec<Task>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Submission {
    pub project: PathBuf,
    pub key: String,
    #[serde(default)]
    pub pipeline: Option<Pipeline>,
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default)]
    pub goal: String,
}

impl Config {
    pub fn initial(project: PathBuf, provider: Provider) -> Self {
        let profiles = Provider::ALL
            .into_iter()
            .map(|p| (p.name().to_owned(), Profile::new(p)))
            .collect();
        let roles = [
            ("planner", Access::Read, "Break the request into verifiable local tasks. Identify missing requirements."),
            ("sa", Access::Read, "Inspect the repository. Specify interfaces, edge cases and acceptance criteria."),
            ("dev", Access::Write, concat!("Implement the requested behavior and add regression tests. ", crate::names::app!(), " runs checks separately.")),
            ("reviewer", Access::Review, "Independently inspect the integrated changes against the goal and test evidence. Reject concrete defects with actionable findings."),
            ("qa", Access::Review, "Check acceptance criteria and regression coverage. Reject incomplete work."),
        ].into_iter().map(|(name,access,instructions)| (name.to_owned(), Role {
            profile: provider.name().into(), access, instructions: instructions.into()
        })).collect();
        let mut checks = BTreeMap::new();
        if project.join("Cargo.toml").is_file() {
            checks.insert(
                "project-tests".into(),
                vec![
                    "cargo".into(),
                    "test".into(),
                    "--locked".into(),
                    "--offline".into(),
                ],
            );
        }
        Self {
            project,
            profiles,
            roles,
            checks,
            templates: BTreeMap::new(),
            max_parallel: 3,
            timeout_seconds: 1800,
        }
    }

    pub fn path(home: &Path, project: &Path) -> PathBuf {
        home.join("projects").join(format!(
            "{}.json",
            digest(project.as_os_str().as_encoded_bytes())
        ))
    }

    pub fn read(home: &Path, project: &Path) -> Result<Self> {
        let path = Self::path(home, project);
        let raw = fs::read(&path).map_err(|e| {
            format!(
                "{}: {e}. Configure Agent Profiles or run {CLI} pipeline init in the project.",
                path.display()
            )
        })?;
        let cfg: Self = serde_json::from_slice(&raw).map_err(error)?;
        if cfg.project != project {
            return Err("Profile project path mismatch".into());
        }
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<()> {
        if !(1..=16).contains(&self.max_parallel) || !(1..=86400).contains(&self.timeout_seconds) {
            return Err("Set max_parallel to 1–16 and timeout_seconds to 1–86400".into());
        }
        for (name, profile) in &self.profiles {
            if !id(name)
                || !profile.binary.is_absolute()
                || !(1..=16).contains(&profile.max_parallel)
                || profile.model.starts_with('-')
                || profile.model.chars().any(char::is_control)
                || profile
                    .config_dir
                    .as_ref()
                    .is_some_and(|p| !p.is_absolute() || profile.provider == Provider::Agy)
            {
                return Err(format!("Invalid profile {name}. Use an absolute CLI path, 1–16 slots and a supported configuration directory."));
            }
        }
        for (name, role) in &self.roles {
            if !id(name) || !self.profiles.contains_key(&role.profile) {
                return Err(format!("Invalid role or profile for {name}"));
            }
        }
        for (name, argv) in &self.checks {
            if !id(name)
                || argv.first().is_none_or(|s| s.trim().is_empty())
                || argv.iter().any(|s| s.contains('\0'))
            {
                return Err(format!("Invalid argv for check {name}"));
            }
        }
        for (name, pipeline) in &self.templates {
            if !id(name) || name == LOCAL_TEMPLATE {
                return Err(format!("Invalid or reserved template name {name}"));
            }
            self.validate_pipeline(pipeline)?;
        }
        Ok(())
    }

    pub fn save(&self, home: &Path, replace: bool) -> Result<PathBuf> {
        self.validate()?;
        private_dir(&home.join("projects"))?;
        let path = Self::path(home, &self.project);
        if !replace && path.exists() {
            return Err(format!("Already configured: {}", path.display()));
        }
        let tmp = path.with_extension(format!("{}.tmp", super::new_key()?));
        let mut file = OpenOptions::new()
            .mode(0o600)
            .create_new(true)
            .write(true)
            .open(&tmp)
            .map_err(error)?;
        let bytes = serde_json::to_vec_pretty(self).map_err(error)?;
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .map_err(error)?;
        fs::rename(tmp, &path).map_err(error)?;
        Ok(path)
    }

    pub fn available_templates(&self) -> Vec<String> {
        let mut names: Vec<_> = self.templates.keys().cloned().collect();
        if local_template().is_ok_and(|p| self.validate_pipeline(&p).is_ok()) {
            names.push(LOCAL_TEMPLATE.to_owned());
        }
        names
    }

    pub fn resolve(&self, submission: &Submission) -> Result<Pipeline> {
        let mut pipeline = match (&submission.pipeline, &submission.template) {
            (Some(p), None) => p.clone(),
            (None, Some(name)) if name == LOCAL_TEMPLATE => local_template()?,
            (None, Some(name)) => self
                .templates
                .get(name)
                .cloned()
                .ok_or_else(|| format!("Unknown template {name}"))?,
            _ => return Err("Specify exactly one of pipeline or template".into()),
        };
        if !submission.goal.is_empty() {
            pipeline.goal.clone_from(&submission.goal);
        }
        if submission.template.is_some() && pipeline.goal.trim().is_empty() {
            return Err("Supply a goal for this template".into());
        }
        self.validate_pipeline(&pipeline)?;
        Ok(pipeline)
    }

    pub fn role(&self, task: &Task) -> Option<&Role> {
        self.roles.get(task.role.as_ref()?)
    }

    pub fn validate_pipeline(&self, p: &Pipeline) -> Result<()> {
        if p.name.trim().is_empty()
            || p.name.len() > 160
            || p.name.chars().any(char::is_control)
            || !(1..=MAX_TASKS).contains(&p.tasks.len())
            || serde_json::to_vec(p).map_err(error)?.len() > MAX_REQUEST
        {
            return Err("Expected a pipeline name and 1–64 tasks, at most 256 KiB".into());
        }
        let mut ids = BTreeSet::new();
        let mut writers = BTreeSet::new();
        let mut gates = Vec::new();
        for t in &p.tasks {
            if !id(&t.id) || !ids.insert(t.id.as_str()) {
                return Err(format!("Invalid or duplicate task id {}", t.id));
            }
            let deps: BTreeSet<_> = t.needs.iter().collect();
            if deps.len() != t.needs.len() {
                return Err(format!("Duplicate dependency of {}", t.id));
            }
            match (&t.role, &t.check) {
                (Some(role), None) => match self
                    .roles
                    .get(role)
                    .ok_or_else(|| format!("Unknown role {role}"))?
                    .access
                {
                    Access::Write => {
                        writers.insert(t.id.as_str());
                    }
                    Access::Review => gates.push(t),
                    Access::Read => {}
                },
                (None, Some(check)) if self.checks.contains_key(check) => gates.push(t),
                (None, Some(check)) => {
                    return Err(format!("Check {check} is not configured for this project"))
                }
                _ => return Err(format!("Task {} needs exactly one role or check", t.id)),
            }
        }
        // Compute transitive dependencies in topological order. A check of half
        // a change must never be treated as the gate for its integrated result.
        let mut ancestors: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        while ancestors.len() < ids.len() {
            let before = ancestors.len();
            for t in &p.tasks {
                if ancestors.contains_key(t.id.as_str()) {
                    continue;
                }
                if t.needs.iter().all(|n| ancestors.contains_key(n.as_str())) {
                    let mut deps = BTreeSet::new();
                    for n in &t.needs {
                        deps.insert(n.as_str());
                        deps.extend(&ancestors[n.as_str()]);
                    }
                    ancestors.insert(&t.id, deps);
                }
            }
            if ancestors.len() == before {
                return Err("Cycle or unknown task dependency".into());
            }
        }
        if gates
            .iter()
            .any(|t| !writers.is_subset(&ancestors[t.id.as_str()]))
        {
            return Err("Checks and reviews must depend on all write tasks".into());
        }
        if !writers.is_empty()
            && !(gates.iter().any(|t| t.check.is_some()) && gates.iter().any(|t| t.role.is_some()))
        {
            return Err("Write pipelines require a project check and a review role".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cfg() -> Config {
        Config::initial(PathBuf::from(env!("CARGO_MANIFEST_DIR")), Provider::Claude)
    }
    fn tasks(value: serde_json::Value) -> Pipeline {
        serde_json::from_value(json!({"name":"local","tasks":value})).unwrap()
    }
    #[test]
    fn gate_validation_rejects_checks_on_partial_or_cyclic_graphs() {
        let policy = cfg();
        for invalid in [
            json!([]),
            json!([{"id":"a","role":"sa","needs":["unknown"]}]),
            json!([{"id":"a","role":"sa","needs":["a","a"]}]),
            json!([{"id":"a","role":"sa","check":"project-tests"}]),
            json!([{"id":"a","role":"sa"},{"id":"b","role":"unknown"}]),
            json!([{"id":"change","role":"dev"},{"id":"test","check":"project-tests"},{"id":"r","role":"reviewer","needs":["change"]}]),
        ] {
            assert!(
                policy.validate_pipeline(&tasks(invalid.clone())).is_err(),
                "{invalid}"
            );
        }
        let mut oversized = tasks(json!([{"id":"one","role":"sa"}]));
        oversized.goal = "x".repeat(MAX_REQUEST + 1);
        assert!(policy.validate_pipeline(&oversized).is_err());
    }

    #[test]
    fn policies_cannot_cross_providers_or_add_an_execution_channel_to_submissions() {
        let valid = cfg();
        valid.validate().unwrap();
        for invalid in [
            json!({"max_parallel":0}),
            json!({"timeout_seconds":0}),
            json!({"checks":{"cmd":[]}}),
            json!({"checks":{"bad name":["cargo"]}}),
            json!({"roles":{"sa":{"profile":"missing","access":"read"}}}),
            json!({"templates":{"crew-ship-local":{"name":"override","tasks":[]}}}),
        ] {
            let mut v = serde_json::to_value(&valid).unwrap();
            v.as_object_mut()
                .unwrap()
                .extend(invalid.as_object().unwrap().clone());
            assert!(serde_json::from_value::<Config>(v)
                .unwrap()
                .validate()
                .is_err());
        }
        let mut broken = valid.clone();
        broken.profiles.get_mut("agy").unwrap().config_dir = Some("/tmp/some-login".into());
        assert!(broken.validate().is_err());
        for bad in [
            json!({"env":{"TOKEN":"x"}}),
            json!({"binary":"/bin/sh"}),
            json!({"profile":"override"}),
            json!({"command":"a"}),
            json!({"provider":"codex"}),
        ] {
            let mut t = json!({"role":"sa","id":"job"});
            t.as_object_mut()
                .unwrap()
                .extend(bad.as_object().unwrap().clone());
            assert!(serde_json::from_value::<Task>(t).is_err());
        }
    }

    #[test]
    fn project_templates_are_validated_and_expanded_without_interpolation() {
        let mut cfg = cfg();
        let project = cfg.project.clone();
        cfg.templates
            .insert("audit".into(), tasks(json!([{"id":"read","role":"sa"}])));
        cfg.validate().unwrap();
        let mut submission = Submission {
            project,
            key: "k".into(),
            pipeline: None,
            template: Some("audit".into()),
            goal: "$(untrusted)".into(),
        };
        assert_eq!(cfg.resolve(&submission).unwrap().goal, "$(untrusted)");
        submission.template = Some("none".into());
        assert!(cfg.resolve(&submission).is_err());
        submission.template = Some("crew-ship-local".into());
        submission.goal.clear();
        assert!(cfg.resolve(&submission).is_err());
        submission.template = None;
        assert!(cfg.resolve(&submission).is_err());
    }
}
