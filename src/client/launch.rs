//! Launch flags are consumed only before the command. A shell command or an
//! editor operand containing "--set" must reach its own parser unchanged.
use std::{
    ffi::OsString,
    io::{self, Read},
    path::{Path, PathBuf},
};

use super::reload::ConfigFile;
use crate::{
    Result,
    config::{self, Config, commands::Overrides, environment::Environment, sources::Snapshot},
};

enum Source {
    File(PathBuf),
    Stdin,
    Inline(String),
}

#[derive(Default)]
pub(super) struct Launch {
    source: Option<Source>,
    overrides: Overrides,
    pub(super) config_windows_shells: bool,
    pub(super) meter_owner_profile: Option<PathBuf>,
    pub(super) windows_shells: Vec<super::windows_shells::Shell>,
}

impl Launch {
    pub(super) fn parse(mut args: &[OsString]) -> Result<(Self, &[OsString])> {
        let mut launch = Self::default();
        while let Some((flag, rest)) = args.split_first() {
            match flag.to_str() {
                Some("-F" | "--config-toml") => {
                    if launch.source.is_some() {
                        return Err(
                            "choose a single configuration source with -F or --config-toml".into(),
                        );
                    }
                    let (value, tail) = rest.split_first().ok_or("missing configuration source")?;
                    launch.source = Some(if flag == "--config-toml" {
                        Source::Inline(value.to_str().ok_or("TOML must be UTF-8")?.to_owned())
                    } else if value == "-" {
                        Source::Stdin
                    } else {
                        Source::File(value.into())
                    });
                    args = tail;
                }
                Some("--meter-owner-profile") => {
                    let (file, tail) = rest
                        .split_first()
                        .ok_or("--meter-owner-profile requires a local file")?;
                    let path = PathBuf::from(file);
                    if !path.is_absolute() || launch.meter_owner_profile.is_some() {
                        return Err(
                            "--meter-owner-profile requires exactly one absolute local path".into(),
                        );
                    }
                    launch.meter_owner_profile = Some(path);
                    args = tail;
                }
                Some("--windows-shell" | "--windows-config-shell") => {
                    let configured = flag == "--windows-config-shell";
                    if !launch.windows_shells.is_empty()
                        && configured != launch.config_windows_shells
                    {
                        return Err(
                            "choose either explicit or configuration-reviewed Windows shells"
                                .into(),
                        );
                    }
                    launch.config_windows_shells = configured;
                    let (value, tail) = rest
                        .split_first()
                        .ok_or("--windows-shell expects cmd or powershell")?;
                    let shell = super::windows_shells::Shell::parse(value)?;
                    if launch.windows_shells.contains(&shell) {
                        return Err("a Windows shell may only be selected once".into());
                    }
                    launch.windows_shells.push(shell);
                    args = tail;
                }
                Some("--set") => {
                    let (value, tail) = rest.split_first().ok_or("--set expects KEY=VALUE")?;
                    launch
                        .overrides
                        .push(value.to_str().ok_or("--set must be UTF-8")?)?;
                    args = tail;
                }
                _ => break,
            }
        }
        Ok((launch, args))
    }

    fn file(&self) -> Option<&Path> {
        match &self.source {
            Some(Source::File(path)) => Some(path),
            _ => None,
        }
    }

    pub(super) fn persistent(&self) -> Result<Option<&Path>> {
        if self.temporary() {
            return Err("temporary configuration applies to publishing, --check-config, local shell and mount only".into());
        }
        Ok(self.file())
    }

    fn memory(&self) -> bool {
        matches!(self.source, Some(Source::Stdin | Source::Inline(_)))
    }

    pub(super) fn temporary(&self) -> bool {
        self.memory() || !self.overrides.is_empty()
    }

    fn read(&self, _publishing: bool) -> Result<(PathBuf, Snapshot)> {
        let (label, contents) = match &self.source {
            Some(Source::Inline(text)) => ("<inline>", text.clone()),
            Some(Source::Stdin) => {
                let mut contents = String::new();
                io::stdin()
                    .lock()
                    .take(config::editor::MAX_CONFIG_BYTES + 1)
                    .read_to_string(&mut contents)?;
                ("<stdin>", contents)
            }
            _ => {
                let (path, contents) = config::read_config(self.file())?;
                #[cfg(target_os = "android")]
                let contents = if _publishing
                    && !self.temporary()
                    && std::env::var_os("SSMCP_ANDROID_MODULE").is_some()
                {
                    super::android::ensure_device_name(&path)?;
                    std::fs::read_to_string(&path)?
                } else {
                    contents
                };
                let snapshot = Snapshot::with_main(&path, &contents)?;
                return Ok((path, snapshot));
            }
        };
        if contents.len() as u64 > config::editor::MAX_CONFIG_BYTES {
            return Err("configuration exceeds 1 MiB".into());
        }
        Ok((
            PathBuf::from(label),
            Snapshot {
                contents,
                fragments: Vec::new(),
            },
        ))
    }

    pub(super) fn check(&self) -> Result<()> {
        let (path, raw) = self.read(false)?;
        let snapshot = self.overrides.apply(&path, &raw)?;
        if self.memory() {
            Config::parse(&path, &snapshot.contents)?;
        } else {
            Config::parse_snapshot(&path, &snapshot)?;
        }
        println!("Configuration valid:");
        for source in snapshot.paths(&path) {
            println!("  {}", source.display());
        }
        let mut dedup = crate::compat::SessionDedup::default();
        for warning in crate::compat::check_config_deprecations(
            &path.display().to_string(),
            &snapshot.contents,
        ) {
            if dedup.should_emit(&warning) {
                eprintln!("{}", warning.format_line());
            }
        }
        for (frag_path, frag_contents) in &snapshot.fragments {
            for warning in crate::compat::check_config_deprecations(
                &frag_path.display().to_string(),
                frag_contents,
            ) {
                if dedup.should_emit(&warning) {
                    eprintln!("{}", warning.format_line());
                }
            }
        }
        Ok(())
    }

    pub(super) fn load(self, publishing: bool) -> Result<(Config, Option<ConfigFile>)> {
        let (path, snapshot) = self.read(publishing)?;
        if self.memory() {
            // Resolve relative paths from the current directory, but never
            // import its ssmcp.env or fragments or schedule disk reloads.
            let effective = self.overrides.apply(&path, &snapshot)?;
            return Ok((
                Config::load_contents(&path, &effective.contents, Environment::default())?,
                None,
            ));
        }
        let config = self.overrides.load_file(&path, &snapshot)?;
        Ok((
            config,
            Some(ConfigFile {
                path,
                snapshot,
                overrides: self.overrides,
                follow_background: false,
            }),
        ))
    }
}
