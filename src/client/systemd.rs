use std::{env, error::Error, os::unix::fs::MetadataExt, process, time::Duration};

use tokio::{process::Command, time::timeout};

pub(super) async fn explain_conflict(
    destination: &str,
    error: &(dyn Error + Send + Sync),
) -> crate::Error {
    let mut message = format!("{destination}: {error}");
    let (user, system) = tokio::join!(running_units(true), running_units(false));
    for (units, scope, command) in [
        (user, "user", "systemctl --user"),
        (system, "system", "sudo systemctl"),
    ] {
        for unit in units {
            message.push_str(&format!(
                "\nLocal {scope} service {unit} is running. If it owns this connection, stop it with {command} stop '{unit}' before retrying."
            ));
        }
    }
    message.into()
}

async fn running_units(user: bool) -> Vec<String> {
    let mut command = Command::new("systemctl");
    command.kill_on_drop(true).args([
        if user { "--user" } else { "--system" },
        "--no-pager",
        "show",
        "--property=Id,SubState,MainPID",
        "ssmcp.service",
        "ssmcp@*.service",
    ]);
    if user
        && env::var_os("XDG_RUNTIME_DIR").is_none()
        && let Ok(metadata) = std::fs::metadata("/proc/self")
    {
        command.env("XDG_RUNTIME_DIR", format!("/run/user/{}", metadata.uid()));
    }
    let Ok(Ok(output)) = timeout(Duration::from_secs(1), command.output()).await else {
        return Vec::new();
    };
    let pid = process::id();
    String::from_utf8_lossy(&output.stdout)
        .split("\n\n")
        .filter_map(|block| {
            let mut name = None;
            let mut running = false;
            let mut main_pid = None;
            for line in block.lines() {
                if let Some(value) = line.strip_prefix("Id=") {
                    name = Some(value);
                } else if line == "SubState=running" {
                    running = true;
                } else if let Some(value) = line.strip_prefix("MainPID=") {
                    main_pid = value.parse::<u32>().ok();
                }
            }
            if running && main_pid.is_some_and(|main_pid| main_pid != 0 && main_pid != pid) {
                name.filter(|name| {
                    (*name == "ssmcp.service"
                        || (name.starts_with("ssmcp@") && name.ends_with(".service")))
                        && !name.contains('\'')
                })
                .map(str::to_owned)
            } else {
                None
            }
        })
        .collect()
}
