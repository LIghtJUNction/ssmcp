//! The terminal wizard shares the CLI's file editor, trust store and publisher session.
use super::{
    reload::ConfigFile,
    windows_shells::{self, Shell},
};
use crate::{
    Result,
    config::{self, Mount, MountPlan, editor::setup::Draft},
    publisher_oauth::{Browser, Session},
    tunnel,
};
use std::{
    ffi::OsString,
    io::{self, BufRead, IsTerminal, Read, Write},
    path::Path,
    process::ExitCode,
};

const HELP: &str = "Usage: ssmcp [-F FILE] setup [--lang en|zh-CN]
       ssmcp [-F FILE] --interactive [--lang en|zh-CN]

Sign in to a relay, optionally configure a shell and copy the MCP URL.
English is the default. Use --lang zh-CN for 简体中文.
Requires an interactive terminal. Review changes before saving. Ctrl-C cancels.";

tokio::task_local! { static CHINESE: bool; }

pub(crate) async fn with_locale<F: std::future::Future>(zh: bool, f: F) -> F::Output {
    CHINESE.scope(zh, f).await
}

// Only the setup task localizes the shared trust and authorization prompts.
pub(crate) fn tr<'a>(en: &'a str, zh: &'a str) -> &'a str {
    if CHINESE.try_with(|v| *v).unwrap_or(false) {
        zh
    } else {
        en
    }
}

fn ask(label: &str, default: &str) -> Result<String> {
    eprint!("{label}");
    if !default.is_empty() {
        eprint!(" [{default}]");
    }
    eprint!(" > ");
    io::stderr().flush()?;
    let mut line = String::new();
    io::stdin().lock().take(1025).read_line(&mut line)?;
    if !line.ends_with('\n') || line.len() > 1024 {
        return Err(tr(
            "Input closed or too long. Setup cancelled.",
            "输入已关闭或过长，已取消设置。",
        )
        .into());
    }
    let text = line.trim();
    Ok(if text.is_empty() { default } else { text }.to_owned())
}

fn choose(label: &str, options: &[&str], default: &str) -> Result<String> {
    loop {
        let answer = ask(label, default)?.to_ascii_lowercase();
        if options.contains(&answer.as_str()) {
            return Ok(answer);
        }
        eprintln!("{} {}", tr("Choose one of", "请选择"), options.join(" / "));
    }
}

pub(super) async fn run(args: &[OsString], file: Option<&Path>) -> Result<ExitCode> {
    let lang = match args {
        [arg] if arg == "--help" || arg == "-h" => {
            println!("{HELP}");
            return Ok(ExitCode::SUCCESS);
        }
        [] => None,
        [key, value] if key == "--lang" => match value
            .to_str()
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "en" => Some(false),
            "zh-cn" | "zh" => Some(true),
            _ => {
                eprintln!("{HELP}");
                return Ok(ExitCode::from(2));
            }
        },
        _ => {
            eprintln!("{HELP}");
            return Ok(ExitCode::from(2));
        }
    };
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return Err("Setup needs an interactive terminal. 请在交互式终端中运行。".into());
    }
    let zh = match lang {
        Some(value) => value,
        None => matches!(
            choose(
                "Language / 语言   1 English   2 简体中文",
                &["1", "2", "en", "zh", "zh-cn"],
                "1"
            )?
            .as_str(),
            "2" | "zh" | "zh-cn"
        ),
    };
    CHINESE.scope(zh, guide(file)).await
}

fn relay_input(text: &str) -> Option<(Option<&str>, &str, Option<u16>)> {
    let endpoint = text.strip_prefix("https://");
    let raw = endpoint.unwrap_or(text).trim_end_matches('/');
    let raw = raw.strip_suffix("/mcp").unwrap_or(raw);
    let (user, server) = match raw.split_once('@') {
        Some((u, h)) if endpoint.is_none() && config::valid_name(u) => (Some(u), h),
        Some(_) => return None,
        None => (None, raw),
    };
    let (host, port) = match server.rsplit_once(':') {
        Some((h, p)) if !server.ends_with(']') && p.bytes().all(|c| c.is_ascii_digit()) => {
            (h, Some(p.parse::<u16>().ok().filter(|&p| p != 0)?))
        }
        _ => (server, None),
    };
    if !config::valid_destination(&format!("user@{host}")) {
        return None;
    }
    Some((user, host, port))
}

fn select_relay(draft: &Draft) -> Result<(String, Option<u16>)> {
    let targets = draft.targets();
    if !targets.is_empty() {
        eprintln!("{}", tr("Configured relays", "已有中继"));
        for t in &targets {
            let (dest, h) = draft.config.host(t)?;
            eprintln!("  {t}   ({dest}:{})", h.server_port);
        }
    }
    loop {
        let text = ask(
            tr(
                "Relay domain, user@host[:port] or alias",
                "中继域名、用户名@主机[:端口] 或别名",
            ),
            draft.default_target().unwrap_or(""),
        )?;
        if let Ok((dest, _)) = draft.config.host(&text) {
            return Ok((dest.to_owned(), None));
        }
        if let Some((user, host, port)) = relay_input(&text) {
            let user = match user {
                Some(value) => value.to_owned(),
                None => ask(
                    tr(
                        "Username on this relay (optional; press Enter to skip unless using multiple accounts on this server)",
                        "此中继上的用户名（可选；直接回车跳过，仅同一服务器多账号时必填）",
                    ),
                    "",
                )?,
            };
            if user.is_empty() && config::valid_destination(host) {
                return Ok((host.to_owned(), port));
            }
            if config::valid_name(&user) {
                return Ok((format!("{user}@{host}"), port));
            }
        }
        eprintln!(
            "{}",
            tr(
                "Example: alice@relay.example.com or https://relay.example.com/mcp",
                "示例：alice@relay.example.com 或 https://relay.example.com/mcp"
            )
        );
    }
}

fn device_name() -> Result<String> {
    let local = config::HOSTNAME_PUBLISHER;
    loop {
        let name = ask(
            tr(
                "Device name shown to agents (${HOSTNAME} resolves on this device)",
                "向智能体显示的设备名（${HOSTNAME} 在本机解析）",
            ),
            local,
        )?;
        if config::valid_publisher_setting(&name) {
            return Ok(name);
        }
        eprintln!(
            "{}",
            tr(
                "Use ${HOSTNAME} or 1–64 ASCII letters, digits, dots, underscores or hyphens. Start with a letter, digit or underscore. 'default' is reserved.",
                "请输入 ${HOSTNAME} 或 1–64 位英文字母、数字、点、下划线或连字符，以字母、数字或下划线开头。default 为保留名。"
            )
        );
    }
}

#[derive(Default)]
struct Selection {
    path: Option<String>,
    windows: Vec<Shell>,
    added: bool,
}

fn shells(draft: &mut Draft, dest: &str, plan: &MountPlan) -> Result<Selection> {
    let mut selection = Selection::default();
    let mut choices = vec!["skip"];
    let mut sources = Vec::new();
    if cfg!(any(target_os = "linux", target_os = "android")) {
        for name in ["bash", "zsh", "sh", "fish", "dash", "ksh"] {
            if let Some(source) = [
                "/usr/bin",
                "/bin",
                "/system/bin",
                "/data/data/com.termux/files/usr/bin",
                "/data/local/ssmcp/bin",
            ]
            .iter()
            .map(|dir| Path::new(dir).join(name))
            .find(|p| {
                p.is_file()
                    && config::native::NativeMount::open_auto(p)
                        .is_ok_and(|m| m.info("").is_ok_and(|info| info.mode() & 0o100 != 0))
            }) {
                if let Some(path) = draft.existing_shell(dest, plan, &source)? {
                    eprintln!("{} {path}", tr("Keeping existing shell", "保留已有 Shell"));
                    selection.path = Some(path);
                    return Ok(selection);
                }
                choices.push(name);
                sources.push((name, source));
            }
        }
    } else if cfg!(windows) {
        eprintln!(
            "{}",
            tr(
                "Windows terminals require an owner-only compatible relay and an explicit foreground session. They are not shared file mounts.",
                "Windows 终端需要中继支持仅限所有者的前台会话，不会作为普通文件挂载。"
            )
        );
        for (name, shell) in [("powershell", Shell::PowerShell), ("cmd", Shell::Cmd)] {
            if windows_shells::check_local(&[shell]).is_ok() {
                choices.push(name)
            }
        }
    }
    if choices.len() == 1 {
        eprintln!(
            "{}",
            tr(
                "No supported executable shell on this system. Continue with files and MCP services.",
                "此系统没有可用的受支持 Shell，可继续发布文件和 MCP 服务。"
            )
        );
        return Ok(selection);
    }
    eprintln!(
        "{}",
        tr(
            "Shell access allows arbitrary commands as the publisher, including access outside mounted folders. Existing publishers may reload saved mounts immediately.",
            "Shell 允许以发布进程的身份执行任意命令，包括访问挂载目录以外的数据。运行中的发布进程可能立即加载新挂载。"
        )
    );
    let name = choose(
        &format!("Shell   {}", choices.join(" / ")),
        &choices,
        "skip",
    )?;
    if name == "skip" {
        return Ok(selection);
    }
    if cfg!(windows) {
        let shell = Shell::parse(name.as_ref())?;
        windows_shells::check_target(&[shell], dest, dest, draft.config.host(dest)?.1)?;
        draft.allow_terminal(&name)?;
        selection.windows.push(shell);
    } else {
        let source = sources
            .iter()
            .find(|(n, _)| *n == name)
            .ok_or("shell not found")?
            .1
            .as_path();
        let default = format!("/{name}");
        loop {
            let path = ask(
                tr(
                    "Mount path on this relay only",
                    "仅在当前中继使用的挂载路径",
                ),
                &default,
            )?;
            if !path.strip_prefix('/').is_some_and(config::valid_name)
                || config::reserved_mount(&path)
            {
                eprintln!(
                    "{}",
                    tr(
                        "Use one free path such as /my-shell.",
                        "请使用未占用的单层路径，例如 /my-shell。"
                    )
                );
                continue;
            }
            if plan.routes.contains_key(&path) {
                eprintln!(
                    "{}",
                    tr(
                        "Path already in use. Choose another.",
                        "路径已占用，请另选路径。"
                    )
                );
                continue;
            }
            draft.mount_shell(dest, &path, source.to_str().ok_or("invalid shell path")?)?;
            eprintln!("  {} → {path}  (0100)", source.display());
            selection.path = Some(path);
            break;
        }
    }
    selection.added = true;
    Ok(selection)
}

fn instructions(authority: &str, device: &str, selection: &Selection) {
    let url = format!("https://{authority}{}", tunnel::MCP_ROOT);
    println!("\nMCP Server URL (Streamable HTTP)\n{url}\n");
    println!(
        "{}",
        tr(
            "ChatGPT → Plugins → + → Add custom MCP server. Name it SSMCP, enter a description, paste the URL, select OAuth and review the permissions. Create and install the plugin, then select @SSMCP in a new chat.",
            "ChatGPT → 插件 → + → 添加自定义 MCP 服务器。名称填 SSMCP，填写描述，粘贴上方地址，选择 OAuth 并核对权限。创建并安装插件后，在新对话中选择 @SSMCP。"
        )
    );
    println!(
        "{}",
        tr(
            "Other agents: add a remote Streamable HTTP server with this URL. Authorize the agent separately. Never paste a publisher token into an agent.",
            "其他智能体请选择远程 Streamable HTTP，填入同一地址，单独授权。请勿把发布端令牌粘贴到智能体。"
        )
    );
    println!("\nCodex CLI\n  codex mcp add ssmcp --url {url}\n  codex mcp login ssmcp");
    println!(
        "\n{}",
        tr(
            "Once online, ask the agent to use the MCP shell tool. Use the device name actually listed.",
            "上线后让智能体调用 MCP 的 shell 工具，以实际列出的设备名为准。"
        )
    );
    println!("  ls /_users\n  ls /_users/<owner>/{device}");
    if let Some(path) = &selection.path {
        println!("  exec /_users/<owner>/{device}{path} -- echo SSMCP_OK");
    }
}

fn restart(file: Option<&Path>, dest: &str, selection: &Selection) -> Result<String> {
    let mut cmd = "ssmcp".to_owned();
    if let Some(file) = file {
        let name = file
            .to_str()
            .filter(|s| !s.chars().any(char::is_control))
            .ok_or("invalid config file name")?;
        let quoted = if cfg!(windows) {
            name.replace('\'', "''")
        } else {
            name.replace('\'', "'\\''")
        };
        cmd.push_str(&format!(" -F '{quoted}'"));
    }
    for shell in &selection.windows {
        cmd.push_str(match shell {
            Shell::Cmd => " --windows-config-shell cmd",
            Shell::PowerShell => " --windows-config-shell powershell",
        });
    }
    Ok(format!("{cmd} {dest}"))
}

async fn guide(file: Option<&Path>) -> Result<ExitCode> {
    let path = match file {
        Some(p) => p.to_owned(),
        None => config::default_path()?,
    };
    let mut draft = Draft::open(std::path::absolute(path)?)?;
    eprintln!(
        "\nSSMCP  ·  {}\n  {}",
        tr("1/3  Connect a relay", "1/3  连接中继"),
        draft.path.display()
    );
    let (dest, port) = select_relay(&draft)?;
    let (_, host) = draft.config.host(&dest)?;
    if host.lan_token_file.is_some() {
        return Err(tr(
            "Setup needs an OAuth relay. Use the configured LAN target directly.",
            "向导需要 OAuth 中继。局域网令牌目标请直接使用原有命令。",
        )
        .into());
    }
    let device = match &host.publisher_name {
        Some(name) => name.clone(),
        None => device_name()?,
    };
    let plan = draft.config.mounts_for(&dest, host)?;
    let first = draft.config.background_targets().is_empty();
    draft.relay(&dest, port, &device)?;
    eprintln!(
        "\n{}",
        tr("2/3  Review shell access", "2/3  设置 Shell 权限")
    );
    let selection = shells(&mut draft, &dest, &plan)?;
    let (snapshot, config) = draft.candidate()?;
    let (_, host) = config.host(&dest)?;
    windows_shells::check_config(config.windows_terminal, &selection.windows)?;
    let effective = config.mounts_for(&dest, host)?;
    if !effective.conflicts.is_empty() {
        return Err(tr(
            "Mount conflicts found. Resolve them before setup.",
            "存在挂载冲突，请解决后再运行向导。",
        )
        .into());
    }
    if let Some(path) = &selection.path {
        let route = effective.routes.get(path).ok_or("missing shell route")?;
        if !matches!(route.unrestricted(), Mount::Native(n)
            if !n.is_directory() && n.info("")?.mode() & route.mode() & 0o100 != 0)
        {
            return Err(tr(
                "The selected shell cannot execute.",
                "选定的 Shell 不可执行。",
            )
            .into());
        }
    }
    let browser = match choose(
        tr(
            "Sign-in if needed: 1 automatic (device code first), 2 browser, 3 device code only",
            "需要登录时：1 自动（优先设备码），2 浏览器，3 仅设备码",
        ),
        &["1", "2", "3"],
        "1",
    )?
    .as_str()
    {
        "2" => Browser::Local,
        "3" => Browser::DeviceCode,
        _ => Browser::Terminal,
    };

    let command = restart(file.map(|_| draft.path.as_path()), &dest, &selection)?;
    eprintln!(
        "\n{}",
        tr("3/3  Review before signing in", "3/3  登录前确认")
    );
    if device == config::HOSTNAME_PUBLISHER {
        eprintln!(
            "  {dest}:{}   →   {}",
            host.server_port,
            tr(
                "Device name resolved from hostname when publishing",
                "发布时按本机主机名解析设备名"
            )
        );
    } else {
        eprintln!(
            "  {dest}:{}   →   /_users/<owner>/{device}",
            host.server_port
        );
    }
    if first {
        eprintln!("  background.target = {dest}");
    }
    eprintln!(
        "  {} {}",
        tr("Mounts:", "挂载："),
        effective
            .routes
            .keys()
            .filter(|k| k.as_str() != "/")
            .cloned()
            .collect::<Vec<_>>()
            .join("  ")
    );
    if !selection.windows.is_empty() {
        eprintln!(
            "  {} {command}",
            tr("Foreground command (owner only)", "仅所有者可用的前台命令")
        );
    }
    if selection.added {
        eprintln!(
            "{}",
            tr(
                "You selected shell access. Saving enables the reviewed configuration.",
                "你选择了 Shell 权限，保存后将启用上述配置。"
            )
        );
    }
    if !draft.changed() {
        eprintln!(
            "{}",
            tr(
                "Configuration unchanged. A valid sign-in will be reused.",
                "配置无变化，将复用有效登录。"
            )
        );
    }
    eprintln!(
        "{}",
        tr(
            "Start publishes these mounts in this terminal. If already running, choose option 2. Setup does not install a service.",
            "启动会在本终端发布所列挂载。若已有发布进程，请选仅保存。向导不会安装系统服务。"
        )
    );
    let action = choose(
        tr(
            "1 sign in, save and start   2 sign in and save only   3 cancel",
            "1 登录、保存并启动   2 登录并仅保存   3 取消",
        ),
        &["1", "2", "3"],
        "3",
    )?;
    if action == "3" {
        eprintln!(
            "{}",
            tr("Cancelled. No changes made.", "已取消，未更改配置。")
        );
        return Ok(ExitCode::SUCCESS);
    }
    eprintln!(
        "{}",
        tr(
            "Verify any new TLS fingerprint with the relay operator before typing yes.",
            "首次连接请向中继管理员核对 TLS 指纹，确认无误后输入 yes。"
        )
    );
    let session = tokio::select! {
        result = async {
            let session = Session::new(&dest, host, Some(browser)).await?;
            session.ensure_authorized(browser).await?;
            Ok::<_, crate::Error>(session)
        } => result?,
        result = crate::shutdown() => {
            result?;
            return Ok(ExitCode::from(130));
        },
    };
    let path = draft.path.clone();
    let changed = draft.changed();
    draft.commit(&snapshot)?;
    eprintln!(
        "{}",
        if changed {
            tr("Signed in. Configuration saved.", "已登录并保存配置。")
        } else {
            tr(
                "Signed in. No configuration write needed.",
                "已登录，无需写入配置。",
            )
        }
    );
    instructions(
        session.relay_authority(),
        session.publisher_name().unwrap_or(&device),
        &selection,
    );
    println!(
        "\n{}\n  {command}",
        tr("To publish later", "稍后发布请运行")
    );
    if action == "2" {
        eprintln!(
            "{}",
            tr("No new publisher started.", "没有启动新的发布进程。")
        );
        return Ok(ExitCode::SUCCESS);
    }
    eprintln!(
        "{}",
        tr(
            "Connecting… Keep this terminal open. Ctrl-C stops publishing.",
            "正在连接… 请保持终端打开，按 Ctrl-C 停止发布。"
        )
    );
    let file = ConfigFile {
        path,
        snapshot,
        overrides: Default::default(),
        follow_background: false,
    };
    super::publish_plan(
        &config,
        &dest,
        Some(browser),
        Some(file),
        &selection.windows,
        None,
        Some(session),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_relay_preserves_ports_and_rejects_url_credentials() {
        assert_eq!(
            relay_input("a@host.test:8443"),
            Some((Some("a"), "host.test", Some(8443)))
        );
        assert_eq!(
            relay_input("https://relay.test/mcp"),
            Some((None, "relay.test", None))
        );
        assert_eq!(
            relay_input("https://[::1]:9443/mcp/"),
            Some((None, "[::1]", Some(9443)))
        );
        assert_eq!(relay_input("a@[::1]"), Some((Some("a"), "[::1]", None)));
        for bad in [
            "",
            "http://host",
            "https://user@host",
            "alice:pass@host",
            "a@@host",
            "a@x:0",
            "x:65536",
            "x?token=secret",
            "x/other",
            "a@host:",
            "-host",
            "x#id",
        ] {
            assert_eq!(relay_input(bad), None, "{bad}");
        }
    }

    #[tokio::test]
    async fn english_is_default_and_chinese_is_scoped() {
        assert_eq!(tr("yes", "是"), "yes");
        CHINESE
            .scope(true, async {
                assert_eq!(tr("yes", "是"), "是");
            })
            .await;
        assert_eq!(tr("yes", "是"), "yes");
    }
}
