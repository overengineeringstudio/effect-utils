use std::collections::BTreeMap;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

#[derive(Debug, PartialEq, Eq)]
pub struct Mount {
    pub id: u64,
    pub parent: u64,
    pub device_major: u32,
    pub device_minor: u32,
    pub root: super::namespace::NamespaceRoot,
    pub point: PathBuf,
    pub options: String,
    pub optional: Vec<String>,
    pub kind: String,
    pub source: String,
    pub super_options: String,
}

fn number<T: std::str::FromStr>(value: &str) -> Result<T, &'static str> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("invalid mount numeric field");
    }
    value.parse().map_err(|_| "mount numeric overflow")
}

fn decoded_name(value: &str) -> Result<PathBuf, &'static str> {
    let mut decoded = Vec::with_capacity(value.len());
    let bytes = value.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\' {
            let escaped = bytes.get(index + 1..index + 4).ok_or("truncated mount escape")?;
            let byte = match escaped {
                b"040" => b' ',
                b"011" => b'\t',
                b"012" => b'\n',
                b"134" => b'\\',
                _ => return Err("unsupported mount escape"),
            };
            decoded.push(byte);
            index += 4;
        } else {
            if bytes[index] == 0 {
                return Err("NUL in mount pathname");
            }
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    Ok(std::ffi::OsString::from_vec(decoded).into())
}

fn pathname(value: &str) -> Result<PathBuf, &'static str> {
    let path = decoded_name(value)?;
    if !path.is_absolute() { return Err("relative mount pathname"); }
    Ok(path)
}

fn mount_root(value: &str, kind: &str) -> Result<super::namespace::NamespaceRoot, &'static str> {
    use std::os::unix::ffi::OsStrExt;
    let name = decoded_name(value)?;
    // mountinfo's nsfs root is a namespace-object name, not a relative backing
    // path. The kind below selects syntax only: unlike statmount's filesystem
    // magic it is not kernel identity attestation. Path consumers must still
    // call NamespaceRoot::path(), which refuses namespace objects.
    super::namespace::mount_root(name.as_os_str().as_bytes(),
        if kind == "nsfs" { 0x6e736673 } else { 0 }, kind)
        .map_err(|_| "unsupported mount root")
}

/// Decode a complete bounded snapshot. Textual backing paths are never trusted
/// merely because parsing succeeded: the caller must attest their daemon origin
/// and compare actual held-object identities against the active overlay graph.
pub fn parse(snapshot: &str) -> Result<BTreeMap<u64, Mount>, &'static str> {
    if snapshot.is_empty() || snapshot.len() > 1_048_576 || !snapshot.ends_with('\n') {
        return Err("incomplete or oversized mount snapshot");
    }
    let mut mounts = BTreeMap::new();
    for line in snapshot.lines() {
        if mounts.len() >= 4096 {
            return Err("too many mounts");
        }
        let (before, after) = line.split_once(" - ").ok_or("missing mount separator")?;
        let fields: Vec<_> = before.split_whitespace().collect();
        let suffix: Vec<_> = after.split_whitespace().collect();
        if fields.len() < 6 || suffix.len() != 3 {
            return Err("malformed mount record");
        }
        let (major, minor) = fields[2].split_once(':').ok_or("malformed mount device")?;
        let id = number(fields[0])?;
        if id == 0 || mounts.contains_key(&id) {
            return Err("zero or duplicate mount identity");
        }
        mounts.insert(id, Mount {
            id,
            parent: number(fields[1])?,
            device_major: number(major)?,
            device_minor: number(minor)?,
            root: mount_root(fields[3], suffix[0])?,
            point: pathname(fields[4])?,
            options: fields[5].to_owned(),
            optional: fields[6..].iter().map(|value| (*value).to_owned()).collect(),
            kind: suffix[0].to_owned(),
            source: suffix[1].to_owned(),
            super_options: suffix[2].to_owned(),
        });
    }
    Ok(mounts)
}

/// A kernel mount-root coordinate, backed by a pinned actual mountpoint and a
/// reopen of the held object's pathname. Mountinfo text alone is not evidence.
pub struct NativeLocation {
    pub device: u64,
    pub filesystem: u64,
    pub path: PathBuf,
    _mountpoint: std::fs::File,
}

impl NativeLocation {
    pub fn object(&self) -> &std::fs::File { &self._mountpoint }
}

/// Narrow native policy, not an interpretation of the d_unlinked text marker.
pub(super) fn unlinked_directory_filesystem(filesystem: u64) -> bool {
    matches!(filesystem, 0xef53 | 0x01021994)
}

pub(super) fn unlinked_directory_attributes(filesystem: u64, attributes: u64,
    attributes_mask: u64) -> bool {
    const ENCRYPTED: u64 = 0x800;
    attributes & ENCRYPTED == 0 && match filesystem {
        0xef53 => attributes_mask & ENCRYPTED != 0,
        // Linux 6.18 shmem has no fscrypt inode support.
        0x01021994 => true,
        _ => false,
    }
}

/// Only the own root-subtree exposure of an opening-unlinked directory mount.
/// This is not an FD/dircap proof, and never supplies a former path coordinate.
pub struct UnlinkedDirectoryRoot {
    root: std::fs::File,
    identity: super::objects::Identity,
    unique_mount_id: u64,
    filesystem: u64,
}

impl UnlinkedDirectoryRoot {
    pub fn recheck(&self, deadline: std::time::Instant) -> std::io::Result<()> {
        if std::time::Instant::now() >= deadline {
            return Err(std::io::Error::other("unlinked directory mount root closure deadline"));
        }
        let metadata = self.root.metadata()?;
        if !metadata.is_dir() || metadata.nlink() != 0
            || (metadata.dev(), metadata.ino()) != self.identity
            || !unlinked_directory_filesystem(self.filesystem)
        {
            return Err(std::io::Error::other("unlinked directory mount root proof changed"));
        }
        let (unique, attributes, mask) = super::objects::unique_mount_identity(&self.root)?;
        if unique != self.unique_mount_id
            || !unlinked_directory_attributes(self.filesystem, attributes, mask)
            || super::linux::filesystem_type(&self.root)? != self.filesystem
        {
            return Err(std::io::Error::other("unlinked directory mount root attributes changed"));
        }
        Ok(())
    }
}

pub fn canonical(path: &std::path::Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    bytes.starts_with(b"/") && bytes.len() <= 4096
        && !bytes.iter().any(|byte| matches!(byte, 0 | b'\r' | b'\n'))
        && (bytes == b"/" || (!bytes.ends_with(b"/")
            && bytes[1..].split(|byte| *byte == b'/')
                .all(|part| !part.is_empty() && part != b"." && part != b"..")))
}

pub fn device_pair(device: u64) -> (u32, u32) {
    // Linux's userspace dev_t encoding, not a filesystem-specific inode guess.
    let major = ((device >> 8) & 0xfff) | ((device >> 32) & 0xffff_f000);
    let minor = (device & 0xff) | ((device >> 12) & 0xffff_ff00);
    (major as u32, minor as u32)
}

pub fn device_number(major: u32, minor: u32) -> u64 {
    let (major, minor) = (u64::from(major), u64::from(minor));
    ((major & 0xfff) << 8) | ((major & 0xffff_f000) << 32)
        | (minor & 0xff) | ((minor & 0xffff_ff00) << 12)
}

enum RetainedNamespace {
    Owned(super::namespace::NamespaceSnapshot),
    Shared(std::rc::Rc<super::namespace::CachedNamespace>),
}

impl std::ops::Deref for RetainedNamespace {
    type Target = super::namespace::NamespaceSnapshot;
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Owned(snapshot) => snapshot,
            Self::Shared(snapshot) => snapshot.snapshot(),
        }
    }
}

impl RetainedNamespace {
    fn recheck(&self, deadline: std::time::Instant) -> std::io::Result<()> {
        match self {
            Self::Owned(snapshot) => snapshot.recheck(deadline),
            Self::Shared(snapshot) => snapshot.recheck(deadline),
        }
    }
}

/// One bounded task view reused across that task's references. The owner must
/// recheck before switching tasks and before completing the capture.
/// A jailed task still exposes the complete kernel namespace, but its root
/// cannot silently redefine that namespace's native filesystem coordinates.
pub struct NativeView {
    task: std::fs::File,
    root: std::fs::File,
    namespace: RetainedNamespace,
    full_root: bool,
}

impl NativeView {
    pub fn capture(task: &std::fs::File, deadline: std::time::Instant) -> std::io::Result<Self> {
        Self::capture_with_cache(task, None, deadline)
    }

    pub fn capture_cached(task: &std::fs::File, cache: &super::namespace::NamespaceCache,
        deadline: std::time::Instant) -> std::io::Result<Self>
    {
        Self::capture_with_cache(task, Some(cache), deadline)
    }

    fn capture_with_cache(task: &std::fs::File, cache: Option<&super::namespace::NamespaceCache>,
        deadline: std::time::Instant) -> std::io::Result<Self>
    {
        use std::os::fd::AsRawFd;
        use super::objects;
        if std::time::Instant::now() >= deadline {
            return Err(std::io::Error::other("native mount snapshot deadline"));
        }
        let base = format!("/proc/self/fd/{}", task.as_raw_fd());
        let namespace = std::fs::File::open(format!("{base}/ns/mnt"))?;
        let namespace = match cache {
            Some(cache) => RetainedNamespace::Shared(cache.capture(namespace, deadline)?),
            None => RetainedNamespace::Owned(super::namespace::NamespaceSnapshot::capture(namespace, deadline)?),
        };
        let root = objects::pin_magic(format!("{base}/root"))?;
        if !namespace.same_namespace(&std::fs::File::open(format!("{base}/ns/mnt"))?)? {
            return Err(std::io::Error::other("native task mount namespace changed"));
        }
        let full_root = namespace.records().get(&objects::mount_id(&root)?)
            .is_some_and(|mount| mount.point == std::path::Path::new("/"))
            && std::fs::read_link(format!("/proc/self/fd/{}", root.as_raw_fd()))?
                == std::path::Path::new("/");
        Ok(Self { task: task.try_clone()?, root, namespace, full_root })
    }

    pub fn is_task(&self, task: &std::fs::File) -> std::io::Result<bool> {
        use super::objects;
        Ok(objects::identity(&self.task)? == objects::identity(task)?
            && objects::mount_id(&self.task)? == objects::mount_id(task)?)
    }

    pub fn recheck(&self, deadline: std::time::Instant) -> std::io::Result<()> {
        use std::os::fd::AsRawFd;
        use super::objects;
        let base = format!("/proc/self/fd/{}", self.task.as_raw_fd());
        let root = objects::pin_magic(format!("{base}/root"))?;
        if std::time::Instant::now() >= deadline
            || !self.namespace.same_namespace(&std::fs::File::open(format!("{base}/ns/mnt"))?)?
            || objects::identity(&root)? != objects::identity(&self.root)?
            || objects::mount_id(&root)? != objects::mount_id(&self.root)?
            || self.full_root && std::fs::read_link(format!("/proc/self/fd/{}", self.root.as_raw_fd()))?
                != std::path::Path::new("/")
        { return Err(std::io::Error::other("native task mount view changed")); }
        self.namespace.recheck(deadline)?;
        if !self.namespace.same_namespace(&std::fs::File::open(format!("{base}/ns/mnt"))?)? {
            return Err(std::io::Error::other("native task mount namespace changed"));
        }
        Ok(())
    }

    /// Reclose the pinned namespace, without reopening a departed task's proc entries.
    pub fn recheck_retained(&self, deadline: std::time::Instant) -> std::io::Result<()> {
        self.namespace.recheck(deadline)
    }

    pub fn mounts(&self) -> impl Iterator<Item = &super::namespace::NamespaceMount> {
        self.namespace.records().values()
    }

    pub fn mount(&self, id: u64) -> Option<&super::namespace::NamespaceMount> {
        self.namespace.records().get(&id)
    }

    pub fn namespace_id(&self) -> u64 { self.namespace.id() }

    pub fn covered_mount(&self, id: u64, deadline: std::time::Instant) -> std::io::Result<bool> {
        self.namespace.covered_mount(id, deadline)
    }

    pub fn pin_mount_root(&self, mount: &super::namespace::NamespaceMount, deadline: std::time::Instant)
        -> std::io::Result<NativeLocation>
    {
        use std::io;
        use super::{linux, objects};
        if !self.full_root { return Err(io::Error::other("mounted root changed or shadowed")); }
        let root = mount.root.path()?;
        if std::time::Instant::now() >= deadline
            || !canonical(root) || !canonical(&mount.point)
        { return Err(io::Error::other("unobservable mounted root")); }
        let relative = mount.point.strip_prefix("/").map_err(io::Error::other)?;
        let point = objects::pin_beneath(&self.root,
            if relative.as_os_str().is_empty() { std::ffi::OsStr::new(".") }
            else { relative.as_os_str() })?;
        let device = objects::identity(&point)?.0;
        let filesystem = linux::filesystem_type(&point)?;
        if !objects::native_filesystem_type(filesystem, device) || filesystem != mount.filesystem
            || objects::mount_id(&point)? != mount.id
            || device_pair(device) != (mount.device_major, mount.device_minor)
        { return Err(io::Error::other("mounted root changed or shadowed")); }
        Ok(NativeLocation { device, filesystem,
            path: root.clone(), _mountpoint: point })
    }

    pub fn pin_unlinked_directory_root(&self, mount: &super::namespace::NamespaceMount,
        deadline: std::time::Instant) -> std::io::Result<UnlinkedDirectoryRoot>
    {
        use std::io;
        if !self.full_root || !mount.root.is_unlinked() || self.mount(mount.id) != Some(mount)
            || std::time::Instant::now() >= deadline || !canonical(&mount.point)
        {
            return Err(io::Error::other("unobservable opening-unlinked directory mount root"));
        }
        let relative = mount.point.strip_prefix("/").map_err(io::Error::other)?;
        let root = super::objects::pin_beneath(&self.root,
            if relative.as_os_str().is_empty() { std::ffi::OsStr::new(".") }
            else { relative.as_os_str() })?;
        let metadata = root.metadata()?;
        if !metadata.is_dir() || metadata.nlink() != 0 {
            return Err(io::Error::other("unqualified unlinked directory mount root type or links"));
        }
        let filesystem = super::linux::filesystem_type(&root)?;
        if !unlinked_directory_filesystem(filesystem) {
            return Err(io::Error::other("unqualified unlinked directory mount filesystem"));
        }
        let (unique_mount_id, attributes, mask) = super::objects::unique_mount_identity(&root)?;
        if !unlinked_directory_attributes(filesystem, attributes, mask)
            || filesystem != mount.filesystem || unique_mount_id != mount.unique_id
            || device_pair(metadata.dev()) != (mount.device_major, mount.device_minor)
        {
            return Err(io::Error::other("unqualified unlinked directory mount root"));
        }
        let proof = UnlinkedDirectoryRoot { root,
            identity: (metadata.dev(), metadata.ino()), unique_mount_id, filesystem };
        Ok(proof)
    }

    /// A task can retain an exe/FD from before unshare(CLONE_NEWNS), whose
    /// original mount is absent from the cloned namespace. Resolve only that
    /// missing mount through the retained enrollment view, with its ordinary
    /// exact mount/inode reopen proof. A jailed root or any listed-but-hidden
    /// mount still takes the ordinary task-view failure path.
    pub fn location_with_enrolled(&self, file: &std::fs::File, enrolled: &Self,
        deadline: std::time::Instant) -> std::io::Result<NativeLocation>
    {
        if self.full_root && !self.namespace.records().contains_key(&super::objects::mount_id(file)?) {
            enrolled.location(file, deadline)
        } else {
            self.location(file, deadline)
        }
    }

    pub fn location(&self, file: &std::fs::File,
        deadline: std::time::Instant) -> std::io::Result<NativeLocation>
    {
    use std::fs;
    use std::io;
    use std::os::fd::AsRawFd;
    use super::{linux, objects};
    // Fixed phase labels only: never expose a foreign pathname or an underlying
    // error's Display text. These errors remain failures in production too.
    let unknown = |stage: &'static str| {
        #[cfg(holder_owned_vm_class_diagnostics)]
        eprintln!("worktree-holder-native-location-owned-vm reason={stage}");
        io::Error::other(format!("native mount backing unobservable or changed: phase={stage}"))
    };
    if !self.full_root { return Err(unknown("partial-task-root")); }
    if std::time::Instant::now() >= deadline { return Err(unknown("deadline")); }
    if !objects::native_filesystem(file)? {
        return Err(unknown("nonnative-filesystem"));
    }
    let held_mount = objects::mount_id(file)?;
    let mount = self.namespace.records().get(&held_mount).ok_or_else(|| unknown("held-mount-not-listed"))?;
    let root = mount.root.path()?;
    if !canonical(root) { return Err(unknown("noncanonical-mount-root")); }
    if !canonical(&mount.point) { return Err(unknown("noncanonical-mount-point")); }
    let task_root = &self.root;
    let point_relative = mount.point.strip_prefix("/").map_err(|_| unknown("mount-point-relative"))?;
    let point = objects::pin_beneath(task_root,
        if point_relative.as_os_str().is_empty() { std::ffi::OsStr::new(".") }
        else { point_relative.as_os_str() })?;
    let held_identity = objects::identity(file)?;
    if objects::mount_id(&point)? != held_mount {
        return Err(unknown("mount-point-mount-id"));
    }
    if objects::identity(&point)?.0 != held_identity.0 {
        return Err(unknown("mount-point-device"));
    }
    if device_pair(held_identity.0) != (mount.device_major, mount.device_minor) {
        return Err(unknown("mount-record-device"));
    }
    if linux::filesystem_type(&point)? != linux::filesystem_type(file)? {
        return Err(unknown("mount-point-filesystem"));
    }
    let spelling = fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
    let root_spelling = fs::read_link(format!("/proc/self/fd/{}", task_root.as_raw_fd()))?;
    let mut spellings = vec![spelling.clone()];
    if let Ok(relative) = spelling.strip_prefix(&root_spelling) {
        let inside = std::path::Path::new("/").join(relative);
        if inside != spelling { spellings.push(inside); }
    }
    let mut coordinate = None;
    // At most two spellings are considered. Preserve the first failed attempt
    // only if neither succeeds; a failed spelling is not itself an exclusion.
    let mut first_rejection: Option<(&'static str, Option<i32>)> = None;
    for spelling in spellings {
        if !canonical(&spelling) {
            first_rejection.get_or_insert(("noncanonical-held-spelling", None));
            continue;
        }
        let Ok(relative) = spelling.strip_prefix(&mount.point) else {
            first_rejection.get_or_insert(("held-spelling-outside-mount-point", None));
            continue;
        };
        let root_relative = spelling.strip_prefix("/").map_err(|_| unknown("held-spelling-relative"))?;
        let reopened = match objects::pin_beneath(task_root,
            if root_relative.as_os_str().is_empty() { std::ffi::OsStr::new(".") }
            else { root_relative.as_os_str() })
        {
            Ok(value) => value,
            Err(error) => {
                first_rejection.get_or_insert(("held-spelling-reopen", error.raw_os_error()));
                continue;
            }
        };
        if objects::identity(&reopened)? != held_identity {
            first_rejection.get_or_insert(("reopened-object-identity", None));
            continue;
        }
        if objects::mount_id(&reopened)? != held_mount {
            first_rejection.get_or_insert(("reopened-object-mount-id", None));
            continue;
        }
        let path = if relative.as_os_str().is_empty() { root.clone() }
            else { root.join(relative) };
        if !canonical(&path) { return Err(unknown("invalid-object-coordinate")); }
        if coordinate.as_ref().is_some_and(|previous| previous != &path) {
            return Err(unknown("ambiguous-object-coordinate"));
        }
        coordinate = Some(path);
    }
    // The held name is rechecked per object; the complete task mount snapshot
    // is rechecked once at the task boundary, not parsed for every open FD.
    if std::time::Instant::now() >= deadline { return Err(unknown("recheck-deadline")); }
    if objects::mount_id(file)? != held_mount {
        return Err(unknown("recheck-held-mount-id"));
    }
    if fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))? != spelling {
        return Err(unknown("recheck-held-spelling"));
    }
    let coordinate = coordinate.ok_or_else(|| {
        let (first, errno) = first_rejection.unwrap_or(("no-spelling", None));
        io::Error::other(format!(
            "native mount backing unobservable or changed: phase=no-reopenable-coordinate first={first} errno={errno:?}"))
    })?;
    Ok(NativeLocation { device: held_identity.0,
        filesystem: linux::filesystem_type(file)?,
        path: coordinate, _mountpoint: point })
}
}

pub fn native_location(file: &std::fs::File, task: &std::fs::File,
    deadline: std::time::Instant) -> std::io::Result<NativeLocation>
{
    let view = NativeView::capture(task, deadline)?;
    let location = view.location(file, deadline)?;
    view.recheck(deadline)?;
    Ok(location)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_native_coordinates_refuse_ambiguous_spellings() {
        for path in ["/pool//a", "/pool/../a", "/pool/./a", "/pool/a/", "relative", "/bad\nname"] {
            assert!(!canonical(std::path::Path::new(path)), "{path:?}");
        }
        assert!(canonical(std::path::Path::new("/")));
        assert!(canonical(std::path::Path::new("/pool/a b")));
        assert_eq!(device_pair(0x801), (8, 1));
        assert_eq!(device_pair(0x1000_0000), (0, 65536));
        for major in [0, 1, 0xfff, 0x1000, u32::MAX] {
            for minor in [0, 1, 0xff, 0x100, u32::MAX] {
                assert_eq!(device_pair(device_number(major, minor)), (major, minor));
            }
        }
    }

    #[test]
    fn preserves_actual_mount_identity_and_escaped_paths() {
        let graph = parse("12 9 0:32 /lib/config /config\\040space rw,noatime shared:7 - zfs rpool/state rw,xattr\n").unwrap();
        let mount = &graph[&12];
        assert_eq!(mount.parent, 9);
        assert_eq!(mount.point, PathBuf::from("/config space"));
        assert_eq!(mount.root.path().unwrap(), &PathBuf::from("/lib/config"));
        assert_eq!(mount.device_minor, 32);
        assert_eq!(mount.optional, ["shared:7"]);
    }

    #[test]
    fn namespace_object_syntax_never_grants_a_backing_coordinate() {
        let graph = parse("12 9 0:4 net:[4026532000] /netns rw - nsfs nsfs rw\n").unwrap();
        assert_eq!(graph[&12].root, super::super::namespace::NamespaceRoot::NamespaceObject {
            namespace: "net", inode: 4026532000,
        });
        assert!(graph[&12].root.path().is_err());
        for (root, kind) in [
            ("relative", "overlay"), ("net:[4026532000]", "overlay"),
            ("net:[0]", "nsfs"), ("net:[01]", "nsfs"),
            ("unknown:[42]", "nsfs"), ("net:[42]suffix", "nsfs"),
            ("/pool/../candidate", "overlay"),
        ] {
            assert!(parse(&format!("12 9 0:4 {root} /netns rw - {kind} source rw\n")).is_err());
        }
        assert!(parse("12 9 0:4 net:[42] relative rw - nsfs nsfs rw\n").is_err());
    }

    #[test]
    #[ignore = "requires controlled guest root with CAP_SYS_ADMIN and native mount queries"]
    fn owned_nsfs_bind_root_matches_native_snapshot_without_becoming_a_path() {
        use std::fs::File;
        use std::process::Command;
        use std::time::{Duration, Instant};
        use super::super::{namespace::NamespaceRoot, objects};
        const CHILD: &str = "HOLDER_OWNED_NSFS_ROOT_PROBE";
        const TEST: &str = "mounts::tests::owned_nsfs_bind_root_matches_native_snapshot_without_becoming_a_path";
        if std::env::var_os(CHILD).is_none() {
            let status = Command::new("unshare")
                .args(["--mount", "--propagation", "private"])
                .arg(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", TEST, "--nocapture"])
                .env(CHILD, "1").status().unwrap();
            assert!(status.success(), "owned kernel nsfs root probe failed");
            return;
        }
        struct OwnedBind(PathBuf);
        impl Drop for OwnedBind {
            fn drop(&mut self) {
                let _ = Command::new("umount").arg(&self.0).status();
                let _ = std::fs::remove_file(&self.0);
                let _ = std::fs::remove_dir(self.0.parent().unwrap());
            }
        }
        let directory = std::env::temp_dir().join(format!("holder-owned-nsfs-root-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let point = directory.join("namespace");
        File::create(&point).unwrap();
        let _owned = OwnedBind(point.clone());
        assert!(Command::new("mount").args(["--bind", "/proc/self/ns/net"])
            .arg(&point).status().unwrap().success());
        let object = File::open(&point).unwrap();
        let expected = File::open("/proc/thread-self/ns/net").unwrap();
        assert_eq!(objects::identity(&object).unwrap(), objects::identity(&expected).unwrap());
        assert_eq!(super::super::linux::filesystem_type(&object).unwrap(), 0x6e736673);
        let id = objects::mount_id(&object).unwrap();
        let text = objects::bounded_text("/proc/thread-self/mountinfo", 1_048_576).unwrap();
        let graph = parse(&text).unwrap();
        let record = graph.get(&id).unwrap();
        assert_eq!(record.point, point);
        assert_eq!(record.kind, "nsfs");
        assert_eq!(record.root, NamespaceRoot::NamespaceObject {
            namespace: "net", inode: objects::identity(&expected).unwrap().1,
        });
        assert!(record.root.path().is_err(), "text parsing cannot authorize a backing coordinate");
        let deadline = Instant::now() + Duration::from_secs(20);
        let task = objects::pin_magic("/proc/thread-self").unwrap();
        let view = NativeView::capture(&task, deadline).unwrap();
        let actual = view.mounts().find(|mount| mount.id == id).unwrap();
        assert_eq!(actual.filesystem, 0x6e736673);
        assert_eq!(actual.root, record.root);
        assert_eq!(actual.point, record.point);
        assert!(actual.root.path().is_err());
        assert!(view.location(&object, deadline).is_err(),
            "a namespace object must never become a native filesystem coordinate");
        view.recheck(deadline).unwrap();
    }

    #[test]
    fn refuses_truncated_ambiguous_and_duplicate_records() {
        let record = "12 9 0:32 / / rw - zfs rpool/state rw\n";
        assert!(parse(record.trim_end()).is_err());
        assert!(parse(&(record.to_owned() + record)).is_err());
        assert!(parse("12 9 0:32 / /bad\\000 rw - zfs rpool/state rw\n").is_err());
        assert!(parse("12 9 0:32 / /bad\\0 rw - zfs rpool/state rw\n").is_err());
        assert!(parse("12 9 0:32 relative / rw - zfs rpool/state rw\n").is_err());
        assert!(parse("12 9 0:32 / / rw - zfs rpool/state rw extra\n").is_err());
    }
}
