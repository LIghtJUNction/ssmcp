use std::{
    env,
    fs::{self, OpenOptions},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

use super::{Config, SYSTEM_PATH, sources::Snapshot};
use crate::Result;

const SNAPSHOT_NAME: &str = "config.json";

/// Freeze the private system configuration before switching to the service user.
pub(crate) fn prepare() -> Result<()> {
    let directory = runtime_directory()?.ok_or("missing systemd runtime directory")?;
    prepare_at(Path::new(SYSTEM_PATH), &directory)
}

pub(crate) fn read() -> Result<Snapshot> {
    let directory = runtime_directory()?;
    let credentials = env::var_os("CREDENTIALS_DIRECTORY").map(PathBuf::from);
    read_from(directory.as_deref(), credentials.as_deref())
}

fn runtime_directory() -> Result<Option<PathBuf>> {
    let Some(directory) = env::var_os("RUNTIME_DIRECTORY") else {
        return Ok(None);
    };
    let directory = PathBuf::from(directory);
    if !directory.is_absolute() {
        return Err("systemd runtime directory must be an absolute path".into());
    }
    Ok(Some(directory))
}

fn private_directory(directory: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(directory)
        .map_err(|error| format!("{}: {error}", directory.display()))?;
    if !metadata.is_dir() || metadata.permissions().mode() & 0o777 != 0o700 {
        return Err(format!(
            "{}: system configuration snapshots require a private 0700 directory",
            directory.display()
        )
        .into());
    }
    Ok(())
}

fn prepare_at(path: &Path, directory: &Path) -> Result<()> {
    private_directory(directory)?;
    let snapshot = Snapshot::read(path)?;
    // Validate syntax and cross-file references without evaluating imports or commands.
    Config::parse_snapshot(path, &snapshot)?;

    let mut nonce = [0; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce)
        .map_err(|_| "cannot create a system configuration snapshot name")?;
    let temporary = directory.join(format!(
        ".config-{}.tmp",
        data_encoding::HEXLOWER.encode(&nonce)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(&temporary)?;
    let result = (|| -> Result<()> {
        serde_json::to_writer(&mut file, &snapshot)?;
        // The root preparer and DynamicUser differ. The containing 0700 directory
        // keeps the snapshot private; an explicit mode also handles a root umask of 077.
        file.set_permissions(fs::Permissions::from_mode(0o644))?;
        file.sync_all()?;
        fs::rename(&temporary, directory.join(SNAPSHOT_NAME))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn read_from(directory: Option<&Path>, credentials: Option<&Path>) -> Result<Snapshot> {
    if let Some(directory) = directory {
        private_directory(directory)?;
        let path = directory.join(SNAPSHOT_NAME);
        let file = fs::File::open(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        return serde_json::from_reader(file)
            .map_err(|error| format!("{}: {error}", path.display()).into());
    }

    // Keep installed units using the previous LoadCredential contract working.
    let path = credentials
        .ok_or("missing systemd configuration snapshot or credentials directory")?
        .join("config.toml");
    let contents =
        fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(Snapshot {
        contents,
        fragments: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let mut nonce = [0; 16];
            ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce).unwrap();
            let directory = env::temp_dir().join(format!(
                "ssmcp-system-config-{}-{}",
                std::process::id(),
                data_encoding::HEXLOWER.encode(&nonce)
            ));
            fs::create_dir(&directory).unwrap();
            fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
            Self(directory)
        }

        fn directory(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(&path).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            path
        }

        fn config(&self) -> PathBuf {
            let path = self.0.join("config.toml");
            fs::write(&path, "[background]\ntarget = 'alice@example.com'\n").unwrap();
            path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn snapshot_freezes_only_direct_fragments_without_loading_imports() {
        let fixture = Fixture::new();
        let path = fixture.config();
        fs::write(
            &path,
            "[background]\ntarget = 'alice@example.com'\n\
             [[imports]]\npath = 'missing.json'\nprefix = '/vendor'\n",
        )
        .unwrap();
        let dropins = fixture.directory("config.d");
        fixture.directory("config.d/disabled");
        fs::write(
            dropins.join("20-omega.toml"),
            "[mounts]\n'/omega' = 'meta'\n",
        )
        .unwrap();
        fs::write(
            dropins.join("10-alpha.toml"),
            "[mounts]\n'/alpha' = 'meta'\n",
        )
        .unwrap();
        for ignored in ["disabled/bad.toml", ".draft.toml", "old.toml.disabled"] {
            fs::write(dropins.join(ignored), "invalid = [").unwrap();
        }
        let runtime = fixture.directory("runtime");
        let expected = Snapshot::read(&path).unwrap();
        assert_eq!(expected.fragments.len(), 2);

        prepare_at(&path, &runtime).unwrap();
        fs::write(&path, "invalid = [").unwrap();
        fs::remove_file(dropins.join("10-alpha.toml")).unwrap();

        assert_eq!(read_from(Some(&runtime), None).unwrap(), expected);
        assert_eq!(
            fs::metadata(runtime.join(SNAPSHOT_NAME))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o644
        );
    }

    #[test]
    fn rejected_configuration_keeps_the_previous_snapshot() {
        let fixture = Fixture::new();
        let path = fixture.config();
        let runtime = fixture.directory("runtime");
        prepare_at(&path, &runtime).unwrap();
        let original = fs::read(runtime.join(SNAPSHOT_NAME)).unwrap();
        let dropins = fixture.directory("config.d");
        fs::write(
            dropins.join("duplicate.toml"),
            "[background]\ntarget = 'bob@example.com'\n",
        )
        .unwrap();

        assert!(prepare_at(&path, &runtime).is_err());
        assert_eq!(fs::read(runtime.join(SNAPSHOT_NAME)).unwrap(), original);
        assert_eq!(fs::read_dir(&runtime).unwrap().count(), 1);
    }

    #[test]
    fn snapshot_replacement_does_not_follow_the_destination_symlink() {
        let fixture = Fixture::new();
        let path = fixture.config();
        let runtime = fixture.directory("runtime");
        let unrelated = fixture.0.join("unrelated");
        fs::write(&unrelated, "preserve").unwrap();
        symlink(&unrelated, runtime.join(SNAPSHOT_NAME)).unwrap();

        prepare_at(&path, &runtime).unwrap();

        assert_eq!(fs::read_to_string(&unrelated).unwrap(), "preserve");
        assert!(!runtime.join(SNAPSHOT_NAME).is_symlink());
        assert_eq!(
            read_from(Some(&runtime), None).unwrap().contents,
            fs::read_to_string(path).unwrap()
        );
    }

    #[test]
    fn runtime_directory_must_be_private_and_not_a_symlink() {
        let fixture = Fixture::new();
        let path = fixture.config();
        let runtime = fixture.directory("runtime");
        fs::set_permissions(&runtime, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(prepare_at(&path, &runtime).is_err());
        assert!(read_from(Some(&runtime), None).is_err());
        fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();
        let link = fixture.0.join("runtime-link");
        symlink(&runtime, &link).unwrap();
        assert!(prepare_at(&path, &link).is_err());
    }

    #[test]
    fn old_units_read_only_their_original_main_credential() {
        let fixture = Fixture::new();
        let credentials = fixture.directory("credentials");
        fs::write(
            credentials.join("config.toml"),
            "[background]\ntarget = 'legacy@example.com'\n",
        )
        .unwrap();
        fs::create_dir(credentials.join("config.d")).unwrap();
        fs::write(credentials.join("config.d/bad.toml"), "invalid = [").unwrap();

        let snapshot = read_from(None, Some(&credentials)).unwrap();
        assert!(snapshot.contents.contains("legacy@example.com"));
        assert!(snapshot.fragments.is_empty());

        // A new unit must not silently fall back to stale credentials if its
        // preparer failed or its runtime snapshot is missing.
        let runtime = fixture.directory("runtime");
        assert!(read_from(Some(&runtime), Some(&credentials)).is_err());
    }

    #[test]
    fn failed_publication_removes_the_temporary_snapshot() {
        let fixture = Fixture::new();
        let path = fixture.config();
        let runtime = fixture.directory("runtime");
        fs::create_dir(runtime.join(SNAPSHOT_NAME)).unwrap();

        assert!(prepare_at(&path, &runtime).is_err());
        let remaining: Vec<_> = fs::read_dir(&runtime)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(remaining, vec![std::ffi::OsString::from(SNAPSHOT_NAME)]);
    }
}
