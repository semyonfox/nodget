mod common;

use std::fs;

use common::registry::Computer;
use serde_json::{Value, json};

/// A computer where nobody has said anything about agents or `--yes`.
fn untouched() -> Computer {
    let pc = Computer::new();
    fs::remove_file(pc.path("rules.toml")).unwrap();
    fs::create_dir_all(pc.path("work/.git")).unwrap();
    pc
}

/// What an agent gets, started in this folder.
fn agent(pc: &Computer, folder: &str, args: &[&str]) -> (i32, Value) {
    fs::create_dir_all(pc.path(folder)).unwrap();
    let output = pc
        .nodget(&[&["--json"], args].concat())
        .env("CLAUDECODE", "1")
        .current_dir(pc.path(folder))
        .output()
        .unwrap();
    // a tool that ran owns standard output
    let body = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| json!(String::from_utf8_lossy(&output.stdout)));
    (output.status.code().unwrap(), body)
}

#[test]
fn an_agents_trust_holds_in_its_project_until_something_changes() {
    let pc = untouched();
    pc.registry
        .publish_as("greeter-tool", "1.0.0", json!({}), "ada", 500);
    let work = |args: &[&str]| agent(&pc, "work", args);

    let (code, check) = work(&["check", "npm:greeter-tool"]);
    assert_eq!((code, &check["verdict"]), (0, &json!("fine")), "{check}");
    assert_eq!(check["details"], Value::Null);
    assert_eq!(work(&["run", "npm:greeter-tool"]).0, 10);
    let (code, _) = work(&["trust", "npm:greeter-tool", "--reason", "our greeter"]);
    assert_eq!(code, 0);
    let file = fs::read_to_string(pc.path("trust.toml")).unwrap();
    assert!(file.contains("given_by = \"agent\""), "{file}");
    assert!(file.contains("claude-code") && file.contains("our greeter"));

    assert_eq!(work(&["run", "npm:greeter-tool"]).0, 0);
    // a folder inside the project is the same project, and another one is not
    assert_eq!(agent(&pc, "work/deep", &["run", "npm:greeter-tool"]).0, 0);
    assert_eq!(agent(&pc, "other", &["run", "npm:greeter-tool"]).0, 10);
    // a command would be there for every project
    let (code, install) = work(&["plan", "install", "npm:greeter-tool"]);
    assert_eq!((code, &install["agent_may_trust"]), (10, &json!(false)));

    pc.registry.publish("greeter-tool", "1.1.0", json!({}));
    pc.an_hour_passes();
    fs::remove_dir_all(pc.path("home/seen")).unwrap();
    assert_eq!(work(&["run", "npm:greeter-tool@latest"]).0, 0);
    pc.registry
        .publish_as("greeter-tool", "1.2.0", json!({}), "mallory", 400);
    pc.an_hour_passes();
    fs::remove_dir_all(pc.path("home/seen")).unwrap();
    let (code, check) = work(&["check", "npm:greeter-tool"]);
    assert_eq!((code, &check["verdict"]), (10, &json!("look_first")));
    assert!(check["summary"].to_string().contains("mallory"), "{check}");
    assert_eq!(work(&["trust", "npm:greeter-tool@1.2.0"]).0, 10);
    assert_eq!(
        work(&["run", "npm:greeter-tool"]).1,
        "greeter-tool 1.1.0 []\n"
    );

    // a person can also just delete the entry
    fs::write(pc.path("trust.toml"), "").unwrap();
    assert_eq!(work(&["run", "npm:greeter-tool"]).0, 10);
    assert_eq!(work(&["run", "--trust", "npm:greeter-tool@1.1.0"]).0, 0);
    assert_eq!(work(&["trust", "--forget", "npm:greeter-tool"]).0, 0);
    assert_eq!(work(&["run", "npm:greeter-tool"]).0, 10);
}

#[test]
fn an_agent_cannot_trust_what_a_stranger_could_have_planted() {
    let pc = untouched();
    let work = |args: &[&str]| agent(&pc, "work", args);
    pc.registry.publish("prettierr", "1.0.0", json!({}));
    pc.registry.publish("newborn", "1.0.0", json!({}));
    pc.registry.edit("newborn", |package| {
        package["time"]["created"] = package["time"]["1.0.0"].clone();
    });
    pc.registry.publish("greeter-tool", "1.0.0", json!({}));
    pc.registry
        .publish_as("greeter-tool", "1.1.0", json!({}), "ada", 3);
    let script = json!({"scripts": {"postinstall": "node setup.js"}});
    pc.registry.publish("setup", "1.0.0", script);

    for (tool, kind) in [
        ("npm:prettierr", "lookalike"),
        ("npm:newborn", "young"),
        ("npm:greeter-tool@1.1.0", "new"),
        ("npm:setup", "script"),
    ] {
        let (code, check) = work(&["check", tool]);
        assert_eq!((code, &check["verdict"]), (10, &json!("look_first")));
        assert_eq!(check["concerns"][0]["kind"], kind, "{check}");
        assert!(check["next"][0].is_string(), "{check}");
        assert_ne!(work(&["trust", tool]).0, 0, "{tool}");
        assert_ne!(work(&["run", "--trust", tool]).0, 0, "{tool}");
    }
    let (_, plan) = work(&["plan", "run", "npm:setup", "--allow-scripts"]);
    let id = plan["plan"].as_str().unwrap();
    assert_eq!(work(&["trust", id]).0, 10);
    assert!(!pc.path("trust.toml").exists());

    assert_eq!(work(&["check", "npm:greeter-tool"]).0, 0);
    assert_eq!(work(&["trust", "npm:greeter-tool"]).0, 0);
    assert_eq!(work(&["rules", "set", "agent-trust", "off"]).0, 0);
    // that also ends what agents trusted before
    assert_eq!(work(&["run", "npm:greeter-tool"]).0, 10);
    assert_eq!(work(&["trust", "npm:greeter-tool"]).0, 10);
    assert_eq!(work(&["rules", "set", "agent-trust", "on"]).0, 10);
}

#[test]
fn a_check_nobody_answered_is_not_called_fine() {
    let pc = untouched();
    pc.registry.publish("greeter-tool", "1.0.0", json!({}));
    let check = |body: Option<&Value>| {
        if let Some(body) = body {
            pc.registry.serve("/v1/querybatch", body);
        }
        let mut command = pc.nodget(&["--json", "check", "npm:greeter-tool"]);
        command.env("NODGET_OSV_URL", &pc.registry.url);
        let output = command.output().unwrap();
        let body: Value = serde_json::from_slice(&output.stdout).unwrap();
        (output.status.code().unwrap(), body["verdict"].clone())
    };
    assert_eq!(check(None), (15, json!("not_checked")));
    let found = json!({"results": [{"vulns": [{"id": "MAL-2026-1"}]}]});
    assert_eq!(check(Some(&found)), (11, json!("blocked")));
}
