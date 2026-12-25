use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

pub(super) const RELEASES: &str =
    "https://github.com/LIghtJUNction/ssmcp-android-unix/releases/latest";
const TOOLS: [&str; 4] = ["bash", "busybox", "jq", "rg"];
const LIMIT: u64 = 128 * 1024 * 1024;

#[derive(Clone, Copy)]
struct Owner {
    uid: u32,
    gid: u32,
}

impl Owner {
    fn matches(self, meta: &fs::Metadata) -> bool {
        meta.uid() == self.uid && meta.gid() == self.gid
    }
}

fn dir(path: &Path, owner: Owner) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|meta| meta.is_dir() && owner.matches(&meta) && meta.mode() & 0o7777 == 0o755)
}

fn checked(path: &Path, owner: Owner, modes: &[u32], limit: u64) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || !owner.matches(&meta)
        || meta.nlink() != 1
        || !modes.contains(&(meta.mode() & 0o7777))
        || meta.len() == 0
        || meta.len() > limit
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid runtime file",
        ));
    }
    Ok(file)
}

fn flag(path: &Path) -> bool {
    !matches!(
        fs::symlink_metadata(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound
    )
}

#[derive(Default)]
struct ModuleProp {
    version: Option<String>,
    version_code: Option<String>,
    author: Option<String>,
    description: Option<String>,
}

fn read_prop_field(text: &str, key: &str, limit: usize) -> Option<String> {
    let prefix = format!("{key}=");
    let mut values = text.lines().filter_map(|line| line.strip_prefix(&prefix));
    let value = values.next()?;
    if values.next().is_some()
        || value.is_empty()
        || value.len() > limit
        || value.chars().any(char::is_control)
    {
        return None;
    }
    Some(value.to_owned())
}

// Read only non-secret identity fields. Unknown, duplicate, invalid,
// overlong or unreadable metadata must not yield made-up values.
fn module_prop(module: &Path, id: &str, owner: Owner) -> ModuleProp {
    let Ok(file) = checked(
        &module.join("module.prop"),
        owner,
        &[0o644, 0o600, 0o755, 0o555],
        8192,
    ) else {
        return ModuleProp::default();
    };
    let mut value = String::new();
    if file.take(8193).read_to_string(&mut value).is_err() || value.len() > 8192 {
        return ModuleProp::default();
    }
    let mut ids = value.lines().filter_map(|line| line.strip_prefix("id="));
    if ids.next() != Some(id) || ids.next().is_some() {
        return ModuleProp::default();
    }
    let version = read_prop_field(&value, "version", 64).filter(|v| {
        v.bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-_+".contains(&byte))
    });
    let version_code = read_prop_field(&value, "versionCode", 32)
        .filter(|v| v.bytes().all(|b| b.is_ascii_digit()));
    let author = read_prop_field(&value, "author", 128);
    let description = read_prop_field(&value, "description", 512);
    ModuleProp {
        version,
        version_code,
        author,
        description,
    }
}

fn version(module: &Path, id: &str, owner: Owner) -> Option<String> {
    module_prop(module, id, owner).version
}

fn available_tools(bin: &Path, owner: Owner, modes: &[u32]) -> bool {
    dir(bin, owner)
        && TOOLS
            .iter()
            .all(|name| checked(&bin.join(name), owner, modes, LIMIT).is_ok())
}

fn addon_state(addon: &Path, owner: Owner) -> (&'static str, Option<String>) {
    if !flag(addon) {
        return ("not_installed", None);
    }
    if !dir(addon, owner) {
        return ("invalid", None);
    }
    let version = version(addon, "ssmcp-unix", owner);
    if flag(&addon.join("disable")) || flag(&addon.join("remove")) {
        return ("disabled", version);
    }
    // Keep this check in sync with packaging/magisk/src/ssmcp/shell.sh.
    let api = checked(&addon.join("runtime-api"), owner, &[0o644], 8).and_then(|file| {
        let mut bytes = Vec::new();
        file.take(9).read_to_end(&mut bytes)?;
        Ok(bytes)
    });
    if api.is_ok_and(|bytes| bytes == b"1\n") {
        if version.is_some() && available_tools(&addon.join("bin"), owner, &[0o755, 0o555]) {
            ("ready", version)
        } else {
            ("invalid", version)
        }
    } else {
        ("incompatible", version)
    }
}

fn equal_binary(left: &Path, right: &Path, owner: Owner, source_modes: &[u32]) -> bool {
    let Ok(mut left) = checked(left, owner, &[0o555], LIMIT) else {
        return false;
    };
    let Ok(mut right) = checked(right, owner, source_modes, LIMIT) else {
        return false;
    };
    let (Ok(left_meta), Ok(right_meta)) = (left.metadata(), right.metadata()) else {
        return false;
    };
    if left_meta.len() != right_meta.len() {
        return false;
    }
    let mut a = [0u8; 65536];
    let mut b = [0u8; 65536];
    let mut remaining = left_meta.len();
    while remaining != 0 {
        let n = remaining.min(a.len() as u64) as usize;
        if left.read_exact(&mut a[..n]).is_err()
            || right.read_exact(&mut b[..n]).is_err()
            || a[..n] != b[..n]
        {
            return false;
        }
        remaining -= n as u64;
    }
    // Reject growth during comparison. Nothing is executed.
    matches!(left.read(&mut a[..1]), Ok(0)) && matches!(right.read(&mut b[..1]), Ok(0))
}

fn compare_tools(live: &Path, source: &Path, owner: Owner) -> bool {
    available_tools(source, owner, &[0o755, 0o555])
        && TOOLS
            .iter()
            .all(|name| equal_binary(&live.join(name), &source.join(name), owner, &[0o755, 0o555]))
}

// The runtime companion provides UNIX tools; the root publisher owns the
// protected shell policy. Expose the shape without reading or leaking values
// (exact nopasswd arguments may be sensitive). Existing reviewed editor is
// still the only write path for this security-sensitive configuration.
fn configuration_schema() -> Value {
    json!({
        "owner":"android-root-publisher","runtime":"ssmcp-unix","file":"shell.toml",
        "editor":"android-shell-policy","managed_by":"root-module-action",
        "values_exposed":false,"requires_explicit_review":true,
        "fields":[
            {"key":"path","type":"absolute-directory-list","separator":":"},
            {"key":"auth","type":"enum","values":["none","device","biometric","credential","deny"]},
            {"key":"nopasswd","type":"exact-command-and-arguments-list","sensitive":true}
        ]
    })
}

fn view_at(module: &Path, live: &Path, addon: &Path, owner: Owner) -> Value {
    let core_bin = module.join("bin");
    let core_version = dir(module, owner)
        .then(|| version(module, "ssmcp", owner))
        .flatten();
    let (addon_status, addon_version) = addon_state(addon, owner);
    let live_bin = live.join("bin");
    let live_ok = dir(live, owner) && available_tools(&live_bin, owner, &[0o555]);
    let active = if !live_ok {
        if !flag(live) || !flag(&live_bin) {
            "missing"
        } else {
            "incomplete"
        }
    } else {
        let bundled = core_version.is_some() && compare_tools(&live_bin, &core_bin, owner);
        let companion =
            addon_status == "ready" && compare_tools(&live_bin, &addon.join("bin"), owner);
        match (bundled, companion) {
            (true, true) => "both",
            (true, false) => "bundled",
            (false, true) => "companion",
            (false, false) => "unverified",
        }
    };
    let helpers_match = dir(live, owner)
        && dir(&live_bin, owner)
        && dir(module, owner)
        && dir(&core_bin, owner)
        && equal_binary(
            &live_bin.join("sudo"),
            &core_bin.join("ssmcp"),
            owner,
            &[0o755, 0o555],
        )
        && equal_binary(
            &live_bin.join("su"),
            &core_bin.join("ssmcp"),
            owner,
            &[0o755, 0o555],
        )
        && equal_binary(
            &live_bin.join("ssmcp-doctor"),
            &module.join("ssmcp-doctor"),
            owner,
            &[0o644, 0o755, 0o555],
        );
    let addon_prop = module_prop(addon, "ssmcp-unix", owner);
    let core_prop = module_prop(module, "ssmcp", owner);
    json!({
        "id": "ssmcp-unix",
        "kind": "android-runtime",
        "tools": TOOLS,
        "core_helpers": ["sudo", "su", "ssmcp-doctor"],
        "core_version": core_version,
        "companion_version": addon_version,
        "companion_version_code": addon_prop.version_code,
        "author": addon_prop.author.or(core_prop.author),
        "description": addon_prop.description,
        "companion_status": addon_status,
        "active": active,
        "core_helpers_match": helpers_match,
        "configuration": configuration_schema(),
        "executes_install_scripts": false,
        "release_url": RELEASES,
        "update_method": "module_manager",
    })
}

pub(super) fn view(module: &Path) -> Value {
    let addon = module
        .parent()
        .map(|dir| dir.join("ssmcp-unix"))
        .unwrap_or_else(|| PathBuf::from("/data/adb/modules/ssmcp-unix"));
    view_at(
        module,
        Path::new("/data/local/ssmcp"),
        &addon,
        Owner { uid: 0, gid: 0 },
    )
}

/// CLI discovery shares the same read-only verifier as the Android Action
/// menu. Non-root extensions cannot inspect module-manager private files.
#[cfg(target_os = "android")]
pub(crate) fn cli_view() -> Value {
    // SAFETY: geteuid has no arguments and performs no mutation.
    let root = unsafe { libc::geteuid() } == 0;
    if !root {
        return json!({"supported":true,"platform":"android",
            "runtimes":[{"id":"ssmcp-unix","kind":"android-runtime",
                "status":"unavailable","update_method":"module_manager",
                "configuration":configuration_schema(),"executes_install_scripts":false,
                "release_url":RELEASES}]});
    }
    json!({"supported":true,"platform":"android",
        "runtimes":[view(Path::new("/data/adb/modules/ssmcp"))]})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    struct Fixture {
        root: PathBuf,
        core: PathBuf,
        live: PathBuf,
        addon: PathBuf,
        owner: Owner,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn directory(path: &Path) {
        fs::create_dir_all(path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn file(path: &Path, contents: &[u8], mode: u32) {
        // The deployed tools are read-only; replace the test fixture, not its contents.
        if fs::symlink_metadata(path).is_ok() {
            fs::remove_file(path).unwrap();
        }
        fs::write(path, contents).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "ssmcp-runtime-view-{}",
                super::super::nonce().unwrap()
            ));
            directory(&root);
            let meta = fs::metadata(&root).unwrap();
            let fixture = Self {
                core: root.join("ssmcp"),
                live: root.join("runtime"),
                addon: root.join("ssmcp-unix"),
                owner: Owner {
                    uid: meta.uid(),
                    gid: meta.gid(),
                },
                root,
            };
            for path in [&fixture.core, &fixture.live] {
                directory(path);
                directory(&path.join("bin"));
            }
            file(
                &fixture.core.join("module.prop"),
                b"id=ssmcp\nversion=v0.30.4\n",
                0o755,
            );
            for name in TOOLS {
                file(&fixture.core.join("bin").join(name), name.as_bytes(), 0o755);
                file(&fixture.live.join("bin").join(name), name.as_bytes(), 0o555);
            }
            file(&fixture.core.join("bin/ssmcp"), b"core", 0o755);
            file(&fixture.core.join("ssmcp-doctor"), b"doctor", 0o755);
            file(&fixture.live.join("bin/sudo"), b"core", 0o555);
            file(&fixture.live.join("bin/su"), b"core", 0o555);
            file(&fixture.live.join("bin/ssmcp-doctor"), b"doctor", 0o555);
            fixture
        }

        fn addon(&self, same: bool) {
            directory(&self.addon);
            directory(&self.addon.join("bin"));
            file(
                &self.addon.join("module.prop"),
                b"id=ssmcp-unix\nversion=v1.1.0\n",
                0o644,
            );
            file(&self.addon.join("runtime-api"), b"1\n", 0o644);
            for name in TOOLS {
                let contents = if same {
                    name.as_bytes().to_vec()
                } else {
                    format!("addon:{name}").into_bytes()
                };
                file(&self.addon.join("bin").join(name), &contents, 0o755);
            }
        }

        fn activate_addon(&self) {
            for name in TOOLS {
                let src = self.addon.join("bin").join(name);
                file(
                    &self.live.join("bin").join(name),
                    &fs::read(src).unwrap(),
                    0o555,
                );
            }
        }

        fn view(&self) -> Value {
            view_at(&self.core, &self.live, &self.addon, self.owner)
        }
    }

    #[test]
    fn bundled_runtime_is_not_optional_addon_installation() {
        let fixture = Fixture::new();
        // The phone's dynamic module.prop writer sets 0600, and the
        // installed module manager may make the doctor script non-executable.
        file(
            &fixture.core.join("module.prop"),
            b"id=ssmcp\nversion=v0.30.4\n",
            0o600,
        );
        file(&fixture.core.join("ssmcp-doctor"), b"doctor", 0o644);
        let view = fixture.view();
        assert_eq!(view["active"], "bundled");
        assert_eq!(view["companion_status"], "not_installed");
        assert!(view["companion_version"].is_null());
        assert_eq!(view["core_version"], "v0.30.4");
        assert_eq!(view["core_helpers_match"], true);
        assert_eq!(view["release_url"], RELEASES);
        assert_eq!(view["configuration"]["file"], "shell.toml");
        assert_eq!(view["configuration"]["values_exposed"], false);
        assert_eq!(view["configuration"]["fields"][2]["sensitive"], true);
    }

    #[test]
    fn installed_version_does_not_claim_activation() {
        let fixture = Fixture::new();
        fixture.addon(false);
        let view = fixture.view();
        assert_eq!(view["companion_version"], "v1.1.0");
        assert_eq!(view["companion_status"], "ready");
        assert_eq!(view["active"], "bundled");
        fixture.activate_addon();
        assert_eq!(fixture.view()["active"], "companion");
        assert_eq!(fixture.view()["core_helpers_match"], true);
        file(&fixture.addon.join("disable"), b"", 0o644);
        assert_eq!(fixture.view()["companion_status"], "disabled");
        assert_eq!(fixture.view()["active"], "unverified");
    }

    #[test]
    fn identical_payload_cannot_prove_which_source_was_selected() {
        let fixture = Fixture::new();
        fixture.addon(true);
        assert_eq!(fixture.view()["active"], "both");
    }

    #[test]
    fn rejects_incompatible_unsafe_or_mismatched_runtime_metadata() {
        let fixture = Fixture::new();
        fixture.addon(false);
        file(&fixture.addon.join("runtime-api"), b"2\n", 0o644);
        assert_eq!(fixture.view()["companion_status"], "incompatible");
        file(&fixture.addon.join("runtime-api"), b"1\n", 0o644);
        let bash = fixture.addon.join("bin/bash");
        fs::remove_file(&bash).unwrap();
        symlink(fixture.core.join("bin/bash"), &bash).unwrap();
        assert_eq!(fixture.view()["companion_status"], "invalid");
        fs::remove_file(&bash).unwrap();
        file(&bash, b"bash", 0o775);
        assert_eq!(fixture.view()["companion_status"], "invalid");
        file(&bash, b"bash", 0o755);
        file(
            &fixture.addon.join("module.prop"),
            b"id=other\nversion=v1.1.0\n",
            0o644,
        );
        assert_eq!(fixture.view()["companion_status"], "invalid");
        assert!(fixture.view()["companion_version"].is_null());
    }

    #[test]
    fn missing_unsafe_and_custom_runtime_do_not_appear_as_bundled_or_addon() {
        let fixture = Fixture::new();
        file(&fixture.live.join("bin/jq"), b"custom jq", 0o555);
        assert_eq!(fixture.view()["active"], "unverified");
        fs::remove_file(fixture.live.join("bin/jq")).unwrap();
        assert_eq!(fixture.view()["active"], "incomplete");
        symlink(fixture.core.join("bin/jq"), fixture.live.join("bin/jq")).unwrap();
        assert_eq!(fixture.view()["active"], "incomplete");
        fs::remove_dir_all(&fixture.live).unwrap();
        assert_eq!(fixture.view()["active"], "missing");
    }

    #[test]
    fn core_helpers_cannot_be_satisfied_by_companion() {
        let fixture = Fixture::new();
        fixture.addon(false);
        fixture.activate_addon();
        file(&fixture.live.join("bin/sudo"), b"other sudo", 0o555);
        file(&fixture.addon.join("bin/sudo"), b"other sudo", 0o755);
        assert_eq!(fixture.view()["active"], "companion");
        assert_eq!(fixture.view()["core_helpers_match"], false);

        file(&fixture.live.join("bin/sudo"), b"core", 0o555);
        file(&fixture.live.join("bin/su"), b"other su", 0o555);
        file(&fixture.addon.join("bin/su"), b"other su", 0o755);
        assert_eq!(fixture.view()["core_helpers_match"], false);
    }
}
