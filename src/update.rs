//! Explicit, offline-safe replacement of the installed native executable.
//! Download validation is shared with the versioned public installers.
use crate::Result;
use std::ffi::OsString;

pub(crate) fn run(component: &str, args: &[OsString]) -> Result<()> {
    #[cfg(target_os = "android")]
    {
        let _ = (component, args);
        return Err("Android: update the complete SSMCP module with Magisk/KernelSU; do not replace its executable alone".into());
    }
    #[cfg(not(target_os = "android"))]
    native::run(component, args)
}

#[cfg(not(target_os = "android"))]
mod native {
    use super::*;
    use ring::rand::{SecureRandom, SystemRandom};
    use std::{
        env, fs,
        fs::{File, OpenOptions},
        path::{Path, PathBuf},
        process::Command,
    };

    const HELP: &str =
        "update [--check | --rollback] [--version vMAJOR.MINOR.PATCH] [--dir DIRECTORY]
Without options, install the latest verified stable release beside this executable.
--check downloads and verifies the candidate without replacing installed files.
--rollback restores the previous binary without a network request.
--version explicitly selects a release (including an intentional downgrade).
--dir explicitly selects an existing installation directory.
Running processes are not restarted; restart services in a maintenance window.
Use the package manager for package-managed installations.";

    #[derive(Default)]
    struct Options {
        check: bool,
        rollback: bool,
        version: Option<String>,
        dir: Option<PathBuf>,
    }

    fn parse(args: &[OsString]) -> Result<Options> {
        let mut options = Options::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--check") if !options.check => options.check = true,
                Some("--rollback") if !options.rollback => options.rollback = true,
                Some("--version") if options.version.is_none() => {
                    let value = args
                        .next()
                        .and_then(|v| v.to_str())
                        .ok_or("--version needs a version")?;
                    version(value.strip_prefix('v').unwrap_or(value))?;
                    options.version =
                        Some(format!("v{}", value.strip_prefix('v').unwrap_or(value)));
                }
                Some("--dir") if options.dir.is_none() => {
                    let value = args
                        .next()
                        .filter(|v| !v.is_empty() && !v.to_string_lossy().starts_with("--"))
                        .ok_or("--dir needs a directory")?;
                    options.dir = Some(PathBuf::from(value));
                }
                _ => {
                    return Err(format!(
                        "unknown or duplicate update option: {}",
                        arg.to_string_lossy()
                    )
                    .into());
                }
            }
        }
        if options.rollback && (options.check || options.version.is_some()) {
            return Err("--rollback cannot be combined with --check or --version".into());
        }
        Ok(options)
    }

    fn version(value: &str) -> Result<[u64; 3]> {
        let mut parts = value.split('.');
        let mut numbers = [0; 3];
        for number in &mut numbers {
            let part = parts.next().ok_or("expected MAJOR.MINOR.PATCH")?;
            if part.is_empty()
                || (part.len() > 1 && part.starts_with('0'))
                || !part.bytes().all(|b| b.is_ascii_digit())
            {
                return Err("expected MAJOR.MINOR.PATCH".into());
            }
            *number = part.parse()?;
        }
        if parts.next().is_some() {
            return Err("expected MAJOR.MINOR.PATCH".into());
        }
        Ok(numbers)
    }

    fn regular(path: &Path) -> Result<bool> {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => {
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if meta.file_attributes() & 0x400 != 0 {
                        return Err(format!("refusing reparse point {}", path.display()).into());
                    }
                }
                Ok(true)
            }
            Ok(_) => Err(format!("refusing non-regular file {}", path.display()).into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    fn executable_version(path: &Path, component: &str) -> Result<[u64; 3]> {
        if !regular(path)? {
            return Err(format!("missing {}", path.display()).into());
        }
        let output = Command::new(path).arg("--version").output()?;
        let stdout = std::str::from_utf8(&output.stdout)?;
        if !output.status.success() {
            return Err(format!("{} --version failed", path.display()).into());
        }
        version(
            stdout
                .trim()
                .strip_prefix(&format!("{component} "))
                .ok_or("unexpected executable identity")?,
        )
    }

    fn label(v: [u64; 3]) -> String {
        format!("{}.{}.{}", v[0], v[1], v[2])
    }

    struct Stage(PathBuf);
    impl Stage {
        fn create(dir: &Path, component: &str) -> Result<Self> {
            let mut random = [0; 16];
            SystemRandom::new()
                .fill(&mut random)
                .map_err(|_| "cannot generate update staging name")?;
            let path = dir.join(format!(
                ".{component}-update-{}",
                data_encoding::HEXLOWER.encode(&random)
            ));
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(&path)?;
            Ok(Self(path))
        }
    }
    impl Drop for Stage {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn copy_sync(src: &Path, dst: &Path) -> Result<()> {
        fs::copy(src, dst)?;
        OpenOptions::new().write(true).open(dst)?.sync_all()?;
        Ok(())
    }

    fn sync_directory(_dir: &Path) -> Result<()> {
        #[cfg(unix)]
        File::open(_dir)?.sync_all()?;
        Ok(())
    }

    fn acquire_lock(path: &Path) -> Result<File> {
        regular(path)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let file = options.open(path)?;
        file.try_lock()
            .map_err(|e| format!("update already running or lock unavailable: {e}"))?;
        Ok(file)
    }

    /// Rust uses verbatim paths for Windows filesystem operations. Windows
    /// PowerShell 5.1's path provider cannot resolve the verbatim drive
    /// prefix, so pass only normal drive/UNC paths to the embedded installer.
    #[cfg(windows)]
    fn powershell_path(path: &Path) -> Result<PathBuf> {
        use std::path::{Component, Prefix};
        let mut parts = path.components();
        let mut normalized = match parts.next() {
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::VerbatimDisk(drive) => PathBuf::from(format!("{}:\\", char::from(drive))),
                Prefix::VerbatimUNC(server, share) => {
                    let mut unc = OsString::from(r"\\");
                    unc.push(server);
                    unc.push(r"\");
                    unc.push(share);
                    PathBuf::from(unc)
                }
                Prefix::Disk(_) | Prefix::UNC(_, _) => return Ok(path.to_owned()),
                _ => return Err("unsupported Windows device path for the installer".into()),
            },
            _ => return Err("expected an absolute Windows installer path".into()),
        };
        for part in parts {
            match part {
                Component::RootDir => {}
                Component::Normal(name) => normalized.push(name),
                _ => return Err("unexpected component in the canonical installer path".into()),
            }
        }
        Ok(normalized)
    }

    fn download(stage: &Path, component: &str, release: &str) -> Result<PathBuf> {
        #[cfg(unix)]
        let status = {
            let script = stage.join("install.sh");
            fs::write(&script, include_str!("../scripts/install.sh"))?;
            Command::new("/bin/sh")
                .arg(script)
                .args(["--component", component, "--version", release, "--dir"])
                .arg(stage)
                .status()?
        };
        #[cfg(windows)]
        let status = {
            let script = stage.join("install.ps1");
            fs::write(&script, include_str!("../scripts/install.ps1"))?;
            let powershell = env::var_os("SystemRoot").ok_or("SystemRoot is unavailable")?;
            Command::new(
                PathBuf::from(powershell).join("System32/WindowsPowerShell/v1.0/powershell.exe"),
            )
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(powershell_path(&script)?)
            .args([
                "-Component",
                component,
                "-Version",
                release,
                "-NoModifyPath",
                "-InstallDir",
            ])
            .arg(powershell_path(stage)?)
            .status()?
        };
        if !status.success() {
            return Err(
                "verified release installation into staging failed; installed executable untouched"
                    .into(),
            );
        }
        Ok(stage.join(format!("{component}{}", env::consts::EXE_SUFFIX)))
    }

    fn publish(candidate: &Path, installed: &Path, _retired: &Path) -> Result<()> {
        #[cfg(unix)]
        fs::rename(candidate, installed)?;
        #[cfg(windows)]
        {
            // Windows can rename an in-use executable, but cannot overwrite its image.
            // Keep a single retired image and refuse a new replacement until it exits.
            if regular(_retired)? {
                fs::remove_file(_retired).map_err(|e| {
                    format!("previous process still uses {}: {e}", _retired.display())
                })?;
            }
            fs::rename(installed, _retired)?;
            if let Err(error) = fs::rename(candidate, installed) {
                fs::rename(_retired, installed).map_err(|restore| {
                    format!(
                        "publish failed: {error}; restore {} manually: {restore}",
                        _retired.display()
                    )
                })?;
                return Err(error.into());
            }
            let _ = fs::remove_file(_retired);
        }
        Ok(())
    }

    pub(super) fn run(component: &str, args: &[OsString]) -> Result<()> {
        if matches!(args, [arg] if arg == "--help" || arg == "-h") {
            println!("{component} {HELP}");
            return Ok(());
        }
        let options = parse(args)?;
        let explicit_dir = options.dir.is_some();
        let dir = match options.dir {
            Some(dir) => dir,
            None => env::current_exe()?
                .parent()
                .ok_or("executable has no parent directory")?
                .to_path_buf(),
        }
        .canonicalize()?;
        #[cfg(unix)]
        if !explicit_dir
            && (dir == Path::new("/usr/bin") || dir == Path::new("/bin"))
            && !options.check
        {
            return Err("system-managed path: use the package manager, or explicitly pass --dir for a manually managed installation".into());
        }
        #[cfg(not(unix))]
        let _ = explicit_dir;
        let suffix = env::consts::EXE_SUFFIX;
        let installed = dir.join(format!("{component}{suffix}"));
        let backup = dir.join(format!(".{component}-previous{suffix}"));
        let retired = dir.join(format!(".{component}-retired{suffix}"));
        let _lock = acquire_lock(&dir.join(format!(".{component}-update.lock")))?;
        #[cfg(windows)]
        if !regular(&installed)? && regular(&retired)? {
            fs::rename(&retired, &installed)?;
            eprintln!(
                "Recovered interrupted replacement from {}",
                retired.display()
            );
        }
        let current = executable_version(&installed, component)?;
        let stage = Stage::create(&dir, component)?;
        let candidate = if options.rollback {
            executable_version(&backup, component)?;
            let candidate = stage.0.join(format!("{component}{suffix}"));
            copy_sync(&backup, &candidate)?;
            candidate
        } else {
            // Do not inherit SSMCP_VERSION or SSMCP_INSTALL_DIR for the update.
            download(
                &stage.0,
                component,
                options.version.as_deref().unwrap_or("latest"),
            )?
        };
        let proposed = executable_version(&candidate, component)?;
        println!("{component}: {} -> {}", label(current), label(proposed));
        if options.check {
            println!("Candidate verified; no installed executable changed.");
            return Ok(());
        }
        if !options.rollback && options.version.is_none() && proposed < current {
            return Err("latest is older than the installed version; explicitly select --version to downgrade".into());
        }
        if fs::read(&installed)? == fs::read(&candidate)? {
            println!("Already installed; existing rollback preserved.");
            return Ok(());
        }
        #[cfg(windows)]
        if regular(&retired)? {
            fs::remove_file(&retired)
                .map_err(|e| format!("previous process still uses {}: {e}", retired.display()))?;
        }
        // Validate and persist the previous executable before changing the live path.
        let prior_backup = stage.0.join("prior-backup");
        if !options.rollback {
            if regular(&backup)? {
                copy_sync(&backup, &prior_backup)?;
            }
            let saved = stage.0.join("previous");
            copy_sync(&installed, &saved)?;
            fs::rename(saved, &backup)?;
            sync_directory(&dir)?;
        }
        OpenOptions::new()
            .write(true)
            .open(&candidate)?
            .sync_all()?;
        if let Err(error) = publish(&candidate, &installed, &retired) {
            if !options.rollback && prior_backup.exists() {
                fs::rename(&prior_backup, &backup).map_err(|restore| {
                    format!(
                        "publish failed: {error}; previous backup restoration failed: {restore}"
                    )
                })?;
            }
            return Err(error);
        }
        sync_directory(&dir)?;
        println!(
            "Installed {} at {}. Running processes are unchanged; restart when ready. Rollback: {component} update --rollback",
            label(proposed),
            installed.display()
        );
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn stable_versions_and_options() {
            for invalid in ["1", "1.2.3.4", "01.2.3", "1.2.-3", "1.2.3-beta", "1.2.+3"] {
                assert!(version(invalid).is_err());
            }
            assert!(version("1.10.0").unwrap() > version("1.2.99").unwrap());
            let args = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();
            assert!(parse(&args(&["--rollback", "--check"])).is_err());
            assert!(parse(&args(&["--version", "--dir"])).is_err());
            assert!(parse(&args(&["--check", "--check"])).is_err());
            assert!(parse(&args(&["--version", "v1.2.3"])).is_ok());
            assert!(parse(&args(&["--version", "vv1.2.3"])).is_err());
        }
        #[test]
        fn lock_releases_and_stage_cleans() {
            let stage = Stage::create(&env::temp_dir(), "ssmcp-test").unwrap();
            let path = stage.0.clone();
            let lock = path.join("lock");
            let first = acquire_lock(&lock).unwrap();
            assert!(acquire_lock(&lock).is_err());
            drop(first);
            assert!(acquire_lock(&lock).is_ok());
            drop(stage);
            assert!(!path.exists());
        }
        #[cfg(windows)]
        #[test]
        fn powershell_accepts_drive_and_unc_paths() {
            for (input, expected) in [
                (r"\\?\D:\a\ssmcp installed\bin", r"D:\a\ssmcp installed\bin"),
                (r"\\?\UNC\server\share\some dir", r"\\server\share\some dir"),
                (r"C:\ordinary\path", r"C:\ordinary\path"),
                (r"\\server\share\ordinary", r"\\server\share\ordinary"),
            ] {
                assert_eq!(
                    powershell_path(Path::new(input)).unwrap(),
                    PathBuf::from(expected)
                );
            }
            assert!(powershell_path(Path::new(r"\\?\GLOBALROOT\Device")).is_err());
        }
        #[cfg(unix)]
        #[test]
        fn old_open_image_remains_and_rollback_is_atomic() {
            use std::io::Read;
            let stage = Stage::create(&env::temp_dir(), "ssmcp-test").unwrap();
            let installed = stage.0.join("ssmcp");
            let backup = stage.0.join(".ssmcp-previous");
            let candidate = stage.0.join("candidate");
            fs::write(&installed, b"old").unwrap();
            fs::write(&candidate, b"new").unwrap();
            let mut running_image = File::open(&installed).unwrap();
            copy_sync(&installed, &backup).unwrap();
            publish(&candidate, &installed, &stage.0.join("retired")).unwrap();
            assert_eq!(fs::read(&installed).unwrap(), b"new");
            let mut data = Vec::new();
            running_image.read_to_end(&mut data).unwrap();
            assert_eq!(data, b"old");
            copy_sync(&backup, &candidate).unwrap();
            publish(&candidate, &installed, &stage.0.join("retired")).unwrap();
            assert_eq!(fs::read(&installed).unwrap(), b"old");
        }
    }
}
