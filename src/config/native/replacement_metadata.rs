//! Strict metadata preservation for small native write/edit replacements.
//! No new authority is acquired: unsupported metadata refuses publication.
use super::*;
use cap_std::fs::{MetadataExt as _, PermissionsExt as _};
use std::{collections::BTreeMap, ffi::CString, os::fd::AsRawFd as _};

const ACL: &[u8] = b"system.posix_acl_access";
const LABEL: &[u8] = b"security.selinux";
const XATTR_LIMIT: usize = 64 * 1024;
const XATTR_TOTAL_LIMIT: usize = 256 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Snapshot {
    uid: u32,
    gid: u32,
    mode: u32,
    attributes: BTreeMap<Vec<u8>, Vec<u8>>,
}

fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "cannot preserve replacement security metadata; original file unchanged",
    )
}

impl Snapshot {
    pub(super) fn capture(file: &File) -> io::Result<Self> {
        let metadata = file.metadata()?;
        let mode = metadata.permissions().mode();
        if !metadata.is_file() || mode & 0o7000 != 0 {
            return Err(unsupported());
        }
        let fd = file.as_raw_fd();
        let mut names = vec![0u8; XATTR_LIMIT];
        // SAFETY: fd is borrowed from a live file and names is a writable buffer.
        let count = unsafe { libc::flistxattr(fd, names.as_mut_ptr().cast(), names.len()) };
        if count < 0 {
            // In particular, unsupported/denied enumeration is not an empty ACL.
            return Err(io::Error::new(
                io::Error::last_os_error().kind(),
                unsupported(),
            ));
        }
        names.truncate(count as usize);
        let mut total = names.len();
        let mut attributes = BTreeMap::new();
        for name in names
            .split(|byte| *byte == 0)
            .filter(|name| !name.is_empty())
        {
            if name != ACL && name != LABEL && !name.starts_with(b"user.") {
                // Includes capabilities, integrity attributes and unknown metadata.
                return Err(unsupported());
            }
            let c_name = CString::new(name).map_err(|_| unsupported())?;
            let mut value = vec![0u8; XATTR_LIMIT];
            // SAFETY: fd and c_name are live; value is a writable buffer.
            let size = unsafe {
                libc::fgetxattr(fd, c_name.as_ptr(), value.as_mut_ptr().cast(), value.len())
            };
            if size < 0 {
                return Err(io::Error::new(
                    io::Error::last_os_error().kind(),
                    unsupported(),
                ));
            }
            value.truncate(size as usize);
            total = total
                .checked_add(value.len())
                .filter(|total| *total <= XATTR_TOTAL_LIMIT)
                .ok_or_else(unsupported)?;
            attributes.insert(name.to_vec(), value);
        }
        Ok(Self {
            uid: metadata.uid(),
            gid: metadata.gid(),
            mode: mode & 0o777,
            attributes,
        })
    }

    pub(super) fn apply(&self, temp: &File) -> io::Result<()> {
        let current = Self::capture(temp)?;
        // Do not chown, copy labels or acquire capabilities to make this succeed.
        if (current.uid, current.gid) != (self.uid, self.gid)
            || current.attributes.get(LABEL) != self.attributes.get(LABEL)
        {
            return Err(unsupported());
        }
        // Ordinary user attributes belong to the file and survive replacement.
        // Copy them while the temporary file still has its private write mode.
        for (name, value) in &self.attributes {
            if name.starts_with(b"user.") {
                set_attribute(temp, name, value)?;
            }
        }
        for name in current.attributes.keys() {
            if name.starts_with(b"user.") && !self.attributes.contains_key(name) {
                remove_attribute(temp, name)?;
            }
        }
        if let Some(value) = self.attributes.get(ACL) {
            set_attribute(temp, ACL, value)?;
        } else if current.attributes.contains_key(ACL) {
            // The parent's inherited ACL must not replace an absent original ACL.
            remove_attribute(temp, ACL)?;
        }
        // Apply mode after removing any inherited ACL. With an extended ACL,
        // these group bits equal its saved mask; verify both after chmod.
        temp.set_permissions(cap_std::fs::Permissions::from_mode(self.mode))?;
        if Self::capture(temp)? != *self {
            return Err(unsupported());
        }
        Ok(())
    }
}

fn set_attribute(file: &File, name: &[u8], value: &[u8]) -> io::Result<()> {
    let name = CString::new(name).map_err(|_| unsupported())?;
    // SAFETY: file, the NUL-terminated name and value are live for this call.
    if unsafe {
        libc::fsetxattr(
            file.as_raw_fd(),
            name.as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
        )
    } != 0
    {
        return Err(io::Error::new(
            io::Error::last_os_error().kind(),
            unsupported(),
        ));
    }
    Ok(())
}

fn remove_attribute(file: &File, name: &[u8]) -> io::Result<()> {
    let name = CString::new(name).map_err(|_| unsupported())?;
    // SAFETY: the borrowed file and NUL-terminated name are live for this call.
    if unsafe { libc::fremovexattr(file.as_raw_fd(), name.as_ptr()) } != 0 {
        return Err(io::Error::new(
            io::Error::last_os_error().kind(),
            unsupported(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::native::tests::Scratch;
    use std::{fs, os::unix::fs::MetadataExt as _};

    fn attribute(path: &Path, name: &[u8], value: &[u8]) {
        let file = fs::File::open(path).unwrap();
        let name = CString::new(name).unwrap();
        // SAFETY: borrowed descriptor, name and value are live for this call.
        assert_eq!(
            unsafe {
                libc::fsetxattr(
                    file.as_raw_fd(),
                    name.as_ptr(),
                    value.as_ptr().cast(),
                    value.len(),
                    0,
                )
            },
            0,
            "{}",
            io::Error::last_os_error()
        );
    }

    fn acl() -> Vec<u8> {
        // Preserve a normal named-user ACL, including its read-only mask.
        // Use our mapped UID so this also runs in a single-UID user namespace.
        // SAFETY: the identity getter has no preconditions.
        let named = unsafe { libc::getuid() };
        let mut acl = 2u32.to_le_bytes().to_vec();
        for (tag, permissions, id) in [
            (0x01u16, 6u16, u32::MAX),
            (0x02, 4, named),
            (0x04, 4, u32::MAX),
            (0x10, 4, u32::MAX),
            (0x20, 0, u32::MAX),
        ] {
            acl.extend(tag.to_le_bytes());
            acl.extend(permissions.to_le_bytes());
            acl.extend(id.to_le_bytes());
        }
        acl
    }

    fn snapshot(path: &Path) -> Snapshot {
        Snapshot::capture(&File::from_std(fs::File::open(path).unwrap())).unwrap()
    }

    #[test]
    fn authorized_write_and_edit_preserve_owner_group_mode_and_acl() {
        let scratch = Scratch::new();
        let path = scratch.0.join("note");
        fs::write(&path, b"old note").unwrap();
        attribute(&path, ACL, &acl());
        let original = snapshot(&path);
        let mount = scratch.mount(false);
        mount
            .write("note", WriteAction::Replace(b"new note"))
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new note");
        assert_eq!(snapshot(&path), original);
        mount
            .write(
                "note",
                WriteAction::Edit {
                    old: "new",
                    new: "edited",
                },
            )
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"edited note");
        assert_eq!(snapshot(&path), original);
    }

    #[test]
    fn plain_original_does_not_acquire_the_parents_default_acl() {
        let scratch = Scratch::new();
        let path = scratch.0.join("note");
        fs::write(&path, b"old").unwrap();
        let original = snapshot(&path);
        assert!(!original.attributes.contains_key(ACL));
        let mut inherited = acl();
        // A group's entry can be narrower than the extended ACL's mask.
        inherited[22..24].copy_from_slice(&0u16.to_le_bytes());
        attribute(&scratch.0, b"system.posix_acl_default", &inherited);
        let mount = scratch.mount(false);
        mount
            .write("note", WriteAction::Replace(b"complete"))
            .unwrap();
        assert_eq!(snapshot(&path), original);
        assert_eq!(fs::read(&path).unwrap(), b"complete");
    }

    #[test]
    fn ordinary_user_attributes_survive_write_and_edit() {
        let scratch = Scratch::new();
        let path = scratch.0.join("note");
        fs::write(&path, b"original").unwrap();
        attribute(&path, b"user.description", b"ordinary file metadata");
        attribute(&path, b"user.empty", b"");
        let original = snapshot(&path);
        let mount = scratch.mount(false);
        mount
            .write("note", WriteAction::Replace(b"updated"))
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"updated");
        assert_eq!(snapshot(&path), original);
        mount
            .write(
                "note",
                WriteAction::Edit {
                    old: "updated",
                    new: "edited",
                },
            )
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"edited");
        assert_eq!(snapshot(&path), original);
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
    }

    #[test]
    fn invalid_edit_leaves_original_content_and_metadata() {
        let scratch = Scratch::new();
        let plain = scratch.0.join("plain");
        fs::write(&plain, b"original").unwrap();
        attribute(&plain, b"user.description", b"ordinary file metadata");
        let original = snapshot(&plain);
        let before = fs::metadata(&plain).unwrap();
        let mount = scratch.mount(false);
        assert!(
            mount
                .write(
                    "plain",
                    WriteAction::Edit {
                        old: "missing",
                        new: "updated"
                    }
                )
                .is_err()
        );
        assert_eq!(fs::read(&plain).unwrap(), b"original");
        assert_eq!(snapshot(&plain), original);
        assert_eq!(fs::metadata(&plain).unwrap().ino(), before.ino());
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
    }

    #[test]
    fn owner_mismatch_refuses_prepared_replacement() {
        let scratch = Scratch::new();
        let path = scratch.0.join("note");
        fs::write(&path, b"original").unwrap();
        let original = snapshot(&path);
        let mut expected = snapshot(&path);
        // Unit-level mismatch; do not change any real credentials or ownership.
        expected.uid = expected.uid.checked_add(1).unwrap();
        let mount = scratch.mount(false);
        let temp_name = Path::new(".ssmcp-edit-test-metadata-failure");
        let mut temp = new_file(&mount.root, temp_name).unwrap();
        temp.write_all(b"prepared bytes").unwrap();
        assert_eq!(
            expected.apply(&temp).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        drop(temp);
        mount.root.remove_file(temp_name).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert_eq!(snapshot(&path), original);
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
    }

    #[test]
    fn abandoning_prepared_metadata_does_not_publish_content() {
        let scratch = Scratch::new();
        let path = scratch.0.join("note");
        fs::write(&path, b"original").unwrap();
        attribute(&path, ACL, &acl());
        let original = snapshot(&path);
        let mount = scratch.mount(false);
        let temp_name = Path::new(".ssmcp-edit-test-abandoned");
        let mut temp = new_file(&mount.root, temp_name).unwrap();
        temp.write_all(b"prepared bytes").unwrap();
        original.apply(&temp).unwrap();
        // Deliberate cancellation before rename: discard staging only.
        drop(temp);
        mount.root.remove_file(temp_name).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert_eq!(snapshot(&path), original);
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
    }

    #[test]
    fn a_failed_staged_write_leaves_original_content_and_metadata() {
        let scratch = Scratch::new();
        let path = scratch.0.join("note");
        fs::write(&path, b"original").unwrap();
        let original = snapshot(&path);
        let mount = scratch.mount(false);
        let temp_name = Path::new(".ssmcp-edit-test-write-failure");
        drop(new_file(&mount.root, temp_name).unwrap());
        // A normal read-only staging descriptor cannot accept data.
        let mut reader = mount.root.open(temp_name).unwrap();
        assert!(reader.write_all(b"prepared bytes").is_err());
        drop(reader);
        mount.root.remove_file(temp_name).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert_eq!(snapshot(&path), original);
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
    }
}
