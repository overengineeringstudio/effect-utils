use std::ffi::CString;
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::Instant;

use super::linux;

#[path = "worktree-holder-evidence-digest.rs"]
mod evidence_digest;

/// Diagnostic rendering only: never use the result to classify or admit an object.
/// Preserve raw bytes only for the complete ASCII kernel-name grammar
/// `[a-z_]+:\[?[A-Za-z0-9_]{1,32}\]?`; brackets are independently optional.
pub fn diagnostic_kernel_name(name: &Path, deadline: Instant) -> String {
    const UNAVAILABLE: &str = "sha256:unavailable";
    let bytes = name.as_os_str().as_bytes();
    let mut prefix = 0;
    while prefix < bytes.len() && (bytes[prefix].is_ascii_lowercase() || bytes[prefix] == b'_') {
        if prefix % 64 == 0 && Instant::now() >= deadline {
            return UNAVAILABLE.to_owned();
        }
        prefix += 1;
    }
    if Instant::now() >= deadline {
        return UNAVAILABLE.to_owned();
    }
    if prefix > 0 && bytes.get(prefix) == Some(&b':') {
        let suffix = &bytes[prefix + 1..];
        let suffix = suffix.strip_prefix(b"[").unwrap_or(suffix);
        let suffix = suffix.strip_suffix(b"]").unwrap_or(suffix);
        if (1..=32).contains(&suffix.len())
            && suffix.iter().all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        {
            // Every byte was checked as ASCII; borrow until the returned allocation.
            return std::str::from_utf8(bytes).expect("ASCII kernel name").to_owned();
        }
    }
    match evidence_digest::digest(bytes.to_vec(), deadline) {
        Ok(digest) => format!("sha256:{digest}"),
        Err(_) => UNAVAILABLE.to_owned(),
    }
}

pub type Identity = (u64, u64);

pub fn identity(file: &File) -> io::Result<Identity> {
    let stat = file.metadata()?;
    Ok((stat.dev(), stat.ino()))
}

pub fn bounded_text(path: impl AsRef<Path>, limit: usize) -> io::Result<String> {
    let mut bytes = Vec::new();
    File::open(path)?.take((limit + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::other("evidence input limit"));
    }
    String::from_utf8(bytes).map_err(|_| io::Error::other("non-UTF-8 evidence metadata"))
}

pub fn mount_id(file: &impl AsRawFd) -> io::Result<u64> {
    linux::mount_id(file)
}

pub fn unique_mount_identity(file: &impl AsRawFd) -> io::Result<(u64, u64, u64)> {
    linux::unique_mount_identity(file)
}

pub fn pin_magic(path: impl AsRef<Path>) -> io::Result<File> {
    let name = CString::new(path.as_ref().as_os_str().as_bytes())
        .map_err(|_| io::Error::other("NUL in proc reference"))?;
    // Only the caller's independently derived fixed proc paths reach this API.
    // O_PATH does not open device contents or invoke a FIFO/socket protocol.
    linux::open_path(-100, &name, 0, 0).map(File::from)
}

pub fn pin_beneath(directory: &impl AsRawFd, name: &std::ffi::OsStr) -> io::Result<File> {
    let name = CString::new(name.as_bytes()).map_err(|_| io::Error::other("NUL in confined name"))?;
    linux::open_path(directory.as_raw_fd(), &name, 0,
        linux::RESOLVE_BENEATH | linux::RESOLVE_NO_MAGICLINKS | linux::RESOLVE_NO_SYMLINKS)
        .map(File::from)
}

pub fn native_filesystem(file: &File) -> io::Result<bool> {
    let kind = linux::filesystem_type(file)?;
    // Only EROFS needs an additional backing-mode discriminator. Preserve the
    // existing six classes without a redundant metadata syscall.
    let device = if kind == 0xe0f5e1e2 { file.metadata()?.dev() } else { 0 };
    Ok(native_filesystem_type(kind, device))
}

pub fn native_filesystem_type(kind: u64, device: u64) -> bool {
    let major = ((device >> 8) & 0xfff) | ((device >> 32) & 0xffff_f000);
    // Linux 6.18.62 erofs/super.c:784-803 sends fsid/on-demand and regular
    // file-backed modes through get_tree_nodev: anonymous major zero. Only
    // the real block-device mode enters the ordinary native path proof.
    matches!(kind, 0xef53 | 0x2fc12fc1 | 0x9123683e | 0x58465342 | 0x01021994 | 0x858458f6)
        || (kind == 0xe0f5e1e2 && major != 0)
}


/// Resolve ancestry from actual held directories, not readlink spellings or
/// a different device number. The root and every parent remain pinned during
/// each step. Escaped/detached/cyclic/too-deep ancestry cannot authorize absence.
pub fn contained_directory(directory: &File, root: &File, deadline: Instant) -> io::Result<bool> {
    let expected = (identity(root)?, mount_id(root)?);
    let mut current = directory.try_clone()?;
    let parent_name = CString::new("..").expect("literal");
    for _ in 0..256 {
        if Instant::now() >= deadline {
            return Err(io::Error::other("directory ancestry deadline"));
        }
        let before = (identity(&current)?, mount_id(&current)?);
        if before == expected {
            return Ok(true);
        }
        // '..' is intentionally allowed for ancestry evidence, not candidate
        // authorization. This call accepts only our own held directory FD.
        let parent = File::from(linux::open_path(current.as_raw_fd(), &parent_name,
            linux::O_DIRECTORY, linux::RESOLVE_NO_MAGICLINKS)?);
        let after = (identity(&parent)?, mount_id(&parent)?);
        if before == after {
            return Ok(false);
        }
        current = parent;
    }
    Err(io::Error::other("directory ancestry depth bound"))
}

/// Native inspection is not request capability admission; attest the pinned
/// process/task generation and independently qualify the returned object.
pub fn inspect_process_fd(process: &OwnedFd, number: i32) -> io::Result<File> {
    linux::inspect_process_fd(process, number).map(File::from)
}

/// Request roots/leases retain the strict non-standard-descriptor boundary.
pub fn admit_request_fd(process: &OwnedFd, number: i32) -> io::Result<File> {
    linux::admit_request_fd(process, number).map(File::from)
}

#[cfg(test)]
mod tests {
    use super::{diagnostic_kernel_name, native_filesystem_type};
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::time::{Duration, Instant};

    fn diagnostic(bytes: &[u8]) -> String {
        diagnostic_kernel_name(Path::new(OsStr::from_bytes(bytes)), Instant::now() + Duration::from_secs(1))
    }

    #[test]
    fn diagnostic_kernel_names_match_complete_grammar() {
        for name in [
            "socket:1", "socket:[1]", "socket:[1", "socket:1]",
            "_:A_z09", "anon_inode:[eventpoll]",
            "a:ABCDEFGHIJKLMNOPQRSTUVWXYZ012345",
        ] {
            assert_eq!(diagnostic(name.as_bytes()), name);
        }
        for name in [
            "", ":", ":1", "Socket:1", "socket1:1", "socket-:1",
            "socket:", "socket:[]", "socket:[[1]", "socket:[1]]",
            "socket:1:2", "socket:a-b", "socket:a.b", "socket:a b",
            "socket:a\n", "\nsocket:a", "socket:é", "socket:\0",
            "a:ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456",
        ] {
            assert!(diagnostic(name.as_bytes()).starts_with("sha256:"), "{name:?}");
        }
    }

    #[test]
    fn diagnostic_redacts_paths_long_payloads_and_non_utf8_bytes() {
        for bytes in [
            b"/private/worktree/secret".as_slice(),
            b"anon_inode:/private/secret",
            b"socket:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            b"socket:\xff",
            b"\xff",
        ] {
            let rendered = diagnostic(bytes);
            assert_eq!(rendered.len(), "sha256:".len() + 64);
            assert!(rendered.strip_prefix("sha256:").unwrap().bytes()
                .all(|byte| byte.is_ascii_hexdigit()));
            assert_eq!(rendered, format!("sha256:{}", super::evidence_digest::digest(
                bytes.to_vec(), Instant::now() + Duration::from_secs(1),
            ).unwrap()));
        }
        let long = vec![b'/'; 16 * 1024];
        assert_eq!(diagnostic(&long).len(), "sha256:".len() + 64);
    }

    #[test]
    fn diagnostic_digest_vectors_are_stable() {
        for (bytes, expected) in [
            (b"".as_slice(), "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"),
            (b"abc".as_slice(), "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
        ] {
            assert_eq!(diagnostic(bytes), expected);
        }
    }

    #[test]
    fn diagnostic_expired_deadline_never_exposes_input() {
        for bytes in [b"/private/secret".as_slice(), b"socket:\xff", b"socket:[1]"] {
            assert_eq!(diagnostic_kernel_name(
                Path::new(OsStr::from_bytes(bytes)), Instant::now(),
            ), "sha256:unavailable");
        }
    }

    #[test]
    fn erofs_requires_exact_magic_and_real_block_device_major() {
        const EROFS: u64 = 0xe0f5e1e2;
        for minor_only in [0, 1, 0xff, 1 << 20, (0xffff_ff00u64 << 12) | 0xff] {
            assert!(!native_filesystem_type(EROFS, minor_only));
        }
        for block_device in [1 << 8, 0xfff << 8, 1 << 44, 0xffff_f000_0000_0000] {
            assert!(native_filesystem_type(EROFS, block_device));
            assert!(!native_filesystem_type(EROFS ^ 1, block_device));
        }
        for existing in [0xef53, 0x2fc12fc1, 0x9123683e, 0x58465342, 0x01021994, 0x858458f6] {
            assert!(native_filesystem_type(existing, 0));
        }
        assert!(!native_filesystem_type(0x794c7630, 1 << 8));
        assert!(!native_filesystem_type(0x65735546, 1 << 8));
    }

    #[test]
    fn retained_statx_mount_ids_equal_proc_fdinfo_for_all_resource_classes() {
        use std::os::fd::AsRawFd;
        fn check(fd: &impl AsRawFd) {
            let text = super::bounded_text(format!("/proc/self/fdinfo/{}", fd.as_raw_fd()), 64 * 1024).unwrap();
            let expected: u64 = text.lines().find_map(|line| line.strip_prefix("mnt_id:"))
                .unwrap().trim().parse().unwrap();
            assert_eq!(super::mount_id(fd).unwrap(), expected);
        }
        let (socket, _peer) = std::os::unix::net::UnixStream::pair().unwrap();
        check(&socket);
        check(&super::linux::internal_shmem_witness().unwrap());
        check(&super::linux::pin_process(std::process::id()).unwrap());
        check(&super::pin_magic("/").unwrap());
        check(&super::pin_magic("/proc/self").unwrap());
        check(&std::fs::File::open("/proc/self/ns/mnt").unwrap());
        check(&super::pin_magic("/dev/null").unwrap());
    }
}
