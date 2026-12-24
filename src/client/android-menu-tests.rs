use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Fixture {
    menu: Arc<Menu>,
    server: tokio::task::JoinHandle<()>,
    remove_state: bool,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
        if self.remove_state {
            let _ = fs::remove_dir_all(&self.menu.status.state);
        }
    }
}

impl Fixture {
    async fn new(state: Option<PathBuf>) -> Self {
        let remove_state = state.is_none();
        let state = state.unwrap_or_else(|| std::env::temp_dir().join(format!("ssmcp-android-trust-{}", nonce().unwrap())));
        fs::create_dir_all(&state).unwrap();
        if remove_state {
            fs::write(state.join("config.toml"), "[mounts]\n").unwrap();
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let menu = Arc::new(Menu {
            status: Status::new(state.clone(), state),
            token: nonce().unwrap(),
            host: listener.local_addr().unwrap().to_string(),
            operation: Arc::new(AsyncMutex::new(())),
            start: Mutex::new(Value::Null),
            relays: Mutex::new(Vec::new()),
        });
        let app = router(menu.clone());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { menu, server, remove_state }
    }

    fn store(&self) -> PathBuf {
        self.menu.status.state.join(".local/state/ssmcp/known_servers.json")
    }

    fn record(&self, key: u8) -> Value {
        let pending = PendingTrust {
            challenge: nonce().unwrap(),
            peer: UntrustedServer {
                authority: "example.test:443".to_owned(),
                fingerprint: format!("SHA256:{}", data_encoding::BASE64_NOPAD.encode(&[key; 32])),
                purpose: "publisher discovery".to_owned(),
            },
        };
        let mut value = pending.value();
        let target = "tester@localhost";
        value["target"] = json!(target);
        let config = Arc::new(read_config_snapshot(&self.menu.status.state.join("config.toml")).unwrap());
        let relay = Relay::attempt(target.to_owned(), config, |_| std::future::pending());
        *relay.phase.lock().unwrap() = Phase::Trust(pending);
        *self.menu.relays.lock().unwrap() = vec![relay];
        value
    }

    async fn request(&self, method: &str, path: &str, body: &str, overrides: &[(&str, Option<&str>)]) -> (u16, String) {
        let mut fields = std::collections::BTreeMap::from([
            ("Host", self.menu.host.clone()),
            ("Origin", format!("http://{}", self.menu.host)),
            ("Authorization", format!("Bearer {}", self.menu.token)),
        ]);
        for (name, value) in overrides {
            match value {
                Some(value) => { fields.insert(name, (*value).to_owned()); }
                None => { fields.remove(name); }
            }
        }
        let mut request = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n", body.len());
        for (name, value) in fields { request.push_str(&format!("{name}: {value}\r\n")); }
        request.push_str("\r\n");
        request.push_str(body);
        let response = timeout(Duration::from_secs(5), async {
            let mut stream = tokio::net::TcpStream::connect(&self.menu.host).await.unwrap();
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut bytes = Vec::new();
            stream.read_to_end(&mut bytes).await.unwrap();
            String::from_utf8(bytes).unwrap()
        }).await.unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, body.to_owned())
    }

    async fn decision(&self, action: &str, peer: &Value) -> (u16, String) {
        self.request("POST", &format!("/trust/{action}"), &decision(peer), &[]).await
    }
}

fn decision(peer: &Value) -> String {
    json!({"challenge": peer["challenge"], "authority": peer["authority"], "fingerprint": peer["fingerprint"]}).to_string()
}

#[tokio::test]
async fn compact_status_skips_log_but_keeps_the_same_relay_state() {
    let fixture = Fixture::new(None).await;
    let peer = fixture.record(1);
    let log = fixture.menu.status.state.join("service.log");
    let contents = "a".repeat(16 * 1024);
    fs::write(&log, &contents).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&log, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(fixture.request("GET", "/status?log=0", "", &[("Authorization", None)]).await.0, 401);
    let (code, full) = fixture.request("GET", "/status", "", &[]).await;
    assert_eq!(code, 200);
    let (code, compact) = fixture.request("GET", "/status?log=0", "", &[]).await;
    assert_eq!(code, 200);
    assert!(full.len() >= compact.len() + contents.len());
    let mut view = serde_json::from_str::<Value>(&full).unwrap();
    assert_eq!(view.as_object_mut().unwrap().remove("log"), Some(Value::String(contents)));
    assert_eq!(view["trust"], peer);
    assert_eq!(view, serde_json::from_str::<Value>(&compact).unwrap());
    fs::set_permissions(&log, fs::Permissions::from_mode(0o644)).unwrap();
    let (code, denied) = fixture.request("GET", "/status", "", &[]).await;
    assert_eq!(code, 200);
    let mut denied = serde_json::from_str::<Value>(&denied).unwrap();
    assert!(denied.get("log").is_none());
    assert_eq!(denied.as_object_mut().unwrap().remove("logError"), Some(json!(true)));
    assert_eq!(denied, view);
}

#[tokio::test]
async fn android_start_requires_a_configured_target() {
    let fixture = Fixture::new(None).await;
    let error = fixture.menu.start_flow().await.unwrap_err();
    assert!(error.is::<MissingPublisher>(), "{error}");
    assert_eq!(fixture.request("POST", "/start", "", &[]).await.0, 202);
    timeout(Duration::from_secs(2), async {
        while fixture.menu.start.lock().unwrap()["key"] == "start_pending" {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }).await.unwrap();
    let (_, body) = fixture.request("GET", "/status", "", &[]).await;
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["start"]["key"], "publisher_missing_target", "{body}");
    assert!(!fixture.menu.status.state.join("supervisor.pid").exists());
    assert!(fixture.menu.relays.lock().unwrap().is_empty());
}

#[tokio::test]
async fn android_trust_requires_local_authenticated_exact_once_decision() {
    let fixture = Fixture::new(None).await;
    let peer = fixture.record(1);
    let body = decision(&peer);
    for headers in [
        vec![("Authorization", None)],
        vec![("Authorization", Some("Bearer wrong"))],
        vec![("Host", Some("example.test"))],
        vec![("Origin", Some("https://example.test"))],
    ] {
        assert_eq!(fixture.request("POST", "/trust/approve", &body, &headers).await.0, 401);
        assert!(!fixture.store().exists());
    }
    assert_eq!(fixture.request("GET", "/status", "", &[("Authorization", None)]).await.0, 401);
    let (status, body) = fixture.request("GET", "/status", "", &[]).await;
    assert_eq!(status, 200);
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["trust"], peer);
    for field in ["challenge", "authority", "fingerprint"] {
        let mut wrong = peer.clone();
        wrong[field] = json!("wrong");
        assert_eq!(fixture.decision("approve", &wrong).await.0, 409);
        assert!(!fixture.store().exists());
    }
    assert_eq!(fixture.request("POST", "/trust/approve", &format!("{{\"unexpected\":true,{}", &decision(&peer)[1..]), &[]).await.0, 400);
    assert_eq!(fixture.request("POST", "/trust/approve", &"x".repeat(2049), &[]).await.0, 413);
    assert_eq!(fixture.request("POST", "/trust/approve", &decision(&peer), &[("Origin", None)]).await.0, 204);
    let bytes = fs::read(fixture.store()).unwrap();
    let known: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(known["servers"]["example.test:443"], peer["fingerprint"]);
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(fs::metadata(fixture.store()).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(fixture.decision("approve", &peer).await.0, 409);
    assert_eq!(fs::read(fixture.store()).unwrap(), bytes);
}

#[tokio::test]
async fn android_trust_rejects_changed_config_and_competing_key() {
    let fixture = Fixture::new(None).await;
    let old = fixture.record(2);
    fs::write(fixture.menu.status.state.join("config.toml"), "[mounts]\n# changed\n").unwrap();
    assert_eq!(fixture.decision("approve", &old).await.0, 409);
    assert!(!fixture.store().exists());
    assert!(fixture.menu.relays.lock().unwrap().is_empty());
    let old = fixture.record(2);
    let current = fixture.record(2);
    assert_eq!(fixture.decision("approve", &old).await.0, 409);
    {
        let _operation = fixture.menu.operation.lock().await;
        assert_eq!(fixture.decision("approve", &current).await.0, 409);
    }
    let store = Store::at(fixture.menu.status.state.join(".local/state/ssmcp")).unwrap();
    store.approve(&UntrustedServer {
        authority: "example.test:443".to_owned(),
        fingerprint: format!("SHA256:{}", data_encoding::BASE64_NOPAD.encode(&[3; 32])),
        purpose: "concurrent explicit trust".to_owned(),
    }).unwrap();
    let bytes = fs::read(fixture.store()).unwrap();
    let (status, body) = fixture.decision("approve", &current).await;
    assert_eq!(status, 409);
    assert!(body.contains("SERVER IDENTITY HAS CHANGED"));
    assert_eq!(fs::read(fixture.store()).unwrap(), bytes);
}

#[tokio::test]
async fn android_trust_cancel_and_menu_edits_discard_observation() {
    let fixture = Fixture::new(None).await;
    let peer = fixture.record(4);
    assert_eq!(fixture.decision("reject", &peer).await.0, 204);
    assert!(!fixture.store().exists());
    assert_eq!(fixture.decision("approve", &peer).await.0, 409);
    let peer = fixture.record(4);
    let config = format!("[mounts]\n# {}\n", "x".repeat(4096));
    assert_eq!(fixture.request("PUT", "/config", &config, &[]).await.0, 200);
    assert_eq!(fixture.decision("approve", &peer).await.0, 409);
    assert!(!fixture.store().exists());
}

#[tokio::test]
async fn android_trust_rejects_added_changed_renamed_or_removed_dropins() {
    for mutation in ["added", "changed", "renamed", "removed"] {
        let fixture = Fixture::new(None).await;
        let fragments = fixture.menu.status.state.join("config.d");
        fs::create_dir(&fragments).unwrap();
        let path = fragments.join("10-plugin.toml");
        let original = "[mounts]\n'/plugin' = 'meta'\n";
        if mutation != "added" {
            fs::write(&path, original).unwrap();
        }
        let peer = fixture.record(5);
        match mutation {
            "added" => fs::write(&path, original).unwrap(),
            "changed" => fs::write(&path, format!("{original}# changed\n")).unwrap(),
            "renamed" => fs::rename(&path, fragments.join("20-plugin.toml")).unwrap(),
            "removed" => fs::remove_file(&path).unwrap(),
            _ => unreachable!(),
        }
        let (status, body) = fixture.decision("approve", &peer).await;
        assert_eq!(status, 409, "{mutation}: {body}");
        assert!(body.contains("trust_stale"), "{mutation}: {body}");
        assert!(!fixture.store().exists());
        assert!(fixture.menu.relays.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn android_menu_protects_shell_policy_and_preserves_relay_login() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new(None).await;
    let state = &fixture.menu.status.state;
    fs::set_permissions(state, fs::Permissions::from_mode(0o700)).unwrap();
    let path = state.join("shell.toml");
    let old = "path = '/system/bin'\nauth = 'none'\nnopasswd = []\n";
    atomic_write(&path, old.as_bytes(), 0o600).unwrap();
    let new = "path = '/system/bin'\nauth = 'device'\nnopasswd = [['/system/bin/id', '-u']]\n";
    let peer = fixture.record(8);
    for headers in [
        [("Authorization", None)],
        [("Authorization", Some("Bearer wrong"))],
        [("Host", Some("example.test"))],
        [("Origin", Some("https://example.test"))],
    ] {
        assert_eq!(fixture.request("GET", "/shell", "", &headers).await.0, 401);
        assert_eq!(fixture.request("PUT", "/shell", new, &headers).await.0, 401);
    }
    assert_eq!(fixture.request("GET", "/shell", "", &[]).await, (200, old.into()));
    assert_eq!(fixture.request("POST", "/shell", new, &[]).await.0, 405);
    {
        let _operation = fixture.menu.operation.lock().await;
        assert_eq!(fixture.request("PUT", "/shell", new, &[]).await.0, 409);
    }
    let invalid = new.replace("device", "unknown");
    assert_eq!(fixture.request("PUT", "/shell", &invalid, &[]).await.0, 400);
    let large = "#".repeat(shell::CONFIG_LIMIT + 1);
    assert_eq!(fixture.request("PUT", "/shell", &large, &[]).await.0, 413);
    assert_eq!(fs::read_to_string(&path).unwrap(), old);
    assert_eq!(fixture.request("PUT", "/shell", new, &[]).await, (200, new.into()));
    assert_eq!(fixture.request("GET", "/shell", "", &[]).await, (200, new.into()));
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(fs::read_to_string(state.join("config.toml")).unwrap(), "[mounts]\n");
    let (code, view) = fixture.request("GET", "/status?log=0", "", &[]).await;
    assert_eq!(code, 200);
    assert_eq!(serde_json::from_str::<Value>(&view).unwrap()["trust"], peer);
    assert!(!view.contains("nopasswd"));
}

#[tokio::test]
async fn android_control_lock_releases_with_inherited_file_description() {
    let fixture = Fixture::new(None).await;
    let state = &fixture.menu.status.state;
    let guard = control_lock(state).unwrap();
    let inherited = guard.0.try_clone().unwrap();

    // Simulate a concurrent fork inheriting the open file description.
    // Keep the duplicate alive when the operation ends.
    assert!(control_lock(state).is_err());
    drop(guard);
    let next = control_lock(state).unwrap();
    assert!(control_lock(state).is_err());
    drop(next);
    drop(inherited);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn android_control_lock_excludes_independent_process_until_guard_drops() {
    let fixture = Fixture::new(None).await;
    let state = &fixture.menu.status.state;
    let guard = control_lock(state).unwrap();
    let inherited = guard.0.try_clone().unwrap();
    // A child retains the description as stdin across exec. An independent
    // flock process must be excluded until the original operation releases it.
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .stdin(Stdio::from(inherited))
        .spawn().unwrap();
    let probe = || std::process::Command::new("flock")
        .args(["-n", "-E", "75"])
        .arg(state.join("control.lock"))
        .arg("true")
        .status();
    let held = probe();
    drop(guard);
    let released = probe();
    let child_still_running = child.try_wait();
    let _ = child.kill();
    child.wait().unwrap();

    assert_eq!(held.unwrap().code(), Some(75));
    assert!(child_still_running.unwrap().is_none());
    assert!(released.unwrap().success());
}

#[tokio::test]
async fn android_menu_validates_dropins_without_expanding_them_into_main() {
    let fixture = Fixture::new(None).await;
    let main = fixture.menu.status.state.join("config.toml");
    let original = fs::read_to_string(&main).unwrap();
    let fragments = fixture.menu.status.state.join("config.d");
    fs::create_dir(&fragments).unwrap();
    let path = fragments.join("10-plugin.toml");
    let plugin = "[mounts]\n'/plugin' = 'meta'\n";
    fs::write(&path, plugin).unwrap();

    let (status, body) = fixture.request("PUT", "/config", plugin, &[]).await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(fs::read_to_string(&main).unwrap(), original);
    assert_eq!(fs::read_to_string(&path).unwrap(), plugin);

    let edited = "# main only\n[mounts]\n'/main' = 'meta'\n";
    let (status, saved) = fixture.request("PUT", "/config", edited, &[]).await;
    assert_eq!(status, 200, "{saved}");
    assert_eq!(fs::read_to_string(&main).unwrap(), saved);
    assert!(saved.contains("'/main'"));
    assert!(!saved.contains("'/plugin'"));
    assert_eq!(fs::read_to_string(&path).unwrap(), plugin);

    fs::write(&path, "[mounts\n").unwrap();
    let (status, body) = fixture.request("PUT", "/config", "[mounts]\n", &[]).await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(fs::read_to_string(&main).unwrap(), saved);
    assert_eq!(fs::read_to_string(&path).unwrap(), "[mounts\n");
}

#[tokio::test]
#[ignore = "requires the controlled TLS peers from tests/magisk-trust.py"]
async fn android_menu_tls_preflight() {
    let state = PathBuf::from(std::env::var_os("SSMCP_ANDROID_TEST_STATE").expect("fixture state"));
    let fixture = Fixture::new(Some(state)).await;
    fixture.menu.prepare_start().unwrap();
    for origin in ["SOURCE", "RELAY"] {
        let status = fixture.wait_for_state(0, "trust").await;
        let peer = &status["trust"];
        assert_eq!(peer["authority"], std::env::var(format!("SSMCP_ANDROID_TEST_{origin}")).unwrap());
        assert_eq!(peer["fingerprint"], std::env::var(format!("SSMCP_ANDROID_TEST_{origin}_KEY")).unwrap());
        assert_eq!(fixture.decision("approve", peer).await.0, 204);
    }
    let known = fs::read(fixture.store()).unwrap();
    if std::env::var_os("SSMCP_ANDROID_TEST_CHANGED").is_some() {
        let status = fixture.wait_for_state(0, "failed").await;
        assert!(status["relays"][0]["detail"].as_str().unwrap().contains("SERVER IDENTITY HAS CHANGED"), "{status}");
        assert!(status["trust"].is_null());
        assert_eq!(fs::read(fixture.store()).unwrap(), known);
    } else {
        fixture.wait_for_state(0, "authorized").await;
        let values: Value = serde_json::from_slice(&known).unwrap();
        assert_eq!(values["servers"].as_object().unwrap().len(), 2);
    }
}

impl Fixture {
    async fn wait_for_state(&self, index: usize, state: &str) -> Value {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let (status, body) = self.request("GET", "/status", "", &[]).await;
            assert_eq!(status, 200);
            let view: Value = serde_json::from_str(&body).unwrap();
            if view["relays"][index]["state"] == state {
                return view;
            }
            assert!(tokio::time::Instant::now() < deadline, "Expected {state} for relay {index}: {view}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

#[tokio::test]
async fn pending_device_code_does_not_block_other_codes_or_trust() {
    let fixture = Fixture::new(None).await;
    let menu = &fixture.menu;
    let snapshot = Arc::new(read_config_snapshot(&menu.status.state.join("config.toml")).unwrap());
    let code = |target: &str, value: &'static str| {
        Relay::attempt(target.into(), snapshot.clone(), move |sender| async move {
            sender.send_replace(Some(DevicePrompt { code: value.into(), url: "https://localhost/oauth/device".into(), expires_at: 1234 }));
            std::future::pending().await
        })
    };
    let trust = Relay::attempt("second@localhost".into(), snapshot.clone(), |_| async {
        Err(UntrustedServer {
            authority: "localhost:443".into(), fingerprint: "SHA256:observed-key".into(), purpose: "publisher discovery".into(),
        }.into())
    });
    *menu.relays.lock().unwrap() = vec![code("first@localhost", "ABCD-1234"), trust, code("third@localhost", "EFGH-5678")];
    let status = fixture.wait_for_state(2, "authorizing").await;
    assert_eq!(status["relays"][0]["prompt"]["code"], "ABCD-1234");
    assert_eq!(status["relays"][2]["prompt"]["code"], "EFGH-5678");
    assert_eq!(status["trust"]["target"], "second@localhost");
    assert_eq!(status["start"]["key"], "start_pending");
    assert_eq!(fixture.decision("reject", &status["trust"]).await.0, 204);
    let request = json!({"target":"first@localhost"}).to_string();
    assert_eq!(fixture.request("POST", "/retry", &request, &[("Authorization", None)]).await.0, 401);
    let unknown = json!({"target":"first@localhost","mode":"invalid"}).to_string();
    assert_eq!(fixture.request("POST", "/retry", &unknown, &[]).await.0, 400);
    let mobile = json!({"target":"first@localhost","mode":"mobile"}).to_string();
    assert_eq!(fixture.request("POST", "/retry", &mobile, &[]).await.0, 409);
    let status = fixture.wait_for_state(0, "authorizing").await;
    assert_eq!(status["relays"][0]["prompt"]["code"], "ABCD-1234");
    assert_eq!(status["relays"][2]["prompt"]["code"], "EFGH-5678");

    assert_eq!(fixture.request("POST", "/retry", &json!({"target":"other@localhost"}).to_string(), &[]).await.0, 409);
    assert_eq!(fixture.request("POST", "/retry", &request, &[]).await.0, 202);
    let status = fixture.wait_for_state(2, "authorizing").await;
    assert!(status["relays"][0]["prompt"].is_null());
    assert!(status["trust"].is_null());
    assert_eq!(status["relays"][1]["state"], "failed");
    assert_eq!(status["relays"][2]["prompt"]["code"], "EFGH-5678");
    menu.cancel_relays().await;
    assert!(!menu.busy());
    assert!(menu.relays.lock().unwrap().is_empty());
}

#[tokio::test]
#[ignore = "requires the three local TLS relays from tests/magisk-trust.py"]
async fn android_menu_three_relays() {
    let state = PathBuf::from(std::env::var_os("SSMCP_ANDROID_TEST_STATE").expect("fixture state"));
    let fixture = Fixture::new(Some(state)).await;
    fixture.menu.prepare_start().unwrap();
    fixture.wait_for_state(0, "authorizing").await;
    fixture.wait_for_state(1, "trust").await;
    let status = fixture.wait_for_state(2, "authorized").await;
    let first = &status["relays"][0]["prompt"];
    assert_eq!(first["code"], "FIRST-1");
    assert!(first["url"].as_str().unwrap().ends_with("/oauth/device?user_code=FIRST-1"));
    assert_eq!(status["trust"]["target"], "second@localhost");
    assert_eq!(fixture.decision("approve", &status["trust"]).await.0, 204);
    let status = fixture.wait_for_state(1, "authorizing").await;
    assert_eq!(status["relays"][0]["prompt"], *first);
    let second = &status["relays"][1]["prompt"];
    assert_eq!(second["code"], "SECOND-1");
    let body = json!({"target":"first@localhost"}).to_string();
    assert_eq!(fixture.request("POST", "/retry", &body, &[]).await.0, 202);
    let status = fixture.wait_for_state(0, "authorizing").await;
    assert_eq!(status["relays"][0]["prompt"]["code"], "FIRST-2");
    assert_eq!(status["relays"][1]["prompt"], *second);
    assert_eq!(status["relays"][2]["state"], "authorized");
    assert!(!status.to_string().contains("fixture-poll-secret"));
    assert_eq!(status["relays"][0]["login_modes"]["mobile"], true);
    assert_eq!(status["relays"][1]["login_modes"]["mobile"], false);
    let denied = json!({"target":"second@localhost","mode":"mobile"}).to_string();
    assert_eq!(fixture.request("POST","/retry",&denied,&[]).await.0,409);
    let mobile = json!({"target":"first@localhost","mode":"mobile"}).to_string();
    assert_eq!(fixture.request("POST","/retry",&mobile,&[]).await.0,202);
    let status = fixture.wait_for_state(0,"authorizing").await;
    assert_eq!(status["relays"][0]["login_mode"],"mobile");
    assert_eq!(status["relays"][0]["prompt"]["code"],"FIRST-3");
    assert_eq!(status["relays"][1]["prompt"],*second);
    let oauth = json!({"target":"first@localhost","mode":"oauth"}).to_string();
    assert_eq!(fixture.request("POST","/retry",&oauth,&[]).await.0,202);
    let status = fixture.wait_for_state(0,"authorizing").await;
    assert_eq!(status["relays"][0]["login_mode"],"oauth");
    assert_eq!(status["relays"][0]["prompt"]["code"],"");
    let url = status["relays"][0]["prompt"]["url"].as_str().unwrap();
    assert!(url.contains("/authorize?") && url.contains("code_challenge_method=S256"));
    assert!(!url.contains("code_verifier") && !status.to_string().contains("fixture-poll-secret"));
    assert_eq!(status["relays"][1]["prompt"],*second);
    assert_eq!(status["relays"][2]["state"],"authorized");
    fixture.menu.cancel_relays().await;
}

#[tokio::test]
async fn app_action_requires_authorized_post_and_excludes_parallel_installers() {
    let fixture = Fixture::new(None).await;
    let lock = fs::File::open(&fixture.menu.status.state).unwrap();
    lock.try_lock().unwrap();
    assert_eq!(fixture.request("GET", "/app", "", &[]).await.0, 405);
    assert_eq!(fixture.request("POST", "/app", "", &[("Authorization", None)]).await.0, 401);
    let (code, body) = fixture.request("POST", "/app", "", &[]).await;
    assert_eq!(code, 409);
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["key"], "app_busy");
}


#[tokio::test]
async fn android_plugin_routes_only_offer_reviewed_presets_and_exact_confirmation() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new(None).await;
    let state = &fixture.menu.status.state;
    let bin = state.join("bin");
    fs::create_dir(&bin).unwrap();
    let executable = bin.join("ssmcp");
    let manifest = serde_json::from_str::<Value>(include_str!("../../plugins/registry.json")).unwrap()["plugins"][0].clone();
    let script = format!(r#"#!/bin/sh
[ "$1" = -F ] && [ "$2" = "{}/config.toml" ] && [ "$3" = plugin ] || exit 1
case "$4" in
list|search) printf '%s\n' '{{"plugins":[]}}' ;;
inspect) [ "$5" = p2mcp ] || exit 1; printf '%s\n' '{}' ;;
config) printf '%s\n' '{{"schema_version":1,"id":"p2mcp","source":"installed","enabled":false,"fields":[]}}' ;;
install-reviewed|enable-reviewed|configure|update-reviewed|disable|remove)
  [ "$5" = p2mcp ] || exit 1
  case "$4" in enable-reviewed|update-reviewed) [ "$7" = --yes ] || exit 1;; configure) [ "$6" = port ] || exit 1;; esac
  printf '%s\n' "$4" >> "{}/plugin-changes"
  printf '%s\n' '{{"changed":true}}' ;;
*) exit 1;;
esac
"#, state.display(), json!({"manifest": manifest,"fingerprint": "a".repeat(64)}), state.display());
    fs::write(&executable, script).unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(fixture.request("GET", "/plugins", "", &[("Authorization", None)]).await.0, 401);
    let (code, body) = fixture.request("GET", "/plugins", "", &[]).await;
    assert_eq!(code, 200);
    let catalog: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(catalog["runtime"]["id"], "ssmcp-unix");
    assert_eq!(catalog["runtime"]["kind"], "android-runtime");
    assert_eq!(catalog["runtime"]["update_method"], "module_manager");
    let req = |id: &str, action: &str, fingerprint: Option<String>| {
        json!({"id":id,"action":action,"fingerprint":fingerprint}).to_string()
    };
    let stale = req("p2mcp", "enable", Some("b".repeat(64)));
    assert_eq!(fixture.request("POST", "/plugins", &stale, &[]).await.0, 409);
    assert_eq!(fixture.request("POST", "/plugins", &req("p2mcp", "install", None), &[]).await.0, 409);
    assert_eq!(fixture.request("POST", "/plugins", &req("../anything", "enable", None), &[]).await.0, 400);
    assert_eq!(fixture.request("POST", "/plugins", &req("ssmcp-unix", "install", None), &[]).await.0, 400);
    assert_eq!(fixture.request("POST", "/plugins", &req("p2mcp", "exec", None), &[]).await.0, 400);
    assert!(!state.join("plugin-changes").exists());
    let valid = req("p2mcp", "install", Some("a".repeat(64)));
    assert_eq!(fixture.request("POST", "/plugins", &valid, &[("Origin", Some("http://wrong"))]).await.0, 401);
    assert_eq!(fixture.request("POST", "/plugins", &valid, &[]).await.0, 200);
    let review = req("p2mcp", "inspect_registry", None);
    let (code, body) = fixture.request("POST", "/plugins", &review, &[]).await;
    assert_eq!(code, 200);
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["manifest"], manifest);
    let port_change = json!({"id":"p2mcp","action":"configure_port","fingerprint":"a".repeat(64),"port":7399}).to_string();
    assert_eq!(fixture.request("POST", "/plugins", &port_change, &[]).await.0, 200);
    let bad_port = json!({"id":"p2mcp","action":"configure_port","fingerprint":"a".repeat(64),"port":0}).to_string();
    assert_eq!(fixture.request("POST", "/plugins", &bad_port, &[]).await.0, 400);
    assert_eq!(fixture.request("POST", "/plugins", &req("p2mcp", "enable", Some("a".repeat(64))), &[]).await.0, 200);
    assert_eq!(fs::read_to_string(state.join("plugin-changes")).unwrap(), "install-reviewed\nconfigure\nenable-reviewed\n");
    fs::remove_file(&executable).unwrap();
    let (code, body) = fixture.request("GET", "/plugins", "", &[]).await;
    assert_eq!(code, 200);
    let catalog: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(catalog["preset_error"], true);
    assert_eq!(catalog["runtime"]["id"], "ssmcp-unix");
}


#[tokio::test]
async fn android_presentation_preferences_are_private_auth_only_and_persist() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let fixture = Fixture::new(None).await;
    let state = &fixture.menu.status.state;
    let path = state.join(UI_PREFS_FILE);
    let config_path = state.join("config.toml");
    let config = fs::read(&config_path).unwrap();
    let (_, body) = fixture.request("GET", "/status", "", &[]).await;
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["ui_preferences"],
        json!({"language":"auto","theme":"system"}));
    let prefs = r#"{"language":"zh-CN","theme":"dark"}"#;
    assert_eq!(fixture.request("PUT", "/ui-preferences", prefs, &[("Authorization", None)]).await.0, 401);
    assert_eq!(fixture.request("PUT", "/ui-preferences", prefs, &[("Origin", Some("http://other.test"))]).await.0, 401);
    assert_eq!(fixture.request("PUT", "/ui-preferences", r#"{"language":"zh-CN","theme":"root"}"#, &[]).await.0, 400);
    assert_eq!(fixture.request("PUT", "/ui-preferences", r#"{"language":"en","theme":"system","auth":"none"}"#, &[]).await.0, 400);
    assert_eq!(fixture.request("PUT", "/ui-preferences", &"x".repeat(513), &[]).await.0, 413);
    assert!(!path.exists());
    symlink(&config_path, &path).unwrap();
    assert_eq!(fixture.request("PUT", "/ui-preferences", prefs, &[]).await.0, 400);
    assert_eq!(fs::read(&config_path).unwrap(),config);
    fs::remove_file(&path).unwrap();
    assert_eq!(fixture.request("PUT", "/ui-preferences", prefs, &[]).await.0, 204);
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    let next = Fixture::new(Some(state.clone())).await;
    let (_, body) = next.request("GET", "/status?log=0", "", &[]).await;
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["ui_preferences"],
        serde_json::from_str::<Value>(prefs).unwrap());
    assert_eq!(fs::read(&config_path).unwrap(),config);
}
