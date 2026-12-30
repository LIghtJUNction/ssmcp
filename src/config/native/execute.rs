//! Execute an inode pinned by the same directory capabilities used for IO.

use super::*;
use serde_json::Value;
use tokio::sync::Semaphore;

impl NativeMount {
    /// A named execution grant can only target a single, directly configured
    /// binary. Pin and hash that file before returning an executable handle.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub(crate) fn fixed_binary(&self) -> io::Result<(String, std::fs::File)> {
        use std::os::unix::fs::{FileExt as _, PermissionsExt as _};
        let deny = || io::Error::from(io::ErrorKind::PermissionDenied);
        let name = self
            .file
            .as_deref()
            .and_then(|n| n.to_str())
            .ok_or_else(deny)?;
        if self.read_only
            || !export_segment(name)
            || matches!(
                name,
                "sh" | "bash" | "zsh" | "fish" | "dash" | "ksh" | "busybox" | "toybox"
            )
        {
            return Err(deny());
        }
        let binding = self.prepare_download("", 64 * 1024 * 1024)?;
        let file = self.download_reader("", &binding.stamp)?;
        let mut magic = [0u8; 4];
        file.read_exact_at(&mut magic, 0)?;
        if magic != *b"\x7fELF" || file.metadata()?.permissions().mode() & 0o6022 != 0 {
            return Err(deny());
        }
        Ok((binding.sha256, file))
    }

    pub(crate) fn working_directory(&self, path: &str) -> io::Result<std::fs::File> {
        Ok(self.directory(path)?.into_std_file())
    }

    pub(crate) async fn execute(
        &self,
        path: &str,
        arguments: &Value,
        permits: &Semaphore,
    ) -> Result<Value> {
        self.execute_in(path, arguments, permits, None).await
    }

    pub(crate) async fn execute_in(
        &self,
        path: &str,
        arguments: &Value,
        permits: &Semaphore,
        cwd: Option<std::fs::File>,
    ) -> Result<Value> {
        if self.read_only {
            return Err("permission denied: this file is not executable".into());
        }
        #[cfg(windows)]
        if self.windows_shell.is_some() {
            return Err(crate::client::windows_shells::OWNER_EXEC_REQUIRED.into());
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            let (directory, name) = self.file_location(path)?;
            let file = open_regular(&directory, name, Access::Execute)?;
            let cwd = cwd.unwrap_or_else(|| directory.into_std_file());
            crate::proxy::cli::call_handle(file.into_std(), cwd, permits, arguments)
                .await
                .map_err(Into::into)
        }
        #[cfg(windows)]
        {
            let program = if let Some(name) = &self.file {
                if !path.is_empty() {
                    return Err("file not found".into());
                }
                self.root_path.join(name)
            } else {
                let mut full = self.root_path.clone();
                if path.is_empty() {
                    return Err("expected a file path".into());
                }
                for part in path.split('/') {
                    if !valid_segment(part) {
                        return Err("invalid file path".into());
                    }
                    full.push(part);
                }
                full
            };
            let meta = std::fs::symlink_metadata(&program)?;
            if !meta.is_file() {
                return Err("expected a regular file".into());
            }
            let work_dir = cwd
                .as_ref()
                .and_then(windows_handle_path)
                .or_else(|| program.parent().map(Path::to_path_buf))
                .unwrap_or_else(|| self.root_path.clone());
            crate::proxy::cli::call_path(program, work_dir, permits, arguments)
                .await
                .map_err(Into::into)
        }
        #[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
        {
            let _ = (path, arguments, permits, cwd);
            Err("native file execution requires Linux, Android or Windows".into())
        }
    }
}

#[cfg(windows)]
fn windows_handle_path(file: &std::fs::File) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt as _;
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_NAME_NORMALIZED, GetFinalPathNameByHandleW,
    };

    let handle = file.as_raw_handle();
    // SAFETY: handle is valid for the duration of this call; querying required length first.
    let needed =
        unsafe { GetFinalPathNameByHandleW(handle, std::ptr::null_mut(), 0, FILE_NAME_NORMALIZED) };
    if needed == 0 || needed > 32768 {
        return None;
    }
    let mut wide = vec![0u16; needed as usize];
    // SAFETY: wide has space for `needed` u16 units.
    let written = unsafe {
        GetFinalPathNameByHandleW(handle, wide.as_mut_ptr(), needed, FILE_NAME_NORMALIZED)
    };
    if written == 0 || written >= needed {
        return None;
    }
    let raw = OsString::from_wide(&wide[..written as usize]);
    let s = raw.to_string_lossy();
    if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
        Some(PathBuf::from(format!(r"\\{unc}")))
    } else if let Some(stripped) = s.strip_prefix(r"\\?\") {
        Some(PathBuf::from(stripped))
    } else {
        Some(PathBuf::from(raw))
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "android")))]
mod tests {
    use super::super::tests::Scratch;
    use super::*;
    use serde_json::json;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt as _, symlink},
    };

    fn script(path: &Path, text: &str, mode: u32) {
        fs::write(path, text).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[tokio::test]
    async fn executable_script_runs_without_write_permission() {
        let scratch = Scratch::new();
        script(
            &scratch.0.join("run"),
            "#!/bin/sh\nprintf '%s' \"$1\"\n",
            0o500,
        );
        let mount = scratch.mount(false);
        let result = mount
            .execute("run", &json!({"args":["hello world"]}), &Semaphore::new(1))
            .await
            .unwrap();
        assert_eq!(result["structuredContent"]["exitCode"], 0);
        assert_eq!(result["structuredContent"]["stdout"], "hello world");
        fs::set_permissions(scratch.0.join("run"), fs::Permissions::from_mode(0o400)).unwrap();
        assert!(
            mount
                .execute("run", &json!({}), &Semaphore::new(1))
                .await
                .is_err()
        );
        fs::set_permissions(scratch.0.join("run"), fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[tokio::test]
    async fn execution_uses_the_selected_directory_capability() {
        let scratch = Scratch::new();
        fs::create_dir(scratch.0.join("work")).unwrap();
        fs::write(scratch.0.join("work/value"), "selected cwd").unwrap();
        script(&scratch.0.join("run"), "#!/bin/sh\ncat value\n", 0o500);
        let mount = scratch.mount(false);
        let cwd = mount.working_directory("work").unwrap();
        let result = mount
            .execute_in("run", &json!({}), &Semaphore::new(1), Some(cwd))
            .await
            .unwrap();
        assert_eq!(result["structuredContent"]["stdout"], "selected cwd");
    }

    #[tokio::test]
    async fn executable_handle_survives_path_replacement_and_rejects_symlinks() {
        let scratch = Scratch::new();
        script(
            &scratch.0.join("run"),
            "#!/bin/sh\nprintf original\n",
            0o500,
        );
        let mount = scratch.mount(false);
        let (directory, name) = mount.file_location("run").unwrap();
        let file = open_regular(&directory, name, Access::Execute).unwrap();
        fs::rename(scratch.0.join("run"), scratch.0.join("moved")).unwrap();
        script(
            &scratch.0.join("run"),
            "#!/bin/sh\nprintf replacement\n",
            0o500,
        );
        symlink("run", scratch.0.join("link")).unwrap();
        let result = crate::proxy::cli::call_handle(
            file.into_std(),
            directory.into_std_file(),
            &Semaphore::new(1),
            &json!({}),
        )
        .await
        .unwrap();
        assert_eq!(result["structuredContent"]["stdout"], "original");
        assert!(
            mount
                .execute("link", &json!({}), &Semaphore::new(1))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn binary_can_execute_with_only_x_and_readonly_export_cannot() {
        let scratch = Scratch::new();
        fs::copy("/bin/true", scratch.0.join("true")).unwrap();
        fs::set_permissions(scratch.0.join("true"), fs::Permissions::from_mode(0o100)).unwrap();
        let mount = scratch.mount(false);
        // Root capabilities may permit reading an execute-only inode.
        // The export still advertises only the publisher's actual access.
        assert_eq!(
            mount.read("true").is_ok(),
            fs::File::open(scratch.0.join("true")).is_ok()
        );
        let result = mount
            .execute("true", &json!({}), &Semaphore::new(1))
            .await
            .unwrap();
        assert_eq!(result["structuredContent"]["exitCode"], 0);
        assert!(
            scratch
                .mount(true)
                .execute("true", &json!({}), &Semaphore::new(1))
                .await
                .is_err()
        );
        fs::set_permissions(scratch.0.join("true"), fs::Permissions::from_mode(0o600)).unwrap();
    }
}
