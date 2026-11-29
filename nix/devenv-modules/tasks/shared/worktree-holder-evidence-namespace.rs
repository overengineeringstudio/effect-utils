//! Whole-namespace kernel queries, never task-root-filtered mountinfo absence.
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;
use super::{linux, mounts, objects};

const LIMIT: usize = 4096;

#[derive(Debug, PartialEq, Eq)]
pub enum NamespaceRoot {
    Path(PathBuf),
    /// Kernel d_unlinked spelling only: an unhashed dentry need not be dead.
    /// Preserve the encoding, never expose its former name as a coordinate.
    Unlinked(PathBuf),
    NamespaceObject { namespace: &'static str, inode: u64 },
}

impl NamespaceRoot {
    pub fn path(&self) -> io::Result<&PathBuf> {
        match self {
            Self::Path(path) => Ok(path),
            Self::Unlinked(_) => Err(io::Error::other("unlinked mount root has no stable filesystem coordinate")),
            Self::NamespaceObject { .. } => Err(io::Error::other("namespace object is not a filesystem coordinate")),
        }
    }

    pub fn is_unlinked(&self) -> bool { matches!(self, Self::Unlinked(_)) }
}

pub(super) fn mount_root(bytes: &[u8], filesystem: u64, kind: &str) -> io::Result<NamespaceRoot> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::path::Path::new(std::ffi::OsStr::from_bytes(bytes));
    if mounts::canonical(path) { return Ok(NamespaceRoot::Path(path.to_owned())); }
    if bytes.len() <= 4096 && bytes.strip_suffix(b"//deleted")
        .is_some_and(|former| mounts::canonical(std::path::Path::new(std::ffi::OsStr::from_bytes(former))))
    {
        return Ok(NamespaceRoot::Unlinked(path.to_owned()));
    }
    // nsfs binds identify kernel namespace objects, not paths inside a filesystem.
    // Retain these records in the complete snapshot, never as native coordinates.
    if filesystem != 0x6e736673 || kind != "nsfs" { return Err(incomplete()); }
    let text = std::str::from_utf8(bytes).map_err(|_| incomplete())?;
    let (name, number) = text.split_once(":[").ok_or_else(incomplete)?;
    let namespace = match name {
        "mnt" => "mnt", "net" => "net", "user" => "user", "pid" => "pid",
        "uts" => "uts", "ipc" => "ipc", "cgroup" => "cgroup", "time" => "time",
        _ => return Err(incomplete()),
    };
    let number = number.strip_suffix(']').ok_or_else(incomplete)?;
    if number.starts_with('0') || number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return Err(incomplete());
    }
    let inode = number.parse::<u64>().map_err(|_| incomplete())?;
    Ok(NamespaceRoot::NamespaceObject { namespace, inode })
}

#[derive(Debug, PartialEq, Eq)]
pub struct NamespaceMount {
    pub unique_id: u64,
    pub unique_parent: u64,
    pub id: u64,
    pub parent: u64,
    pub device_major: u32,
    pub device_minor: u32,
    pub filesystem: u64,
    pub super_flags: u32,
    pub attributes: u64,
    pub propagation: u64,
    pub peer_group: u64,
    pub master: u64,
    pub root: NamespaceRoot,
    pub point: PathBuf,
    pub kind: String,
}

fn incomplete() -> io::Error { io::Error::other("incomplete kernel mount namespace snapshot") }
fn namespace_incomplete(id: u64, invariant: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!(
        "incomplete kernel mount namespace snapshot namespace={id} invariant={invariant}"))
}
fn bound(deadline: Instant) -> io::Result<()> {
    if Instant::now() >= deadline { return Err(incomplete()); }
    Ok(())
}
fn u32_at(bytes: &[u8], offset: usize) -> io::Result<u32> {
    Ok(u32::from_ne_bytes(bytes.get(offset..offset + 4).ok_or_else(incomplete)?
        .try_into().map_err(|_| incomplete())?))
}
fn u64_at(bytes: &[u8], offset: usize) -> io::Result<u64> {
    Ok(u64::from_ne_bytes(bytes.get(offset..offset + 8).ok_or_else(incomplete)?
        .try_into().map_err(|_| incomplete())?))
}
fn string_at(bytes: &[u8], offset: usize) -> io::Result<&[u8]> {
    let start = 512usize.checked_add(u32_at(bytes, offset)? as usize).ok_or_else(incomplete)?;
    let tail = bytes.get(start..).ok_or_else(incomplete)?;
    let end = tail.iter().position(|byte| *byte == 0).ok_or_else(incomplete)?;
    Ok(&tail[..end])
}
fn decode(bytes: &[u8], unique_id: u64, namespace_id: u64) -> io::Result<NamespaceMount> {
    // Keep malformed/missing fields fail-closed, but name the failed field:
    // statmount can legally omit requested strings (for example an unreachable
    // mount point). A generic decode error cannot distinguish that from ABI
    // drift or a changed native mount. Bound lexical diagnostics to 16 bytes.
    if bytes.len() < 512 {
        return Err(namespace_incomplete(namespace_id, format_args!(
            "decode-size-short actual={}", bytes.len())));
    }
    if u32_at(bytes, 0)? as usize != bytes.len() {
        return Err(namespace_incomplete(namespace_id, format_args!(
            "decode-size-mismatch actual={} declared={}", bytes.len(), u32_at(bytes, 0)?)));
    }
    let mask = u64_at(bytes, 8)?;
    if mask & linux::REQUIRED_MOUNT_FIELDS != linux::REQUIRED_MOUNT_FIELDS {
        return Err(namespace_incomplete(namespace_id, format_args!(
            "decode-mask size={} actual={mask:#x} required={:#x} missing={:#x}",
            bytes.len(), linux::REQUIRED_MOUNT_FIELDS, linux::REQUIRED_MOUNT_FIELDS & !mask)));
    }
    if u64_at(bytes, 40)? != unique_id {
        return Err(namespace_incomplete(namespace_id, format_args!(
            "decode-unique-id expected={unique_id} actual={}", u64_at(bytes, 40)?)));
    }
    if u64_at(bytes, 112)? != namespace_id {
        return Err(namespace_incomplete(namespace_id, format_args!(
            "decode-namespace-id actual={}", u64_at(bytes, 112)?)));
    }
    let id = u64::from(u32_at(bytes, 56)?);
    if id == 0 { return Err(namespace_incomplete(namespace_id, "decode-legacy-id-zero")); }
    let point_offset = u32_at(bytes, 108)?;
    let kind_offset = u32_at(bytes, 36)?;
    let root_offset = u32_at(bytes, 104)?;
    let filesystem = u64_at(bytes, 24)?;
    let point_bytes = string_at(bytes, 108)
        .map_err(|_| namespace_incomplete(namespace_id, format_args!(
            "decode-point-string size={} offset={point_offset}", bytes.len())))?;
    let point = PathBuf::from(std::ffi::OsString::from_vec(point_bytes.to_vec()));
    if !mounts::canonical(&point) {
        return Err(namespace_incomplete(namespace_id, format_args!(
            "decode-point-coordinate offset={point_offset} len={} prefix={:02x?}",
            point_bytes.len(), &point_bytes[..point_bytes.len().min(16)])));
    }
    let kind_bytes = string_at(bytes, 36)
        .map_err(|_| namespace_incomplete(namespace_id, format_args!(
            "decode-kind-string size={} offset={kind_offset}", bytes.len())))?;
    let kind = std::str::from_utf8(kind_bytes)
        .map_err(|_| namespace_incomplete(namespace_id, format_args!(
            "decode-kind-encoding offset={kind_offset} len={} prefix={:02x?}",
            kind_bytes.len(), &kind_bytes[..kind_bytes.len().min(16)])))?.to_owned();
    if kind.is_empty() { return Err(namespace_incomplete(namespace_id, "decode-kind-empty")); }
    let root_bytes = string_at(bytes, 104)
        .map_err(|_| namespace_incomplete(namespace_id, format_args!(
            "decode-root-string size={} offset={root_offset}", bytes.len())))?;
    let root = mount_root(root_bytes, filesystem, &kind)
        .map_err(|_| namespace_incomplete(namespace_id, format_args!(
            "decode-root-coordinate offset={root_offset} len={} filesystem={filesystem:#x} prefix={:02x?}",
            root_bytes.len(),
            &root_bytes[..root_bytes.len().min(16)])))?;
    Ok(NamespaceMount { unique_id, unique_parent: u64_at(bytes, 48)?, id,
        parent: u64::from(u32_at(bytes, 60)?), device_major: u32_at(bytes, 16)?,
        device_minor: u32_at(bytes, 20)?, filesystem: u64_at(bytes, 24)?,
        super_flags: u32_at(bytes, 32)?, attributes: u64_at(bytes, 64)?,
        propagation: u64_at(bytes, 72)?, peer_group: u64_at(bytes, 80)?,
        master: u64_at(bytes, 88)?, root, point, kind })
}

fn list_all(namespace: &File, namespace_id: u64, deadline: Instant) -> io::Result<BTreeSet<u64>> {
    let mut ids = BTreeSet::new();
    let mut page = [0u64; 256];
    let mut cursor = 0;
    loop {
        bound(deadline)?;
        let count = linux::list_mount_page(namespace, cursor, &mut page)?;
        if count == 0 { break; }
        for id in &page[..count] {
            if *id <= cursor || *id == u64::MAX || !ids.insert(*id) {
                return Err(namespace_incomplete(namespace_id, format_args!(
                    "list-order cursor={cursor} current={id}")));
            }
            cursor = *id;
            if ids.len() > LIMIT {
                return Err(namespace_incomplete(namespace_id, format_args!(
                    "list-limit actual={} limit={LIMIT}", ids.len())));
            }
        }
    }
    Ok(ids)
}

fn read_records(
    namespace: &File,
    deadline: Instant,
    mut visit: impl FnMut(NamespaceMount) -> io::Result<()>,
) -> io::Result<(u64, usize)> {
    bound(deadline)?;
    let id = linux::mount_namespace_id(namespace)?;
    let before = linux::mount_namespace_info(namespace)?;
    if before.namespace_id != id {
        return Err(namespace_incomplete(id, format_args!("opening-identity actual={}", before.namespace_id)));
    }
    if before.mounts == 0 || before.mounts as usize > LIMIT {
        return Err(namespace_incomplete(id, format_args!("opening-count actual={} limit={LIMIT}", before.mounts)));
    }
    let ids = list_all(namespace, id, deadline)?;
    // LSMT_ROOT itself still applies reachability filtering. The independent
    // nsfs count includes all namespace mounts except the kernel's internal
    // root: a filtered/partial list cannot serve as complete evidence.
    if ids.len() != before.mounts as usize {
        return Err(namespace_incomplete(id, format_args!(
            "complete-list listed={} counted={}", ids.len(), before.mounts)));
    }
    let mut buffer = linux::MountBuffer::new();
    for unique_id in &ids {
        bound(deadline)?;
        let record = decode(linux::stat_mount(namespace, *unique_id, &mut buffer)?, *unique_id, id)
            .map_err(|error| namespace_incomplete(id, format_args!(
                "decode-record unique_id={unique_id} error={error}")))?;
        visit(record)?;
    }
    let after = linux::mount_namespace_info(namespace)?;
    if after != before {
        return Err(namespace_incomplete(id, format_args!(
            "scan-count-changed before={} after={} after_namespace={}",
            before.mounts, after.mounts, after.namespace_id)));
    }
    let after_id = linux::mount_namespace_id(namespace)?;
    if after_id != id {
        return Err(namespace_incomplete(id, format_args!("scan-identity-changed actual={after_id}")));
    }
    let closing_ids = list_all(namespace, id, deadline)?;
    if closing_ids != ids {
        return Err(namespace_incomplete(id, format_args!(
            "scan-membership-changed opening={} closing={}", ids.len(), closing_ids.len())));
    }
    bound(deadline)?;
    Ok((id, ids.len()))
}

fn mount_route(records: &BTreeMap<u64, NamespaceMount>, ancestor: u64,
    descendant: u64, deadline: Instant) -> io::Result<Option<&NamespaceMount>>
{
    let Some(mut mount) = records.get(&descendant) else { return Ok(None); };
    for _ in 0..=records.len() {
        bound(deadline)?;
        if mount.id == ancestor || mount.parent == ancestor { return Ok(Some(mount)); }
        if mount.parent == mount.id { return Ok(None); }
        let Some(parent) = records.get(&mount.parent) else { return Ok(None); };
        mount = parent;
    }
    Err(incomplete())
}

fn covered_mount(records: &BTreeMap<u64, NamespaceMount>, id: u64,
    deadline: Instant) -> io::Result<bool>
{
    let mount = records.get(&id).ok_or_else(incomplete)?;
    for cover in records.values() {
        bound(deadline)?;
        if cover.id == id || !mount.point.starts_with(&cover.point)
            || mount_route(records, cover.id, id, deadline)?.is_some()
        { continue; }
        let Some(route) = mount_route(records, cover.parent, id, deadline)? else { continue; };
        if route.id == cover.parent { return Ok(true); }
        // At shared ancestry, the shorter mount point dominates. A mount
        // already hidden by the target's actual route cannot hide that target.
        if route.point == cover.point { return Err(incomplete()); }
        if route.point.starts_with(&cover.point) { return Ok(true); }
    }
    Ok(false)
}

pub struct NamespaceSnapshot {
    namespace: File,
    identity: objects::Identity,
    id: u64,
    records: BTreeMap<u64, NamespaceMount>,
}

impl NamespaceSnapshot {
    pub fn capture(namespace: File, deadline: Instant) -> io::Result<Self> {
        let identity = objects::identity(&namespace)?;
        let mut records = BTreeMap::new();
        let (id, _) = read_records(&namespace, deadline, |record| {
            if records.insert(record.id, record).is_some() { return Err(incomplete()); }
            Ok(())
        })?;
        Ok(Self { namespace, identity, id, records })
    }

    pub fn records(&self) -> &BTreeMap<u64, NamespaceMount> { &self.records }
    pub fn id(&self) -> u64 { self.id }

    pub fn covered_mount(&self, id: u64, deadline: Instant) -> io::Result<bool> {
        covered_mount(&self.records, id, deadline).map_err(|error|
            namespace_incomplete(self.id, format_args!(
                "topology mount={id} deadline_elapsed={} error={error}", Instant::now() >= deadline)))
    }

    pub fn same_namespace(&self, namespace: &File) -> io::Result<bool> {
        Ok(objects::identity(namespace)? == self.identity
            && linux::mount_namespace_id(namespace)? == self.id)
    }

    pub fn recheck(&self, deadline: Instant) -> io::Result<()> {
        if objects::identity(&self.namespace)? != self.identity {
            return Err(namespace_incomplete(self.id, "retained-fd-identity"));
        }
        let (id, count) = read_records(&self.namespace, deadline, |record| {
            let Some(expected) = self.records.get(&record.id) else {
                return Err(namespace_incomplete(self.id, format_args!("record-added mount={}", record.id)));
            };
            if expected != &record {
                // Report field names and native IDs, never filesystem path data.
                let changed: Vec<_> = [
                    ("unique-id", expected.unique_id != record.unique_id),
                    ("parent", expected.parent != record.parent || expected.unique_parent != record.unique_parent),
                    ("device", expected.device_major != record.device_major || expected.device_minor != record.device_minor),
                    ("filesystem", expected.filesystem != record.filesystem || expected.kind != record.kind),
                    ("super-flags", expected.super_flags != record.super_flags),
                    ("attributes", expected.attributes != record.attributes),
                    ("propagation", expected.propagation != record.propagation || expected.peer_group != record.peer_group || expected.master != record.master),
                    ("root", expected.root != record.root),
                    ("point", expected.point != record.point),
                ].into_iter().filter_map(|(name, changed)| changed.then_some(name)).collect();
                return Err(namespace_incomplete(self.id, format_args!(
                    "record-changed mount={} fields={}", record.id, changed.join(","))));
            }
            Ok(())
        }).map_err(|error| {
            // Preserve native errno/kind for existing typed discharge paths.
            if error.raw_os_error().is_some() { return error; }
            io::Error::new(error.kind(), format!(
                "incomplete kernel mount namespace snapshot namespace={} invariant=closing-scan deadline_elapsed={} error={error}",
                self.id, Instant::now() >= deadline))
        })?;
        if id != self.id || count != self.records.len() {
            return Err(namespace_incomplete(self.id, format_args!(
                "closing-inventory actual_namespace={id} opening_count={} closing_count={count}",
                self.records.len())));
        }
        Ok(())
    }
}

/// Request-owned reuse only. Every proof closure must recheck_all; no TTL,
/// process-global cache, partial enumeration or count-only validation.
pub struct NamespaceCache {
    epoch: Rc<Cell<u64>>,
    snapshots: RefCell<BTreeMap<objects::Identity, Rc<CachedNamespace>>>,
}

pub(super) struct CachedNamespace {
    snapshot: NamespaceSnapshot,
    epoch: std::rc::Weak<Cell<u64>>,
    validated: Cell<u64>,
}

impl CachedNamespace {
    pub(super) fn snapshot(&self) -> &NamespaceSnapshot { &self.snapshot }

    pub(super) fn recheck(&self, deadline: Instant) -> io::Result<()> {
        if Instant::now() >= deadline {
            return Err(namespace_incomplete(self.snapshot.id(), "cached-closure-deadline"));
        }
        let owner = self.epoch.upgrade()
            .ok_or_else(|| namespace_incomplete(self.snapshot.id(), "request-owner-gone"))?;
        let epoch = owner.get();
        if self.validated.get() != epoch {
            self.snapshot.recheck(deadline)?;
            self.validated.set(epoch);
        }
        Ok(())
    }
}

impl NamespaceCache {
    pub fn new() -> Self {
        Self { epoch: Rc::new(Cell::new(1)), snapshots: RefCell::new(BTreeMap::new()) }
    }

    pub(super) fn capture(&self, namespace: File, deadline: Instant)
        -> io::Result<Rc<CachedNamespace>>
    {
        bound(deadline)?;
        let identity = objects::identity(&namespace)?;
        if let Some(snapshot) = self.snapshots.borrow().get(&identity) {
            if !snapshot.snapshot.same_namespace(&namespace)? {
                return Err(namespace_incomplete(snapshot.snapshot.id(), "cache-identity"));
            }
            return Ok(Rc::clone(snapshot));
        }
        let snapshot = NamespaceSnapshot::capture(namespace, deadline)?;
        let snapshot = Rc::new(CachedNamespace { snapshot, epoch: Rc::downgrade(&self.epoch),
            validated: Cell::new(self.epoch.get()) });
        self.snapshots.borrow_mut().insert(identity, Rc::clone(&snapshot));
        Ok(snapshot)
    }

    pub fn recheck_all(&self, deadline: Instant) -> io::Result<()> {
        if Instant::now() >= deadline {
            return Err(io::Error::other(
                "incomplete kernel mount namespace snapshot scope=all invariant=closure-deadline"));
        }
        self.epoch.set(self.epoch.get().checked_add(1).ok_or_else(||
            io::Error::other("incomplete kernel mount namespace snapshot scope=all invariant=epoch-overflow"))?);
        // Compare every record and the independently counted full namespace,
        // once per namespace per closure, even if its original task departed.
        for snapshot in self.snapshots.borrow().values() { snapshot.recheck(deadline)?; }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> Vec<u8> {
        let mut bytes = vec![0u8; 522];
        bytes[..4].copy_from_slice(&522u32.to_ne_bytes());
        bytes[8..16].copy_from_slice(&linux::REQUIRED_MOUNT_FIELDS.to_ne_bytes());
        bytes[40..48].copy_from_slice(&0x1_0000_000bu64.to_ne_bytes());
        bytes[56..60].copy_from_slice(&5u32.to_ne_bytes());
        bytes[112..120].copy_from_slice(&19u64.to_ne_bytes());
        bytes[108..112].copy_from_slice(&2u32.to_ne_bytes());
        bytes[36..40].copy_from_slice(&4u32.to_ne_bytes());
        bytes[512..].copy_from_slice(b"/\0/\0tmpfs\0");
        bytes
    }

    #[test]
    fn unlinked_kernel_root_encoding_is_opaque_and_never_a_path() {
        let encoded = b"/nix/store/owned-source//deleted";
        let root = mount_root(encoded, 0xef53, "ext4").unwrap();
        assert!(root.is_unlinked());
        assert!(root.path().is_err(), "former spelling must never authorize membership");
        assert_eq!(root, NamespaceRoot::Unlinked(PathBuf::from(
            std::ffi::OsString::from_vec(encoded.to_vec()))));
        for malformed in [b"/a/../b//deleted".as_slice(), b"relative//deleted", b"//deleted"] {
            assert!(mount_root(malformed, 0xef53, "ext4").is_err());
        }
        let mut bytes = record();
        bytes[104..108].copy_from_slice(&10u32.to_ne_bytes());
        bytes.extend_from_slice(encoded);
        bytes.push(0);
        let size = bytes.len() as u32;
        bytes[..4].copy_from_slice(&size.to_ne_bytes());
        let decoded = decode(&bytes, 0x1_0000_000b, 19).unwrap();
        assert_eq!(decoded.root, root);
        assert_ne!(decode(&record(), 0x1_0000_000b, 19).unwrap().root, decoded.root,
            "a linked-to-unlinked transition still changes the sealed record");
    }

    fn topology_mount(id: u64, parent: u64, point: &str) -> NamespaceMount {
        let mut mount = decode(&record(), 0x1_0000_000b, 19).unwrap();
        mount.id = id;
        mount.parent = parent;
        mount.unique_id = id + 100;
        mount.unique_parent = parent + 100;
        mount.point = PathBuf::from(point);
        mount
    }

    #[test]
    fn covered_mounts_require_dominating_kernel_topology() {
        let mut records: BTreeMap<_, _> = [
            topology_mount(1, 0, "/"),
            topology_mount(2, 1, "/home/alice"),
            topology_mount(3, 2, "/home/alice/store"),
            topology_mount(4, 1, "/home"),
            topology_mount(5, 4, "/home/alice/store"),
        ].into_iter().map(|mount| (mount.id, mount)).collect();
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        for id in [2, 3] { assert!(covered_mount(&records, id, deadline).unwrap()); }
        for id in [1, 4, 5] { assert!(!covered_mount(&records, id, deadline).unwrap()); }
        // A mount attached under the new covering mount remains visible, even
        // where an older, hidden tree has the identical pathname.
        records.insert(6, topology_mount(6, 5, "/home/alice/store"));
        assert!(covered_mount(&records, 5, deadline).unwrap());
        assert!(!covered_mount(&records, 6, deadline).unwrap());
        // Equal-point competitors without an ordered ancestry are not proof.
        records.insert(7, topology_mount(7, 1, "/home"));
        assert!(covered_mount(&records, 4, deadline).is_err());
        assert!(covered_mount(&records, 99, deadline).is_err());
        assert!(covered_mount(&records, 3, Instant::now()).is_err());
    }

    #[test]
    fn codec_keeps_unique_and_legacy_ids_distinct() {
        let decoded = decode(&record(), 0x1_0000_000b, 19).unwrap();
        assert_eq!(decoded.unique_id, 0x1_0000_000b);
        assert_eq!(decoded.id, 5);
        assert_eq!(decoded.root, NamespaceRoot::Path(PathBuf::from("/")));
        assert_eq!(decoded.point, PathBuf::from("/"));
        assert_eq!(decoded.kind, "tmpfs");
    }

    #[test]
    fn namespace_objects_are_retained_without_becoming_path_coordinates() {
        let root = mount_root(b"net:[4026533279]", 0x6e736673, "nsfs").unwrap();
        assert_eq!(root, NamespaceRoot::NamespaceObject { namespace: "net", inode: 4026533279 });
        assert!(root.path().is_err());
        for bytes in [
            b"net:[0]".as_slice(), b"net:[01]", b"net:[-1]", b"net:[1]/",
            b"net:[1]\n", b"net:[18446744073709551616]", b"other:[1]",
            b"net:[]", b"net:[1", b"relative",
        ] {
            assert!(mount_root(bytes, 0x6e736673, "nsfs").is_err());
        }
        assert!(mount_root(b"net:[1]", 0x01021994, "tmpfs").is_err());
        assert!(mount_root(b"net:[1]", 0x6e736673, "tmpfs").is_err());
        assert!(mount_root(b"../escape", 0x6e736673, "nsfs").is_err());
    }

    #[test]
    fn malformed_or_incomplete_kernel_records_never_become_evidence() {
        let valid = record();
        assert!(decode(&valid[..511], 0x1_0000_000b, 19).is_err());
        assert!(decode(&valid, 0x1_0000_000c, 19).is_err());
        assert!(decode(&valid, 0x1_0000_000b, 20).is_err());
        for (offset, replacement) in [
            (0, 521u32), (56, 0), (104, u32::MAX), (108, u32::MAX), (36, u32::MAX),
        ] {
            let mut bytes = valid.clone();
            bytes[offset..offset + 4].copy_from_slice(&replacement.to_ne_bytes());
            assert!(decode(&bytes, 0x1_0000_000b, 19).is_err());
        }
        let mut missing = valid.clone();
        missing[8..16].copy_from_slice(&(linux::REQUIRED_MOUNT_FIELDS & !0x40).to_ne_bytes());
        assert!(decode(&missing, 0x1_0000_000b, 19).is_err());
        let mut relative = valid.clone();
        relative[512] = b'x';
        assert!(decode(&relative, 0x1_0000_000b, 19).is_err());
        let mut unterminated = valid;
        unterminated[521] = b'x';
        assert!(decode(&unterminated, 0x1_0000_000b, 19).is_err());
    }

    #[test]
    fn decoder_reports_missing_kernel_fields_without_accepting_partial_records() {
        for bit in [0x01, 0x02, 0x08, 0x10, 0x20, 0x40] {
            let mut bytes = record();
            bytes[8..16].copy_from_slice(&(linux::REQUIRED_MOUNT_FIELDS & !bit).to_ne_bytes());
            let error = decode(&bytes, 0x1_0000_000b, 19).unwrap_err().to_string();
            assert!(error.contains("invariant=decode-mask size=522")
                && error.contains("required=0x7b")
                && error.contains(&format!("missing={bit:#x}")), "{error}");
        }
    }

    #[test]
    fn decoder_bounds_lexical_diagnostics_and_distinguishes_changed_mounts() {
        for (offset, field) in [(104, "root"), (108, "point")] {
            let mut bytes = record();
            let start = 512 + u32_at(&bytes, offset).unwrap() as usize;
            bytes[start] = b'x';
            let error = decode(&bytes, 0x1_0000_000b, 19).unwrap_err().to_string();
            assert!(error.contains(&format!("invariant=decode-{field}-coordinate")), "{error}");
            assert!(!error.contains("x/"));
        }
        let mut malformed = record();
        malformed[108..112].copy_from_slice(&10u32.to_ne_bytes());
        malformed.extend_from_slice(&[b'x'; 4096]);
        malformed.push(0);
        let size = malformed.len() as u32;
        malformed[..4].copy_from_slice(&size.to_ne_bytes());
        let error = decode(&malformed, 0x1_0000_000b, 19).unwrap_err().to_string();
        assert!(error.contains("offset=10 len=4096 prefix=[78, 78"));
        assert_eq!(error.matches("78").count(), 16, "{error}");
        let nested = namespace_incomplete(19, format_args!(
            "closing-scan deadline_elapsed=false error={}",
            namespace_incomplete(19, format_args!(
                "decode-record unique_id={} error={error}", 0x1_0000_000bu64))));
        assert!(nested.to_string().len() < 512);
        let original = decode(&record(), 0x1_0000_000b, 19).unwrap();
        let mut changed = record();
        changed[108..112].copy_from_slice(&10u32.to_ne_bytes());
        changed.extend_from_slice(b"/changed\0");
        changed[..4].copy_from_slice(&531u32.to_ne_bytes());
        // A genuine native mount change remains distinguishable by the full
        // record comparison used by closing proof, never normalized away.
        let decoded = decode(&changed, 0x1_0000_000b, 19).unwrap();
        assert_ne!(original, decoded);
    }

    #[test]
    #[ignore = "requires isolated Linux root with unshare and mount"]
    fn actual_namespace_cache_rechecks_complete_records() {
        const ROOT: &str = "HOLDER_NAMESPACE_CACHE_PROBE_ROOT";
        const TEST: &str = "namespace::tests::actual_namespace_cache_rechecks_complete_records";
        let deadline = Instant::now() + std::time::Duration::from_secs(20);
        let Some(root) = std::env::var_os(ROOT) else {
            use std::os::unix::fs::DirBuilderExt;
            struct OwnedDirectory(PathBuf);
            impl Drop for OwnedDirectory {
                fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
            }
            let path = std::env::temp_dir().join(format!("holder-namespace-cache-{}-{}",
                std::process::id(), linux::boot_time_ns().unwrap()));
            std::fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            let root = OwnedDirectory(path);
            for name in ["source", "target"] { std::fs::create_dir(root.0.join(name)).unwrap(); }
            let status = std::process::Command::new("unshare")
                .args(["--mount", "--propagation", "private"])
                .arg(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--ignored", "--test-threads=1"])
                .env(ROOT, &root.0).status().unwrap();
            assert!(status.success(), "owned private-namespace cache probe failed");
            return;
        };
        let root = PathBuf::from(root);
        let namespace = File::open("/proc/thread-self/ns/mnt").unwrap();
        let parent = worktree_holder_proc::process::process(std::process::id()).unwrap().parent;
        let parent_namespace = File::open(format!("/proc/{parent}/ns/mnt")).unwrap();
        assert_ne!(objects::identity(&namespace).unwrap(), objects::identity(&parent_namespace).unwrap(),
            "never mount in the parent host namespace");
        let cache = NamespaceCache::new();
        let first = cache.capture(namespace, deadline).unwrap();
        assert!(first.snapshot().records().values().all(|mount| mount.peer_group == 0),
            "all mount propagation must be private before the owned bind");
        let second = cache.capture(File::open("/proc/thread-self/ns/mnt").unwrap(), deadline).unwrap();
        assert!(Rc::ptr_eq(&first, &second), "reuse only within the same request owner");
        let separate = NamespaceCache::new().capture(
            File::open("/proc/thread-self/ns/mnt").unwrap(), deadline).unwrap();
        assert!(!Rc::ptr_eq(&first, &separate), "no process-global cache");
        assert!(separate.recheck(deadline).is_err(), "a retained snapshot cannot outlive its request owner");
        cache.recheck_all(deadline).unwrap();
        assert!(std::process::Command::new("mount").arg("--bind")
            .arg(root.join("source")).arg(root.join("target")).status().unwrap().success());
        let error = cache.recheck_all(deadline).unwrap_err();
        let message = error.to_string();
        assert!(message.contains(&format!("namespace={}", first.snapshot().id()))
            && message.contains("invariant="),
            "changed namespace must HOLD with its exact native identity and failed invariant: {message}");
        // This process exits its private namespace before the parent removes
        // its owned empty directories; no host mount is changed or detached.
    }
}
