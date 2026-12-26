//! Saved publisher identities and explicit, composable authentication commands.
use super::*;
use std::{ffi::OsString, fs::TryLockError, io::Write, process::ExitCode};

const HELP: &str = "\
Usage: ssmcp [-F FILE] auth <login | logout | list | forget> [OPTIONS]
       ssmcp [-F FILE] login <host | user@host | alias> [--device-code | --mobile | --browser] [--json]
       ssmcp [-F FILE] logout <host | user@host | alias> [--json]
       ssmcp logout --id ID [--json]
       ssmcp logout --all [--json]
       ssmcp auth list [--json]
       ssmcp [-F FILE] auth forget <host | user@host | alias> [--json]
       ssmcp auth forget <--id ID | --all> [--json]

login saves authorization and exits without starting a publisher.
list reads local saved identities and logged-out history; it does not check online status.
logout removes local OAuth secrets and stops matching publishers running this version.
All entry points sharing one credential record are logged out together.
It leaves configuration, trusted server identities and other devices unchanged.
forget deletes logged-out history only; log out first if credentials are still present.
Unknown legacy records can be selected by their full ID or --all.
--json emits machine-readable results; diagnostics use stderr.
";

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Account {
    pub(super) requests: Vec<Url>,
    resource: Url,
    issuer: Url,
    first_seen_at: u64,
    last_used_at: u64,
    last_login_at: Option<u64>,
    pub(super) generation: String,
}

#[derive(Debug)]
pub(crate) struct LoggedOut;

impl std::fmt::Display for LoggedOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("publisher logged out locally; run ssmcp login to authorize again")
    }
}

impl std::error::Error for LoggedOut {}

pub(super) fn credential_key(resource: &Url, issuer: &Url) -> String {
    let mut key = ring::digest::Context::new(&ring::digest::SHA256);
    key.update(resource.as_str().as_bytes());
    if issuer.origin() != resource.origin() {
        key.update(b"\0");
        key.update(issuer.as_str().as_bytes());
    }
    BASE64URL_NOPAD.encode(key.finish().as_ref())
}

pub(super) fn consumer_key(resource: &Url, issuer: &Url, profile: &str) -> String {
    let value = format!("ssmcp-consumer-profile-v1\0{issuer}\0{resource}\0mcp\0{profile}");
    BASE64URL_NOPAD.encode(ring::digest::digest(&ring::digest::SHA256, value.as_bytes()).as_ref())
}

pub(super) fn valid_fingerprint(value: &str) -> bool {
    valid_id(value)
}

pub(super) fn consumer_directory_from(legacy: &Path, create: bool) -> Result<PathBuf> {
    let path = legacy
        .parent()
        .ok_or("missing state root")?
        .join("consumer-v1");
    if create {
        prepare_private_directory(&path)?;
    } else {
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() && private(&metadata) => {}
            Ok(_) => {
                return Err("consumer profile directory must be private and owned by you".into());
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(path)
}

pub(super) fn matches_session(session: &Session, saved: &Saved) -> bool {
    saved.account.as_ref().is_some_and(|account| {
        account.resource == session.resource && account.issuer == session.issuer
    })
}

pub(super) fn reject_duplicate_consumer(session: &Session, saved: &Saved) -> Result<()> {
    let directory = session
        .path
        .parent()
        .ok_or("missing consumer profile directory")?;
    for (_, path) in record_paths(directory)? {
        if path == session.path {
            continue;
        }
        if let Some(other) = read(&path)?
            && other.active()
            && matches_session(session, &other)
            && other.consumer_identity == saved.consumer_identity
        {
            return Err("this authenticated account already has a different consumer profile; select another account in your browser".into());
        }
    }
    Ok(())
}

fn valid_id(value: &str) -> bool {
    value.len() == 43
        && BASE64URL_NOPAD
            .decode(value.as_bytes())
            .is_ok_and(|bytes| bytes.len() == 32)
}

pub(super) fn read(path: &Path) -> Result<Option<Saved>> {
    let file = match open_private(path, false) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut bytes = Vec::new();
    file.take(16 * 1024 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > 16 * 1024 {
        return Err("OAuth credential file exceeds its size limit".into());
    }
    let saved: Saved = serde_json::from_slice(&bytes)
        .map_err(|_| "invalid saved login record; inspect its file permissions and JSON format")?;
    let valid = if saved.active() {
        [&saved.client_id, &saved.access_token, &saved.refresh_token]
            .into_iter()
            .all(|value| valid_value(value))
    } else {
        saved.client_id.is_empty()
            && saved.access_token.is_empty()
            && saved.refresh_token.is_empty()
            && saved.expires == 0
    };
    if !valid {
        return Err(
            "invalid saved login record; expected complete credentials or logged-out history"
                .into(),
        );
    }
    Ok(Some(saved))
}

pub(super) fn write(path: &Path, saved: &Saved) -> Result<()> {
    let bytes = serde_json::to_vec(saved)?;
    if bytes.len() > 16 * 1024 {
        return Err("saved login record exceeds its size limit".into());
    }
    let temp = path.with_extension(format!("{}.tmp", random()?));
    let result = (|| -> Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)?;
        #[cfg(unix)]
        File::open(path.parent().ok_or("missing credential directory")?)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub(super) async fn lock(path: &Path, budget: Duration) -> Result<File> {
    let file = open_private(&path.with_extension("lock"), true)?;
    timeout(budget, async {
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(TryLockError::WouldBlock) => {
                    tokio::time::sleep(Duration::from_millis(80)).await;
                }
                Err(TryLockError::Error(error)) => return Err(error),
            }
        }
    })
    .await
    .map_err(|_| "saved login is busy; retry after the current authorization finishes")?
    .map_err(Into::into)
}

pub(super) fn annotate(session: &Session, saved: &mut Saved, authorized: bool) -> Result<()> {
    let timestamp = now()?;
    let previous = read(&session.path)?;
    let previous_active = previous.as_ref().is_some_and(Saved::active);
    let previous = previous.and_then(|saved| saved.account);
    let mut account = match previous {
        Some(account) => account,
        None => Account {
            requests: Vec::new(),
            resource: session.resource.clone(),
            issuer: session.issuer.clone(),
            first_seen_at: timestamp,
            last_used_at: timestamp,
            last_login_at: None,
            generation: random()?,
        },
    };
    if authorized || !previous_active {
        account.generation = random()?;
    }
    if !account.requests.contains(&session.requested) {
        account.requests.push(session.requested.clone());
    }
    account.last_used_at = timestamp;
    if authorized {
        account.last_login_at = Some(timestamp);
    }
    saved.account = Some(account);
    saved.logged_out_at = None;
    Ok(())
}

fn directory() -> Result<PathBuf> {
    let path = state_root(None)?.join("oauth");
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_dir() && private(&metadata) => Ok(path),
        Ok(_) => Err("OAuth credential directory must be private and owned by you".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(path),
        Err(error) => Err(error.into()),
    }
}

fn record_paths(directory: &Path) -> Result<Vec<(String, PathBuf)>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut paths = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "json")
            && let Some(id) = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .filter(|id| valid_id(id))
        {
            paths.push((id.to_owned(), path));
        }
    }
    paths.sort();
    Ok(paths)
}

#[cfg(test)]
fn records(directory: &Path) -> Result<Vec<(String, PathBuf, Saved)>> {
    let mut result = Vec::new();
    for (id, path) in record_paths(directory)? {
        if let Some(saved) = read(&path)? {
            result.push((id, path, saved));
        }
    }
    Ok(result)
}

fn targets(saved: &Saved) -> Vec<serde_json::Value> {
    saved.account.as_ref().map_or_else(Vec::new, |account| {
        account.requests.iter().map(|url| {
            serde_json::json!({
                "target": if url.path() == "/mcp" { format!("mcp@{}",url.host_str().unwrap_or("")) } else { format!("{}@{}", url.path().trim_start_matches("/tunnel/"), url.host_str().unwrap_or("")) },
                "server_port": url.port_or_known_default().unwrap_or(443),
            })
        }).collect()
    })
}

fn row(id: &str, saved: &Saved, timestamp: u64) -> serde_json::Value {
    let account = saved.account.as_ref();
    serde_json::json!({
        "id": id,
        "role": match account { Some(a) if a.resource.path() == "/mcp" => "consumer", Some(_) => "publisher", None => "unknown" },
        "consumer_profile": saved.consumer_profile,
        "consumer_identity": saved.consumer_identity,
        "targets": targets(saved),
        "status": if !saved.active() { "logged_out" } else if saved.expires <= timestamp + 30 { "refresh_required" } else { "saved" },
        "credential_present": saved.active(),
        "legacy": account.is_none(),
        "expires_at": saved.active().then_some(saved.expires),
        "first_seen_at": account.map(|account| account.first_seen_at),
        "last_used_at": account.map(|account| account.last_used_at),
        "last_login_at": account.and_then(|account| account.last_login_at),
        "logged_out_at": saved.logged_out_at,
    })
}

fn target_label(saved: &Saved) -> String {
    let labels: Vec<_> = targets(saved)
        .iter()
        .map(|target| {
            let name = target["target"].as_str().unwrap_or("");
            let port = target["server_port"].as_u64().unwrap_or(443);
            if port == 443 {
                name.to_owned()
            } else {
                format!("{name} (port {port})")
            }
        })
        .collect();
    if labels.is_empty() {
        "legacy: target unknown".to_owned()
    } else {
        labels.join(", ")
    }
}

fn usage(success: bool) -> ExitCode {
    if success {
        println!("{HELP}");
        ExitCode::SUCCESS
    } else {
        eprintln!("{HELP}");
        ExitCode::from(2)
    }
}

fn resolve(target: &str, explicit: Option<&Path>) -> Result<(String, Host)> {
    let (path, contents) = crate::config::read_config(explicit)?;
    // Authentication does not evaluate imported MCP resources or environment values.
    crate::config::Config::parse_with_dropins(&path, &contents)?.resolve_publisher(&path, target)
}

fn requested(target: &str, host: &Host) -> Result<Url> {
    let (username, hostname) =
        crate::config::split_destination(target).ok_or("expected server or user@server")?;
    Ok(match username {
        Some(username) => Url::parse(&format!(
            "https://{hostname}:{}/tunnel/{username}",
            host.server_port
        ))?,
        None => Url::parse(&format!("https://{hostname}:{}/tunnel", host.server_port))?,
    })
}

enum Selector {
    Target(String),
    Id(String),
    All,
}

fn selection(args: &[&str]) -> Option<(Selector, bool)> {
    let mut json = false;
    let mut positional = Vec::new();
    for arg in args {
        if *arg == "--json" && !json {
            json = true;
        } else {
            positional.push(*arg);
        }
    }
    match positional.as_slice() {
        ["--all"] => Some((Selector::All, json)),
        ["--id", id] if valid_id(id) => Some((Selector::Id((*id).to_owned()), json)),
        [target] if !target.is_empty() && !target.starts_with('-') => {
            Some((Selector::Target((*target).to_owned()), json))
        }
        _ => None,
    }
}

fn select(
    paths: Vec<(String, PathBuf)>,
    selector: &Selector,
    explicit: Option<&Path>,
) -> Result<Vec<(String, PathBuf)>> {
    match selector {
        Selector::All => Ok(paths),
        Selector::Id(wanted) => Ok(paths.into_iter().filter(|(id, _)| id == wanted).collect()),
        Selector::Target(target) => {
            let (destination, host) = resolve(target, explicit)?;
            if host.lan_token_file.is_some() {
                return Err(
                    "this target uses lan_token_file; OAuth commands do not change that file"
                        .into(),
                );
            }
            let requested = requested(&destination, &host)?;
            let direct_id = credential_key(&requested, &requested.join("/")?);
            let mut unidentified = false;
            let mut found = Vec::new();
            for (id, path) in paths {
                if id == direct_id {
                    found.push((id, path));
                    continue;
                }
                match read(&path) {
                    Ok(Some(saved)) => {
                        if let Some(account) = saved.account {
                            if account.requests.contains(&requested) {
                                found.push((id, path));
                            }
                        } else {
                            unidentified = true;
                        }
                    }
                    Ok(None) => {}
                    Err(_) => unidentified = true,
                }
            }
            if found.is_empty() && unidentified {
                return Err("no identifiable record for this target; use ssmcp auth list --json, then logout --id ID for legacy records".into());
            }
            Ok(found)
        }
    }
}

fn clear(saved: &mut Saved, timestamp: u64) -> bool {
    if !saved.active() {
        return false;
    }
    saved.client_id.clear();
    saved.access_token.clear();
    saved.refresh_token.clear();
    saved.expires = 0;
    saved.logged_out_at = Some(timestamp);
    true
}

pub(crate) fn list_consumers(json_output: bool) -> Result<ExitCode> {
    let legacy = directory()?;
    let named = consumer_directory_from(&legacy, false)?;
    let mut rows = Vec::new();
    for (kind, dir) in [("default", legacy), ("named", named)] {
        for (id, path) in record_paths(&dir)? {
            let Some(saved) = read(&path)? else {
                continue;
            };
            if kind == "default"
                && !saved
                    .account
                    .as_ref()
                    .is_some_and(|a| a.resource.path() == "/mcp")
            {
                continue;
            }
            let profile = saved.consumer_profile.as_deref().unwrap_or("default");
            let mut item = row(&id, &saved, now()?);
            item["consumer_profile"] = profile.into();
            item["relay"] = saved
                .account
                .as_ref()
                .map(|a| a.resource.origin().ascii_serialization())
                .into();
            rows.push(item);
        }
    }
    if json_output {
        println!("{}", serde_json::to_string(&rows)?);
    } else {
        println!("PROFILE\tRELAY\tSTATUS\tACCOUNT ID");
        for item in rows {
            println!(
                "{}\t{}\t{}\t{}",
                item["consumer_profile"].as_str().unwrap_or(""),
                item["relay"].as_str().unwrap_or(""),
                item["status"].as_str().unwrap_or(""),
                item["consumer_identity"]
                    .as_str()
                    .unwrap_or("legacy (unverified)")
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub(crate) async fn logout_consumer(target: &str, host: &Host) -> Result<ExitCode> {
    if host.lan_token_file.is_some() {
        return Err("LAN token files are not OAuth consumer profiles".into());
    }
    let requested = requested(target, host)?.join("/mcp")?;
    let legacy = directory()?;
    let profile = host.consumer_profile.as_deref().unwrap_or("default");
    let dir = if profile == "default" {
        legacy
    } else {
        consumer_directory_from(&legacy, false)?
    };
    let direct = credential_key(&requested, &requested.join("/")?);
    let mut choices = Vec::new();
    for (id, path) in record_paths(&dir)? {
        let Some(saved) = read(&path)? else {
            continue;
        };
        if (profile == "default" && id == direct)
            || (saved.consumer_profile.as_deref().unwrap_or("default") == profile
                && saved.account.as_ref().is_some_and(|a| {
                    a.resource.path() == "/mcp" && a.requests.contains(&requested)
                }))
        {
            choices.push(path);
        }
    }
    if choices.len() > 1 {
        return Err(
            "consumer profile refers to multiple issuers; refusing ambiguous logout".into(),
        );
    }
    let Some(path) = choices.pop() else {
        return Err("no matching consumer profile".into());
    };
    let _guard = lock(&path, Duration::from_secs(5)).await?;
    let mut saved = read(&path)?.ok_or("consumer profile disappeared")?;
    if clear(&mut saved, now()?) {
        write(&path, &saved)?;
    }
    println!(
        "Logged out consumer profile {profile} for {}",
        requested.origin().ascii_serialization()
    );
    Ok(ExitCode::SUCCESS)
}

async fn modify(action: &str, args: &[&str], explicit: Option<&Path>) -> Result<ExitCode> {
    let Some((selector, json)) = selection(args) else {
        return Ok(usage(false));
    };
    let directory = directory()?;
    let selected = select(record_paths(&directory)?, &selector, explicit)?;
    if action == "forget" {
        for (_, path) in &selected {
            if let Ok(Some(saved)) = read(path)
                && saved.active()
            {
                return Err("saved credentials are still present; run logout before forgetting login history".into());
            }
        }
    }
    let mut results = Vec::new();
    let mut failed = false;
    for (id, path) in selected {
        let result = async {
            let _lock = lock(&path, Duration::from_secs(5)).await?;
            let Some(mut saved) = read(&path)? else {
                return Ok::<_, crate::Error>(
                    serde_json::json!({"id":id,"changed":false,"targets":[]}),
                );
            };
            let labels = targets(&saved);
            let label = target_label(&saved);
            let changed = if action == "forget" {
                if saved.active() {
                    return Err(
                        "credentials changed during this command; log out before forgetting".into(),
                    );
                }
                fs::remove_file(&path)?;
                #[cfg(unix)]
                File::open(&directory)?.sync_all()?;
                true
            } else if clear(&mut saved, now()?) {
                write(&path, &saved)?;
                true
            } else {
                false
            };
            // Keep the stable .lock inode: refreshers may already be waiting on it.
            Ok(serde_json::json!({"id":id,"changed":changed,"targets":labels,"target":label}))
        }
        .await;
        match result {
            Ok(result) => results.push(result),
            Err(error) => {
                failed = true;
                results
                    .push(serde_json::json!({"id":id,"changed":false,"error":error.to_string()}));
            }
        }
    }
    if json {
        println!(
            "{}",
            serde_json::json!({"operation":action,"results":results,"success":!failed})
        );
    } else if results.is_empty() {
        println!("No matching saved login records.");
    } else {
        for result in &results {
            if let Some(error) = result.get("error") {
                eprintln!(
                    "{}: {}",
                    result["id"].as_str().unwrap_or(""),
                    error.as_str().unwrap_or("")
                );
            } else {
                println!(
                    "{} [{}]: {} ({})",
                    result["target"].as_str().unwrap_or(""),
                    result["id"].as_str().unwrap_or(""),
                    action,
                    if result["changed"] == true {
                        "changed"
                    } else {
                        "already complete"
                    }
                );
            }
        }
    }
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

pub(crate) async fn command(args: &[OsString], explicit: Option<&Path>) -> Result<ExitCode> {
    let args = args
        .iter()
        .map(|value| {
            value
                .to_str()
                .ok_or("authentication arguments must be UTF-8")
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let Some((action, rest)) = args.split_first() else {
        return Ok(usage(false));
    };
    if (*action == "--help" || *action == "-h") && rest.is_empty() {
        return Ok(usage(true));
    }
    if matches!(*action, "login" | "logout" | "list" | "forget")
        && matches!(rest, ["--help"] | ["-h"])
    {
        return Ok(usage(true));
    }
    match *action {
        "list" => {
            let json = match rest {
                [] => false,
                ["--json"] => true,
                _ => return Ok(usage(false)),
            };
            let paths = record_paths(&directory()?)?;
            let timestamp = now()?;
            let mut rows = Vec::new();
            let mut failed = false;
            for (id, path) in paths {
                match read(&path) {
                    Ok(Some(saved)) => {
                        let mut item = row(&id, &saved, timestamp);
                        item["label"] = target_label(&saved).into();
                        rows.push(item);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        failed = true;
                        rows.push(serde_json::json!({
                            "id": id, "status": "unreadable", "label": "unreadable record",
                            "error": error.to_string(),
                        }));
                    }
                }
            }
            if json {
                println!("{}", serde_json::to_string(&rows)?);
            } else if rows.is_empty() {
                println!("No saved login records.");
            } else {
                println!("STATUS\tTARGET\tID");
                for row in &rows {
                    println!(
                        "{}\t{}\t{}",
                        row["status"].as_str().unwrap_or(""),
                        row["label"].as_str().unwrap_or(""),
                        row["id"].as_str().unwrap_or("")
                    );
                    if let Some(error) = row["error"].as_str() {
                        eprintln!("{}: {error}", row["id"].as_str().unwrap_or(""));
                    }
                }
            }
            Ok(if failed {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            })
        }
        "logout" | "forget" => modify(action, rest, explicit).await,
        "login" => {
            let mut target = None;
            let mut browser = None;
            let mut json = false;
            for arg in rest {
                match *arg {
                    "--json" if !json => json = true,
                    "--device-code" if browser.is_none() => browser = Some(Browser::DeviceCode),
                    "--mobile" if browser.is_none() => browser = Some(Browser::Mobile),
                    "--browser" if browser.is_none() => browser = Some(Browser::Local),
                    value if !value.starts_with('-') && target.is_none() => target = Some(value),
                    _ => return Ok(usage(false)),
                }
            }
            let Some(target) = target else {
                return Ok(usage(false));
            };
            let (destination, host) = resolve(target, explicit)?;
            if host.lan_token_file.is_some() {
                return Err("this target uses lan_token_file; use the configured target to publish without OAuth login".into());
            }
            let browser = browser.unwrap_or(Browser::Terminal);
            let session = Session::new(&destination, &host, Some(browser)).await?;
            tokio::select! {
                result = session.ensure_authorized(browser) => result?,
                result = crate::shutdown() => {
                    result?;
                    return Ok(ExitCode::from(130));
                }
            }
            let saved = read(&session.path)?.ok_or("login completed without saved credentials")?;
            session.check_generation(Some(&saved))?;
            let id = session
                .path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .ok_or("invalid credential filename")?;
            if json {
                println!("{}", row(id, &saved, now()?));
            } else {
                println!(
                    "Signed in: {}\nAuthorization saved; no publisher started.",
                    target_label(&saved)
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        _ => Ok(usage(false)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = env::temp_dir().join(format!("ssmcp-accounts-{}", random().unwrap()));
            fs::create_dir(&path).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            }
            Self(path)
        }
        fn path(&self) -> PathBuf {
            self.0.join(format!(
                "{}.json",
                credential_key(
                    &Url::parse("https://example.com/tunnel/alice").unwrap(),
                    &Url::parse("https://example.com/").unwrap(),
                )
            ))
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn credentials() -> Saved {
        Saved {
            client_id: "fixture-client".into(),
            access_token: "fixture-access-secret".into(),
            refresh_token: "fixture-refresh-secret".into(),
            expires: now().unwrap() + 600,
            account: Some(Account {
                requests: vec![Url::parse("https://example.com/tunnel/alice").unwrap()],
                resource: Url::parse("https://example.com/tunnel/alice").unwrap(),
                issuer: Url::parse("https://example.com/").unwrap(),
                first_seen_at: 10,
                last_used_at: 20,
                last_login_at: Some(10),
                generation: "fixture-generation".into(),
            }),
            logged_out_at: None,
            consumer_profile: None,
            consumer_identity: None,
        }
    }

    #[test]
    fn identity_includes_user_server_port_and_issuer() {
        let issuer = Url::parse("https://example.com/").unwrap();
        let base = credential_key(
            &Url::parse("https://example.com/tunnel/alice").unwrap(),
            &issuer,
        );
        for resource in [
            "https://example.com/tunnel/bob",
            "https://example.com:444/tunnel/alice",
            "https://other.example/tunnel/alice",
        ] {
            assert_ne!(
                base,
                credential_key(&Url::parse(resource).unwrap(), &issuer)
            );
        }
        assert_ne!(
            base,
            credential_key(
                &Url::parse("https://example.com/tunnel/alice").unwrap(),
                &Url::parse("https://issuer.example/").unwrap()
            )
        );
        assert!(valid_id(&base));
        assert!(!valid_id("../credentials"));
    }

    #[test]
    fn named_consumer_keys_include_scope_full_issuer_resource_and_profile() {
        let resource = Url::parse("https://receiver.example/mcp").unwrap();
        let issuer = Url::parse("https://receiver.example/oidc").unwrap();
        let personal = consumer_key(&resource, &issuer, "personal");
        assert!(valid_fingerprint(&personal));
        assert_ne!(personal, credential_key(&resource, &issuer));
        assert_ne!(personal, consumer_key(&resource, &issuer, "work"));
        assert_ne!(
            personal,
            consumer_key(
                &resource,
                &Url::parse("https://receiver.example/other").unwrap(),
                "personal"
            )
        );
        assert_ne!(
            personal,
            consumer_key(
                &Url::parse("https://receiver.example:444/mcp").unwrap(),
                &issuer,
                "personal"
            )
        );
        assert_ne!(
            personal,
            consumer_key(
                &Url::parse("https://receiver.example/tunnel/personal").unwrap(),
                &issuer,
                "personal"
            )
        );
    }

    #[test]
    fn logout_preserves_history_and_removes_every_secret() {
        let fixture = Fixture::new();
        let path = fixture.path();
        let mut saved = credentials();
        write(&path, &saved).unwrap();
        assert!(clear(&mut saved, 123));
        write(&path, &saved).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        for secret in [
            "fixture-client",
            "fixture-access-secret",
            "fixture-refresh-secret",
            "access_token",
            "refresh_token",
        ] {
            assert!(!text.contains(secret));
        }
        let mut saved = read(&path).unwrap().unwrap();
        assert_eq!(saved.logged_out_at, Some(123));
        assert_eq!(target_label(&saved), "alice@example.com");
        assert!(!clear(&mut saved, 456));
        assert_eq!(saved.logged_out_at, Some(123));
        assert_eq!(records(&fixture.0).unwrap().len(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn list_output_contains_no_credentials_and_distinguishes_refresh() {
        let saved = credentials();
        let row = row("test-id", &saved, saved.expires);
        assert_eq!(row["status"], "refresh_required");
        assert_eq!(row["credential_present"], true);
        assert_eq!(row["targets"][0]["target"], "alice@example.com");
        assert!(!row.to_string().contains("fixture-access-secret"));
        assert!(!row.to_string().contains("fixture-refresh-secret"));
        assert!(!row.to_string().contains("fixture-client"));
        assert!(selection(&["--all", "alice@example.com"]).is_none());
    }

    #[test]
    fn legacy_records_remain_readable_and_partial_records_fail_closed() {
        let fixture = Fixture::new();
        let path = fixture.path();
        let mut legacy = credentials();
        legacy.account = None;
        write(&path, &legacy).unwrap();
        let saved = read(&path).unwrap().unwrap();
        assert!(saved.active());
        assert!(saved.account.is_none());
        assert_eq!(row("id", &saved, 0)["legacy"], true);
        legacy.refresh_token.clear();
        write(&path, &legacy).unwrap();
        assert!(read(&path).is_err());
    }

    #[tokio::test]
    async fn logout_lock_serializes_refresh_without_replacing_the_lock_inode() {
        let fixture = Fixture::new();
        let path = fixture.path();
        write(&path, &credentials()).unwrap();
        let held = lock(&path, Duration::from_secs(1)).await.unwrap();
        assert!(lock(&path, Duration::from_millis(20)).await.is_err());
        let before = fs::metadata(path.with_extension("lock")).unwrap();
        drop(held);
        let _held = lock(&path, Duration::from_secs(1)).await.unwrap();
        let mut saved = read(&path).unwrap().unwrap();
        clear(&mut saved, 200);
        write(&path, &saved).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(
                before.ino(),
                fs::metadata(path.with_extension("lock")).unwrap().ino()
            );
        }
        #[cfg(not(unix))]
        let _ = before;
    }

    #[test]
    fn meter_owner_profile_never_loads_plain_oauth_or_mismatched_saved_client() {
        let fixture = Fixture::new();
        let ordinary = fixture.0.join("oauth");
        prepare_private_directory(&ordinary).unwrap();
        let input = fixture.0.join("owner-demo.toml");
        fs::write(
            &input,
            r#"
            issuer = "https://example.com/"
            publisher_client = "fixture-publisher"
            consumer_client = "fixture-consumer"
            consumer_callback_port = 45124
        "#,
        )
        .unwrap();
        let registered = credentials();
        let ordinary_record = ordinary.join("ordinary.json");
        write(&ordinary_record, &registered).unwrap();
        let before = fs::read(&ordinary_record).unwrap();
        let session = Session {
            prompt: None,
            #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
            android_capabilities: None,
            tls: Arc::new(
                tunnel::client_tls(
                    &crate::config::Config::parse(Path::new("config.toml"), "")
                        .unwrap()
                        .resolve_publisher(Path::new("config.toml"), "alice@example.com")
                        .unwrap()
                        .1,
                )
                .unwrap(),
            ),
            trust: Store::at(fixture.0.clone()).unwrap(),
            issuer: Url::parse("https://example.com/").unwrap(),
            resource: Url::parse("https://example.com/tunnel/alice").unwrap(),
            requested: Url::parse("https://example.com/tunnel/alice").unwrap(),
            name: None,
            path: ordinary_record.clone(),
            lan_token_file: None,
            device_name: None,
            scope: "publish",
            consumer_profile: None,
            tunnel_connect: None,
            terminal_profile: None,
            generation: Mutex::new(None),
        }
        .with_meter_owner_profile(&input, "alice@example.com")
        .unwrap();
        assert!(
            session
                .path
                .starts_with(fixture.0.join("owner-terminal-v1").join("publish"))
        );
        assert!(session.load(None).unwrap().is_none());
        write(&session.path, &registered).unwrap();
        assert!(
            session
                .load(None)
                .err()
                .unwrap()
                .to_string()
                .contains("does not match")
        );
        let mut expected = registered;
        expected.client_id = "fixture-publisher".into();
        write(&session.path, &expected).unwrap();
        assert!(session.load(None).unwrap().is_some());
        assert_eq!(fs::read(ordinary_record).unwrap(), before);
    }

    #[test]
    fn bound_generation_rejects_logout_forget_and_relogin() {
        let fixture = Fixture::new();
        let saved = credentials();
        let session = Session {
            prompt: None,
            #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
            android_capabilities: None,
            tls: Arc::new(
                tunnel::client_tls(
                    &crate::config::Config::parse(Path::new("config.toml"), "")
                        .unwrap()
                        .resolve_publisher(Path::new("config.toml"), "alice@example.com")
                        .unwrap()
                        .1,
                )
                .unwrap(),
            ),
            trust: Store::at(fixture.0.clone()).unwrap(),
            issuer: Url::parse("https://example.com/").unwrap(),
            resource: Url::parse("https://example.com/tunnel/alice").unwrap(),
            requested: Url::parse("https://example.com/tunnel/alice").unwrap(),
            name: None,
            path: fixture.path(),
            lan_token_file: None,
            device_name: None,
            scope: "publish",
            consumer_profile: None,
            tunnel_connect: None,
            terminal_profile: None,
            generation: Mutex::new(None),
        };
        session.bind(&saved).unwrap();
        assert!(session.check_generation(Some(&saved)).is_ok());
        assert!(
            session
                .check_generation(None)
                .unwrap_err()
                .is::<LoggedOut>()
        );
        let mut logged_out = credentials();
        clear(&mut logged_out, 200);
        assert!(
            session
                .check_generation(Some(&logged_out))
                .unwrap_err()
                .is::<LoggedOut>()
        );
        let mut relogged = credentials();
        relogged.account.as_mut().unwrap().generation = "replacement-generation".into();
        assert!(
            session
                .check_generation(Some(&relogged))
                .unwrap_err()
                .is::<LoggedOut>()
        );
    }
}
