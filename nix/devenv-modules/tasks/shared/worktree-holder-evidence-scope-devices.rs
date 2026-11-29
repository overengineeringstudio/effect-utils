//! Conservative physical-source alias coverage; never an admission mechanism.
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io;
use std::path::PathBuf;
use std::time::Instant;
use super::{Scope, bound, mounts, protocol};

pub(super) struct CandidateView {
    pub view: mounts::NativeView,
    locations: Vec<mounts::NativeLocation>,
    pub devices: BTreeSet<u64>,
    // Actual selected (device, mount-ID) contributions, not all same-device
    // records. The enclosing native view retains their namespace identity.
    pub ledger_origins: Vec<(u64, u64)>,
    unlinked_roots: BTreeMap<u64, mounts::UnlinkedDirectoryRoot>,
}

impl CandidateView {
    pub fn capture(task: &File, scopes: &[Scope], cache: &super::super::namespace::NamespaceCache,
        deadline: Instant) -> io::Result<Self>
    {
        let view = mounts::NativeView::capture_cached(task, cache, deadline)?;
        Self::from_view(view, scopes, deadline)
    }

    pub fn from_view(view: mounts::NativeView, scopes: &[Scope], deadline: Instant) -> io::Result<Self> {
        let mut unlinked_roots = BTreeMap::new();
        for mount in view.mounts() {
            bound(deadline)?;
            if mount.root.is_unlinked() {
                // Opening-only native authority, never the former path text.
                // A file, live directory or excluded filesystem stays UNKNOWN.
                unlinked_roots.insert(mount.id, view.pin_unlinked_directory_root(mount, deadline)?);
            }
        }
        let mut aliases = BTreeSet::<PathBuf>::new();
        for mount in view.mounts() {
            bound(deadline)?;
            if unlinked_roots.contains_key(&mount.id) { continue; }
            for scope in scopes {
                bound(deadline)?;
                if mounts::device_pair(scope.location.device) != (mount.device_major, mount.device_minor) {
                    continue;
                }
                let root = mount.root.path()?;
                if !mounts::canonical(root) || !mounts::canonical(&mount.point) {
                    return Err(io::Error::other("noncanonical candidate scope mount"));
                }
                let alias = if let Ok(relative) = scope.location.path.strip_prefix(root) {
                    if relative.as_os_str().is_empty() { mount.point.clone() }
                    else { mount.point.join(relative) }
                } else if root.starts_with(&scope.location.path) {
                    mount.point.clone()
                } else { continue };
                if !mounts::canonical(&alias) {
                    return Err(io::Error::other("noncanonical candidate scope alias"));
                }
                aliases.insert(alias);
                if aliases.len() > protocol::MAX_REFERENCES {
                    return Err(io::Error::other("candidate scope alias capacity"));
                }
            }
        }
        let mut locations = Vec::new();
        let mut devices = BTreeSet::new();
        let mut ledger_origins = Vec::new();
        for mount in view.mounts() {
            bound(deadline)?;
            let mut selected = false;
            for alias in &aliases {
                bound(deadline)?;
                // Include covering ancestors too: a masked candidate can only
                // enlarge this inventory, never create a false disjointness.
                if mount.point.starts_with(alias) || alias.starts_with(&mount.point) {
                    selected = true;
                    break;
                }
            }
            if !selected { continue; }
            if unlinked_roots.contains_key(&mount.id) {
                // Preserve mountpoint/parent/child hazards and the device.
                // Only this record's own physical-root subtree was discharged.
                devices.insert(mounts::device_number(mount.device_major, mount.device_minor));
                ledger_origins.push((mounts::device_number(mount.device_major, mount.device_minor), mount.id));
                continue;
            }
            let location = match view.pin_mount_root(mount, deadline) {
                Ok(location) => location,
                Err(error) => {
                    if !view.covered_mount(mount.id, deadline)? { return Err(error); }
                    // A covered mount has no reopenable pathname. Keep its
                    // physical device and complete, rechecked kernel record;
                    // do not invent a NativeLocation or discard its coverage.
                    devices.insert(mounts::device_number(mount.device_major, mount.device_minor));
                    ledger_origins.push((mounts::device_number(mount.device_major, mount.device_minor), mount.id));
                    continue;
                }
            };
            devices.insert(location.device);
            ledger_origins.push((location.device, mount.id));
            locations.push(location);
        }
        let result = Self { view, locations, devices, ledger_origins, unlinked_roots };
        result.recheck(deadline)?;
        Ok(result)
    }

    pub fn has_unlinked_directory_root(&self, mount_id: u64) -> bool {
        self.unlinked_roots.contains_key(&mount_id)
    }

    pub fn recheck(&self, deadline: Instant) -> io::Result<()> {
        self.view.recheck(deadline)?;
        self.recheck_locations(deadline)?;
        self.view.recheck(deadline)
    }

    pub fn recheck_retained(&self, deadline: Instant) -> io::Result<()> {
        self.view.recheck_retained(deadline)?;
        self.recheck_locations(deadline)?;
        self.view.recheck_retained(deadline)
    }

    fn recheck_locations(&self, deadline: Instant) -> io::Result<()> {
        for proof in self.unlinked_roots.values() { proof.recheck(deadline)?; }
        for location in &self.locations {
            bound(deadline)?;
            let current = self.view.location(location.object(), deadline)?;
            if current.device != location.device || current.filesystem != location.filesystem
                || current.path != location.path
            {
                return Err(io::Error::other("candidate scope mount mapping changed"));
            }
        }
        Ok(())
    }
}

pub(super) struct ScopeLedger {
    devices: BTreeSet<u64>,
    captured: usize,
    retained: usize,
    frozen: bool,
    // Complete immutable kernel snapshots, shared by namespace identity. Never
    // cache a ledger-relative boolean: newly registered devices must veto it.
    namespace_devices: BTreeMap<u64, BTreeSet<u64>>,
}

impl ScopeLedger {
    pub fn new(mut devices: BTreeSet<u64>, enrolled: &CandidateView) -> Self {
        devices.extend(enrolled.devices.iter().copied());
        Self { devices, captured: 0, retained: 0, frozen: false, namespace_devices: BTreeMap::new() }
    }

    pub fn register(&mut self, view: &CandidateView) -> io::Result<()> {
        self.register_devices(&view.devices)
    }

    fn register_devices(&mut self, devices: &BTreeSet<u64>) -> io::Result<()> {
        // Closure may observe a genuinely new task. Its real native view may
        // contribute ownership, but never enlarge the frozen physical scope.
        if self.frozen && !devices.is_subset(&self.devices) {
            return Err(io::Error::other("closing task expands frozen candidate scope"));
        }
        let captured = self.captured.checked_add(1)
            .ok_or_else(|| io::Error::other("candidate scope contribution capacity"))?;
        if !self.frozen {
            self.devices.extend(devices.iter().copied());
        }
        self.captured = captured;
        Ok(())
    }

    pub fn retain(&mut self) -> io::Result<()> {
        if self.retained >= self.captured {
            return Err(io::Error::other("candidate scope contribution ownership changed"));
        }
        self.retained += 1;
        Ok(())
    }

    pub fn freeze(&mut self, cache_empty: bool) -> io::Result<()> {
        if !cache_empty || self.captured != self.retained {
            return Err(io::Error::other("candidate scope contribution is not retained"));
        }
        self.frozen = true;
        Ok(())
    }

    pub fn require_frozen(&self) -> io::Result<()> {
        if !self.frozen { return Err(io::Error::other("candidate scope inventory is not frozen")); }
        Ok(())
    }

    pub fn contains(&self, device: u64) -> bool { self.devices.contains(&device) }

    pub fn devices(&self) -> &BTreeSet<u64> { &self.devices }

    pub fn namespace_disjoint(&mut self, view: &mounts::NativeView, deadline: Instant) -> io::Result<bool> {
        if !self.namespace_devices.contains_key(&view.namespace_id()) {
            let mut devices = BTreeSet::new();
            for mount in view.mounts() {
                bound(deadline)?;
                devices.insert(mounts::device_number(mount.device_major, mount.device_minor));
            }
            self.namespace_devices.insert(view.namespace_id(), devices);
        }
        bound(deadline)?;
        Ok(self.namespace_devices[&view.namespace_id()].is_disjoint(&self.devices))
    }

    /// Devices only grow until freeze; cardinality therefore changes on every
    /// possible invalidation of an earlier scope-relative negative.
    pub fn mapping_proof_revision(&self) -> (usize, bool) { (self.devices.len(), self.frozen) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_admission_preserves_frozen_devices_and_charges_ownership() {
        let mut ledger = ScopeLedger {
            devices: BTreeSet::from([7, 11]),
            captured: 0,
            retained: 0,
            frozen: true,
            namespace_devices: BTreeMap::new(),
        };
        ledger.register_devices(&BTreeSet::from([11])).unwrap();
        assert_eq!(ledger.devices, BTreeSet::from([7, 11]));
        assert_eq!(ledger.captured, 1);
        assert!(ledger.freeze(true).is_err());
        ledger.retain().unwrap();
        ledger.freeze(true).unwrap();
        assert!(ledger.retain().is_err());
        assert!(ledger.register_devices(&BTreeSet::from([11, 13])).is_err());
        assert_eq!(ledger.devices, BTreeSet::from([7, 11]));
        assert_eq!((ledger.captured, ledger.retained), (1, 1));
    }

    #[test]
    fn mapping_proof_revision_invalidates_growth_and_collection_to_closing() {
        let mut ledger = ScopeLedger { devices: BTreeSet::from([7]),
            captured: 0, retained: 0, frozen: false, namespace_devices: BTreeMap::new() };
        let first = ledger.mapping_proof_revision();
        ledger.register_devices(&BTreeSet::from([7])).unwrap();
        ledger.retain().unwrap();
        assert_eq!(ledger.mapping_proof_revision(), first);
        ledger.register_devices(&BTreeSet::from([7, 11])).unwrap();
        ledger.retain().unwrap();
        let expanded = ledger.mapping_proof_revision();
        assert_ne!(expanded, first, "new backing invalidates cached scope-negative mappings");
        ledger.freeze(true).unwrap();
        assert_ne!(ledger.mapping_proof_revision(), expanded);
    }
}
