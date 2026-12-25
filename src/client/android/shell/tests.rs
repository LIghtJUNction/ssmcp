use super::*;
use std::os::{
    fd::AsRawFd,
    unix::{fs::symlink, net::UnixDatagram},
};

#[test]
fn matches_exact_arguments_only_and_deny_wins() {
    let mut policy =
        Policy::parse("path='/system/bin'\nauth='device'\nnopasswd=[['/system/bin/id','-u']]")
            .unwrap();
    let exact = ["/system/bin/id".into(), "-u".into()];
    assert_eq!(policy.decision(&exact).unwrap(), None);
    for argv in [
        vec!["/system/bin/id".into()],
        vec!["/system/bin/id".into(), "-u".into(), "root".into()],
        vec!["/system/bin/id".into(), "-u;id".into()],
        vec!["/vendor/bin/id".into(), "-u".into()],
    ] {
        assert_eq!(policy.decision(&argv).unwrap(), Some("device"));
    }
    policy.auth = Auth::Deny;
    assert!(policy.decision(&exact).is_err());
}

#[test]
fn rejects_bad_rules_without_changing_an_existing_policy() {
    let state = std::env::temp_dir().join(nonce().unwrap());
    fs::create_dir(&state).unwrap();
    let ok = "path='/a:/b'\nauth='credential'\n";
    save_config(&state, ok).unwrap();
    for bad in [
        "path='/a'",
        "path=':/a'\nauth='none'",
        "path='/a:.'\nauth='none'",
        "path='/a'\nauth='off'",
        "path='/a'\nauth='none'\nunknown=1",
        "path='/a'\nauth='device'\nnopasswd=[['id']]",
        "path='/a'\nauth='device'\nnopasswd=[['/system/bin/../id']]",
        "path='/a'\nauth='device'\nnopasswd=[['/data/local/tmp/id']]",
    ] {
        assert!(save_config(&state, bad).is_err(), "{bad}");
        assert_eq!(read_config(&state).unwrap(), ok);
    }
    fs::rename(state.join("shell.toml"), state.join("copy")).unwrap();
    assert!(Policy::load(&state).is_err());
    symlink(state.join("copy"), state.join("shell.toml")).unwrap();
    assert!(Policy::load(&state).is_err());
    fs::remove_dir_all(state).unwrap();
}

#[tokio::test]
async fn sudo_streams_and_exit_codes_stay_with_each_request() {
    let (server, child) = UnixDatagram::pair().unwrap();
    server.set_nonblocking(true).unwrap();
    let server = tokio::net::UnixDatagram::from_std(server).unwrap();
    let null = fs::File::open("/dev/null").unwrap();
    let n = null.as_raw_fd();
    let mut clients = vec![];
    for i in 0..8 {
        let (client, reply) = UnixDatagram::pair().unwrap();
        ipc::send(child.as_raw_fd(), &[i], [n, n, n, reply.as_raw_fd()]).unwrap();
        clients.push(client);
    }
    let mut data = [0; 32];
    let mut replies = vec![];
    for _ in 0..8 {
        let (len, [_, _, _, reply]) = ipc::next(&server, &mut data).await.unwrap();
        assert_eq!(len, 1);
        replies.push((data[0], reply));
    }
    for (code, reply) in replies.into_iter().rev() {
        ipc::reply(reply, code, "");
    }
    for (i, client) in clients.iter().enumerate() {
        client
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        assert_eq!(client.recv(&mut data).unwrap(), 1);
        assert_eq!(data[0], i as u8);
    }
}

#[test]
fn sudo_scratch_preserves_live_directories_and_unrelated_state() {
    let state = std::env::temp_dir().join(nonce().unwrap());
    fs::DirBuilder::new().mode(0o700).create(&state).unwrap();
    let run = state.join("run");
    let first = session::Scratch::new(&state).unwrap();
    assert_eq!(first.path.metadata().unwrap().mode() & 0o777, 0o700);
    fs::write(first.path.join("in-progress"), b"active").unwrap();
    let keep = run.join("sudo-custom");
    fs::create_dir(&keep).unwrap();
    let link = run.join(format!("sudo-{}", nonce().unwrap()));
    symlink(&keep, &link).unwrap();
    let orphan = run.join(format!("sudo-{}", nonce().unwrap()));
    fs::DirBuilder::new().mode(0o700).create(&orphan).unwrap();
    fs::write(orphan.join("partial"), b"data").unwrap();
    symlink(&keep, orphan.join("link")).unwrap();
    let second = session::Scratch::new(&state).unwrap();
    assert_ne!(first.path, second.path);
    assert!(first.path.join("in-progress").exists());
    assert!(!orphan.exists());
    drop(first);
    drop(second);
    assert!(link.is_symlink() && keep.is_dir());
    assert_eq!(run.read_dir().unwrap().count(), 2);
    fs::remove_dir_all(&run).unwrap();
    symlink(&state, &run).unwrap();
    assert!(session::Scratch::new(&state).is_err());
    fs::remove_dir_all(state).unwrap();
}

// Run this test explicitly under unshare --map-auto --map-root-user. The
// child test executable stands in for the sudo multicall entry point.
#[tokio::test]
#[ignore = "requires a Linux user namespace mapping UID 9999"]
async fn shell_identity_and_sudo() {
    use std::{env, os::unix::fs::PermissionsExt, process::ExitCode};
    if env::var_os("SSMCP_SUDO_FD").is_some() {
        let argv: Vec<String> = serde_json::from_str(&env::var("TEST_ARGS").unwrap()).unwrap();
        let expected = env::var("TEST_CODE").unwrap().parse::<u8>().unwrap();
        assert_eq!(sudo(argv).unwrap(), ExitCode::from(expected));
        return;
    }
    let dir = env::temp_dir().join(nonce().unwrap());
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o711)).unwrap();
    let probe = dir.join("probe");
    fs::copy(env::current_exe().unwrap(), &probe).unwrap();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o555)).unwrap();
    let root = dir.join("state");
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    let policy = "path='/usr/bin:/bin'\nauth='none'\n";
    save_config(&root, policy).unwrap();
    let mut command = Command::new("/bin/bash");
    let launch = session::configure(
        &mut command,
        root.clone(),
        &Policy::load(&root).unwrap(),
        true,
    )
    .unwrap()
    .unwrap();
    let home = dir.join("home");
    fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
    std::os::unix::fs::chown(&home, Some(9999), Some(9999)).unwrap();
    let child = command.process_group(0).current_dir(&home)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .args(["-ec",r#"
            test "$(id -u)" = 9999
            test "$(id -G)" = "9999 3003"
            test ! -r ../state/shell.toml
            test "$TMP" = "$TMPDIR" && test "$TEMP" = "$TMPDIR"
            test "$XDG_CACHE_HOME" = "$HOME/.cache"
            test "$XDG_CONFIG_HOME" = "$HOME/.config"
            test "$XDG_STATE_HOME" = "$HOME/.local/state"
            test "$XDG_DATA_HOME" = "$HOME/.local/share"
            test "$(umask)" = 0077
            for sub in .config .cache .local .local/bin .local/share .local/state; do
                test "$(stat -c %u:%a "$sub")" = 9999:700
            done
            test "$PATH" = /usr/bin:/bin
            grep -Eq '^NoNewPrivs:[[:space:]]+1' /proc/self/status
            grep -Eq '^CapEff:[[:space:]]+0+$' /proc/self/status
            run() {
                TEST_ARGS="$1" TEST_CODE="$2" ../probe --ignored --exact client::android::shell::tests::shell_identity_and_sudo --nocapture
            }
            run '["/usr/bin/id","-u"]' 0
            run '["/bin/bash","-ec","test -d \"$TMPDIR\" && test \"$TEMP\" = \"$TMPDIR\" && test \"$TMP\" = \"$TMPDIR\" || exit 99; echo partial > \"$TMPDIR/work\"; exit 13"]' 13
            printf "stream-test\n" | run '["/usr/bin/cat"]' 0
            run '["/bin/bash","-c","echo stderr-test >&2; exit 17"]' 17
            test "$(id -u)" = 9999
        "#]).spawn().unwrap();
    let _broker = launch.start(child.id().unwrap());
    let out = tokio::time::timeout(Duration::from_secs(10), child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(root.join("run").read_dir().unwrap().count(), 0);
    fs::remove_dir_all(dir).unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success()
            && stdout.lines().any(|s| s == "0")
            && stdout.contains("stream-test")
            && stderr.contains("stderr-test"),
        "{stdout}\n{stderr}"
    );
}

#[test]
fn su_argument_parsing_supports_common_android_and_posix_forms() {
    let parse =
        |args: &[&str]| session::parse_su_args(args.iter().map(|s| (*s).to_owned()).collect());
    assert_eq!(parse(&[]).unwrap(), (false, vec!["sh".into()]));
    assert_eq!(parse(&["-"]).unwrap(), (false, vec!["sh".into()]));
    assert_eq!(parse(&["0"]).unwrap(), (false, vec!["sh".into()]));
    assert_eq!(parse(&["root"]).unwrap(), (false, vec!["sh".into()]));
    assert_eq!(
        parse(&["-c", "id -u"]).unwrap(),
        (false, vec!["sh".into(), "-c".into(), "id -u".into()])
    );
    assert_eq!(
        parse(&["-c", "id", "-u"]).unwrap(),
        (false, vec!["sh".into(), "-c".into(), "id -u".into()])
    );
    assert_eq!(
        parse(&["-n", "-mm", "-c", "ls /data/adb"]).unwrap(),
        (true, vec!["sh".into(), "-c".into(), "ls /data/adb".into()])
    );
    assert_eq!(
        parse(&["-M", "-p", "-l", "root", "-c", "id"]).unwrap(),
        (false, vec!["sh".into(), "-c".into(), "id".into()])
    );
    assert_eq!(
        parse(&["-s", "/data/local/ssmcp/bin/bash", "-c", "echo hi"]).unwrap(),
        (
            false,
            vec![
                "/data/local/ssmcp/bin/bash".into(),
                "-c".into(),
                "echo hi".into()
            ]
        )
    );
    assert_eq!(
        parse(&["--shell=bash", "--command=id -u"]).unwrap(),
        (false, vec!["bash".into(), "-c".into(), "id -u".into()])
    );
    assert_eq!(
        parse(&["0", "sh", "-c", "id"]).unwrap(),
        (false, vec!["sh".into(), "-c".into(), "id".into()])
    );
    assert_eq!(
        parse(&["--", "id", "-u"]).unwrap(),
        (false, vec!["id".into(), "-u".into()])
    );
    assert!(parse(&["nobody", "-c", "id"]).is_err());
    assert!(parse(&["2000"]).is_err());
    assert!(parse(&["-c"]).is_err());
    assert!(parse(&["-s"]).is_err());
    assert!(parse(&["-z", "id"]).is_err());
}

#[test]
fn verifier_is_only_needed_for_interactive_policies() {
    let root = std::env::temp_dir().join(nonce().unwrap());
    fs::create_dir(&root).unwrap();
    for auth in ["none", "deny", "device", "biometric", "credential"] {
        let cfg = format!("path='/system/bin'\nauth='{auth}'\n");
        save_config(&root, &cfg).unwrap();
        assert_eq!(needs_verifier(&root), !matches!(auth, "none" | "deny"));
    }
    fs::remove_dir_all(root).unwrap();
}
