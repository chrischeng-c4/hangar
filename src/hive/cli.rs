use std::io::Read;
use std::path::PathBuf;

use super::config::{Pipeline, Provider, Submission, MAX_REQUEST};
use super::{error, invoke, new_key, Request, Result};
use serde_json::{json, Value};

pub const HELP: &str = concat!(
    crate::names::app!(),
    " Hive • local pipelines

  ",
    crate::names::cli!(),
    " pipeline init --provider claude|codex|agy [-- <project-test> <args...>]
  ",
    crate::names::cli!(),
    " pipeline profiles [--probe <profile>]
  ",
    crate::names::cli!(),
    " pipeline submit <file.json|-> [--key <key>]
  ",
    crate::names::cli!(),
    " pipeline submit --template crew-ship-local --goal <text> [--key <key>]
  ",
    crate::names::cli!(),
    " pipeline list [--project <folder>]
  ",
    crate::names::cli!(),
    " pipeline status <run-id>
  ",
    crate::names::cli!(),
    " pipeline pause <run-id>
  ",
    crate::names::cli!(),
    " pipeline resume <run-id> [--answer <text>]
  ",
    crate::names::cli!(),
    " pipeline cancel <run-id>

All commands output JSON. init, profiles and submit use the current checkout
unless --project <folder> is supplied. init stores trusted settings locally.
Use --key to deduplicate a submission. Only start a requested task.
A pause stops new dispatches. Cancel also interrupts active process groups.
"
);

fn read_pipeline(path: &str) -> Result<Pipeline> {
    let reader: Box<dyn Read> = if path == "-" {
        Box::new(std::io::stdin())
    } else {
        Box::new(std::fs::File::open(path).map_err(error)?)
    };
    let mut bytes = Vec::new();
    reader
        .take(MAX_REQUEST as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(error)?;
    if bytes.len() > MAX_REQUEST {
        return Err("Pipeline exceeds 256 KiB".into());
    }
    serde_json::from_slice(&bytes).map_err(error)
}

pub fn parse(args: &[String]) -> Result<Request> {
    let mut it = args.iter().map(String::as_str);
    let cmd = it.next().ok_or(HELP)?;
    let mut positionals = Vec::new();
    let mut flags = std::collections::BTreeMap::new();
    let mut check = Vec::new();
    while let Some(arg) = it.next() {
        match arg {
            "--json" => {}
            "--" if cmd == "init" => {
                check = it.map(str::to_owned).collect();
                if check.is_empty() {
                    return Err("Missing check command".into());
                }
                break;
            }
            flag if flag.starts_with("--") => {
                let val = it
                    .next()
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| format!("{flag} needs a value"))?;
                if flags.insert(flag, val).is_some() {
                    return Err(format!("Duplicate flag {flag}"));
                }
            }
            other => positionals.push(other),
        }
    }
    let dir = flags.remove("--project");
    let project = |path: Option<&str>| -> Result<PathBuf> {
        let cwd = std::env::current_dir().map_err(error)?;
        Ok(path.map(|p| cwd.join(p)).unwrap_or(cwd))
    };
    let req = match (cmd, positionals.as_slice()) {
        ("init", []) => {
            let provider = Provider::ALL
                .into_iter()
                .find(|p| Some(p.name()) == flags.get("--provider").copied())
                .ok_or("Choose --provider claude, codex or agy")?;
            flags.remove("--provider");
            Request::Init {
                project: project(dir)?,
                provider,
                check,
            }
        }
        ("profiles", []) => {
            let project = project(dir)?;
            if let Some(profile) = flags.remove("--probe") {
                Request::Probe {
                    project,
                    profile: profile.into(),
                }
            } else {
                Request::Profiles { project }
            }
        }
        ("submit", [] | [_]) => {
            let pipeline = positionals
                .first()
                .map(|path| read_pipeline(path))
                .transpose()?;
            let template = flags.remove("--template").map(str::to_owned);
            if pipeline.is_some() == template.is_some() {
                return Err("Submit one JSON file or use --template <name>".into());
            }
            Request::Submit(Submission {
                project: project(dir)?,
                key: flags
                    .remove("--key")
                    .map_or_else(new_key, |s| Ok(s.to_owned()))?,
                pipeline,
                template,
                goal: flags.remove("--goal").unwrap_or_default().into(),
            })
        }
        ("list", []) => Request::List {
            project: dir.map(|_| project(dir)).transpose()?,
        },
        (action, [id]) if dir.is_none() => {
            let id = (*id).to_owned();
            match action {
                "status" => Request::Status { id },
                "pause" => Request::Pause { id },
                "cancel" => Request::Cancel { id },
                "resume" => Request::Resume {
                    id,
                    answer: flags.remove("--answer").unwrap_or_default().into(),
                },
                _ => return Err(HELP.into()),
            }
        }
        _ => return Err(HELP.into()),
    };
    if let Some(flag) = flags.keys().next() {
        return Err(format!("Unexpected flag {flag}"));
    }
    Ok(req)
}

pub fn execute(args: &[String]) -> Result<String> {
    let result = invoke(parse(args)?)?;
    serde_json::to_string_pretty(&result).map_err(error)
}

pub fn mcp(action: &str, mut params: Value) -> Result<Value> {
    let obj = params.as_object_mut().ok_or("Expected an object")?;
    if obj.contains_key("action") {
        return Err("Unexpected action".into());
    }
    if action == "submit" && !obj.contains_key("key") {
        obj.insert("key".into(), json!(new_key()?));
    }
    if !matches!(
        action,
        "submit" | "list" | "status" | "pause" | "resume" | "cancel" | "profiles"
    ) {
        return Err("Unknown pipeline tool".into());
    }
    obj.insert("action".into(), json!(action));
    let req = serde_json::from_value(params).map_err(error)?;
    let result = invoke(req)?;
    if action == "profiles" {
        let config = &result["config"];
        let mut roles = serde_json::Map::new();
        if let Some(map) = config["roles"].as_object() {
            for (role, value) in map {
                roles.insert(
                    role.clone(),
                    json!({"access":value["access"],"profile":value["profile"]}),
                );
            }
        }
        Ok(
            json!({"project":result["project"],"configured":!config.is_null(),"roles":roles,
            "checks":config["checks"].as_object().map(|obj|obj.keys().collect::<Vec<_>>()),
            "templates":result["available_templates"]}),
        )
    } else {
        Ok(result)
    }
}

pub fn tools() -> Vec<Value> {
    let project = json!({"type":"string","description":"Absolute path in the locally configured Git checkout"});
    let id =
        json!({"type":"string","description":concat!(crate::names::app!(), " pipeline run ID")});
    let text = json!({"type":"string"});
    let task = json!({"type":"object","properties":{
        "id":text,"needs":{"type":"array","items":text},"role":text,"check":text,"prompt":text
    },"required":["id"],"additionalProperties":false});
    let pipeline = json!({"type":"object","properties":{"name":text,"goal":text,"tasks":{"type":"array","items":task}},
        "required":["name","tasks"],"additionalProperties":false});
    [
        ("submit",concat!("Submit a user-requested local pipeline to ", crate::names::daemon!(), ". Supply pipeline or template. Each task names one role or check. Use a stable key across retries."),
            json!({"project":project,"pipeline":pipeline,"template":text,"goal":text,"key":text}),vec!["project"]),
        ("list","List recent local pipeline runs.",json!({"project":project}),vec![]),
        ("status","Get a run's states, worker reports and local result.",json!({"id":id}),vec!["id"]),
        ("pause","Pause new dispatches. Active attempts may finish.",json!({"id":id}),vec!["id"]),
        ("resume","Resume an authorized paused run, optionally supplying a decision.",json!({"id":id,"answer":text}),vec!["id"]),
        ("cancel","Cancel a run and stop its worker processes.",json!({"id":id}),vec!["id"]),
        ("profiles","List configured roles, checks and templates for a project.",json!({"project":project}),vec!["project"]),
    ].into_iter().map(|(action,description,properties,required)|json!({
        "name":format!("rusterm_pipeline_{action}"),"description":description,
        "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}
    })).collect()
}
