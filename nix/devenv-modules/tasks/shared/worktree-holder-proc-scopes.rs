//! Retained proc scopes and native resources, extracted from the production census.
//! Failed proofs remain unqualified evidence; callers never treat errors as absence.
//! Native KCMP_FILES/KCMP_VM classes share physical pins and closing seals,
//! never task membership or task-specific namespace/reference authority.
//! Five unpublished pair-repair passes belong to a process resource phase.
//! Missing-before-pin or pair exhaustion invokes three lifetime process-closing
//! passes; successful passes also consume this retained-work budget. Every old
//! pin remains qualified through final closure; a new phase cannot refund it.
//! map_files directory iteration is not a VMA snapshot. Repeated ranges,
//! disappeared entries and changed native objects require a fresh pinned
//! mapping set with a before/after membership and per-object identity seal.
//! At most three mapping recaptures are shared by a retained memory class
//! (never reset by a resource phase). The originating process's cumulative
//! repair budget is also retained across cross-TGID aliases. All old/new pins
//! survive; every repair requires native-negative proof with fresh charges.
//! Denied optional admission comparisons require independent full captures;
//! failed established class proofs, positives, UNKNOWN and exhausted churn HOLD.
use std::cell::{Cell, RefCell};
use std::fs::{self, File};
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::rc::Rc;
use std::collections::{BTreeSet, HashMap};
use std::ops::Deref;
use std::path::Path;
use std::time::Instant;
use super::{linux, objects, process};
use super::objects::Identity;
use super::process::Process;

const TASK_LIMIT: usize = 262144;
const OBJECT_LIMIT: usize = 1048576;
const FD_SNAPSHOT_PASSES: usize = 5;
const PROCESS_CLOSING_PASSES: usize = 3;
const SHARED_MEMBERSHIP_PASSES: usize = 16;

/// Resource semantics and the actual task scope must accompany native proof:
/// siblings may have private files/fs/mount contexts.
#[derive(Clone, Copy)]
pub enum ResourceKind { Root, Cwd, Exe, Fd, Map }

/// `fresh` charges a newly retained pin to the transaction-wide budget.
/// Mapping pins reserve that same budget before transaction retention, so
/// their native classification always receives `fresh = false`.
/// Success means authenticated native negative, never unknown or positive.
/// None requests the strict snapshot contract, with no closing repair.
pub type NativeNegativeProof<'a> = dyn NativeProof + 'a;

pub trait NativeProof {
    fn object(&mut self, task: &TaskScope, held: &Held, kind: ResourceKind, fresh: bool)
        -> io::Result<()>;

    /// Only fixed native objects excluded by the current candidate device graph
    /// may avoid reopening a live FD slot. The slot's inode identity and both
    /// membership observations still close; unsupported proof keeps full seals.
    fn fixed_descriptor_disjoint(&mut self, _held: &Held) -> io::Result<bool> { Ok(false) }

    /// Sharing is opt-in: ordinary callbacks keep per-pin qualification and
    /// proof. A batch override must bind its verdict to the actual task view.
    fn descriptors(&mut self, task: &TaskScope, _references: &References,
        snapshot: &Rc<DescriptorSnapshot>, fresh: bool) -> io::Result<()> {
        self.descriptor_witness(task, snapshot, fresh)
    }

    /// Exceptional physical-table witnesses cannot borrow another member's
    /// References/view cache. Every pin still needs the actual task's proof.
    fn descriptor_witness(&mut self, task: &TaskScope,
        snapshot: &Rc<DescriptorSnapshot>, fresh: bool) -> io::Result<()> {
        // The generic callback has no cumulative reservation for non-pin
        // observations. Only an explicit bounded batch proof may accept them.
        if !snapshot.closed.is_empty() || !snapshot.unqualified.is_empty() {
            return Err(io::Error::other("descriptor observation reservation unavailable"));
        }
        for (_, held) in snapshot.iter() {
            qualify_object(held)?;
            self.object(task, held, ResourceKind::Fd, fresh).map_err(descriptor_proof_error)?;
        }
        Ok(())
    }

    /// A physical snapshot is cumulatively reserved before retention and
    /// physically qualified once before classification. The default still
    /// requires per-pin native proof; overrides may share that proof vector.
    fn mappings(&mut self, task: &TaskScope, _references: &References,
        snapshot: &Rc<MappingSnapshot>) -> io::Result<()> {
        snapshot.qualify()?;
        for (_, held) in snapshot.iter() {
            self.object(task, held, ResourceKind::Map, false).map_err(descriptor_proof_error)?;
        }
        Ok(())
    }
}
impl<F> NativeProof for F
where F: FnMut(&TaskScope, &Held, ResourceKind, bool) -> io::Result<()> {
    fn object(&mut self, task: &TaskScope, held: &Held, kind: ResourceKind, fresh: bool)
        -> io::Result<()> { self(task, held, kind, fresh) }
}

/// Closed kernel spellings, not a prefix or anonymous-filesystem exemption.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AnonymousKernelObject {
    BpfMap, BpfProgram, BpfLink, Btf, BpfStats, EventFd, TimerFd, SignalFd, Epoll, Inotify,
    PidFd, UserfaultFd, PerfEvent, IoUring, Fanotify, Unrecognized,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KernelObjectPathClass { NonPathKernelObject, PathBearingOrUnknown }

impl AnonymousKernelObject {
    fn path_class(self) -> KernelObjectPathClass {
        match self {
            Self::BpfMap | Self::BpfProgram | Self::BpfLink | Self::Btf | Self::BpfStats | Self::EventFd
            | Self::TimerFd | Self::SignalFd | Self::Epoll | Self::Inotify
            | Self::PidFd | Self::UserfaultFd | Self::PerfEvent =>
                KernelObjectPathClass::NonPathKernelObject,
            Self::IoUring | Self::Fanotify | Self::Unrecognized =>
                KernelObjectPathClass::PathBearingOrUnknown,
        }
    }
}

fn anonymous_kernel_object(name: &Path) -> AnonymousKernelObject {
    match name.to_str() {
        Some("anon_inode:bpf-map") => AnonymousKernelObject::BpfMap,
        Some("anon_inode:bpf-prog") => AnonymousKernelObject::BpfProgram,
        Some("anon_inode:bpf-link" | "anon_inode:bpf_link") => AnonymousKernelObject::BpfLink,
        Some("anon_inode:btf") => AnonymousKernelObject::Btf,
        Some("anon_inode:bpf-stats") => AnonymousKernelObject::BpfStats,
        Some("anon_inode:[eventfd]") => AnonymousKernelObject::EventFd,
        Some("anon_inode:[timerfd]") => AnonymousKernelObject::TimerFd,
        Some("anon_inode:[signalfd]") => AnonymousKernelObject::SignalFd,
        Some("anon_inode:[eventpoll]") => AnonymousKernelObject::Epoll,
        Some("anon_inode:inotify") => AnonymousKernelObject::Inotify,
        Some("anon_inode:[pidfd]" | "anon_inode:pidfd") => AnonymousKernelObject::PidFd,
        Some("anon_inode:[userfaultfd]" | "anon_inode:userfaultfd") => AnonymousKernelObject::UserfaultFd,
        Some("anon_inode:[perf_event]") => AnonymousKernelObject::PerfEvent,
        Some("anon_inode:[io_uring]") => AnonymousKernelObject::IoUring,
        Some("anon_inode:[fanotify]" | "anon_inode:fanotify") => AnonymousKernelObject::Fanotify,
        _ => AnonymousKernelObject::Unrecognized,
    }
}

/// Only these kernel-generated names may witness a slot closed before its
/// native open. Pinned-object classification is deliberately broader and must
/// never be reused here (pidfs, BPF, perf, inotify and userfaultfd stay strict).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ObservedClosedKind { Socket, Pipe, EventFd, TimerFd, SignalFd, Epoll }

fn observed_closed_kind(name: &Path) -> Option<ObservedClosedKind> {
    let name = name.to_str()?;
    // The longest kernel spelling is socket:[<20 decimal u64 digits>].
    if name.len() > 29 { return None; }
    let numbered = |prefix| name.strip_prefix(prefix).and_then(|rest| rest.strip_suffix(']'))
        .is_some_and(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
            && number.parse::<u64>().is_ok());
    if numbered("socket:[") { return Some(ObservedClosedKind::Socket); }
    if numbered("pipe:[") { return Some(ObservedClosedKind::Pipe); }
    match name {
        "anon_inode:[eventfd]" => Some(ObservedClosedKind::EventFd),
        "anon_inode:[timerfd]" => Some(ObservedClosedKind::TimerFd),
        "anon_inode:[signalfd]" => Some(ObservedClosedKind::SignalFd),
        "anon_inode:[eventpoll]" => Some(ObservedClosedKind::Epoll),
        _ => None,
    }
}

#[derive(Debug)]
struct ClosedDescriptorObservation {
    number: u32,
    kind: ObservedClosedKind,
    task: u32,
    start: u64,
}

#[cfg(test)]
mod anonymous_object_tests {
    #[test]
    fn anonymous_kind_is_closed_and_typed() {
        use super::{AnonymousKernelObject as Object, KernelObjectPathClass as Class};
        for (name, object) in [
            ("anon_inode:bpf-map", Object::BpfMap),
            ("anon_inode:bpf-prog", Object::BpfProgram),
            ("anon_inode:bpf-link", Object::BpfLink),
            ("anon_inode:bpf_link", Object::BpfLink),
            ("anon_inode:btf", Object::Btf),
            ("anon_inode:bpf-stats", Object::BpfStats),
            ("anon_inode:[eventfd]", Object::EventFd),
            ("anon_inode:[timerfd]", Object::TimerFd),
            ("anon_inode:[signalfd]", Object::SignalFd),
            ("anon_inode:[eventpoll]", Object::Epoll),
            ("anon_inode:inotify", Object::Inotify),
            ("anon_inode:[pidfd]", Object::PidFd),
            ("anon_inode:pidfd", Object::PidFd),
            ("anon_inode:[userfaultfd]", Object::UserfaultFd),
            ("anon_inode:userfaultfd", Object::UserfaultFd),
            ("anon_inode:[perf_event]", Object::PerfEvent),
        ] {
            let actual = super::anonymous_kernel_object(std::path::Path::new(name));
            assert_eq!(actual, object);
            assert_eq!(actual.path_class(), Class::NonPathKernelObject);
        }
        for name in [
            "anon_inode:[io_uring]", "anon_inode:[fanotify]", "anon_inode:fanotify",
            "anon_inode:bpf-map-unknown", "anon_inode:bpf-prog/child",
            "anon_inode:[btf]", "anon_inode:btf-unknown", "anon_inode:btf/child",
            "anon_inode:[bpf_link]", "anon_inode:bpf_link-unknown", "anon_inode:bpf_link/child",
            "anon_inode:[bpf-stats]", "anon_inode:bpf-stats-unknown", "anon_inode:bpf-stats/child",
            "/untrusted/proc-link-target",
        ] {
            assert_eq!(super::anonymous_kernel_object(std::path::Path::new(name)).path_class(),
                Class::PathBearingOrUnknown);
        }
        use std::os::unix::ffi::OsStrExt;
        let non_utf8 = std::ffi::OsStr::from_bytes(b"anon_inode:bpf-map\xff");
        assert_eq!(super::anonymous_kernel_object(std::path::Path::new(non_utf8)), Object::Unrecognized);
    }

    #[test]
    fn linux_6_18_62_unapproved_emitter_inventory_stays_unknown() {
        // Reviewed inventory, not an anonymous-filesystem admission rule.
        use super::KernelObjectPathClass::PathBearingOrUnknown;
        for suffix in [
            "kvm-htab", "kvm-spapr-tce", "[papr-hvpipe]", "[papr-platform-dump]",
            "[papr-indices]", "[papr-physical-attestation]", "[papr-vpd]",
            "binder_alloc_kunit", "[vtpms]", "sync_file", "gpio-linehandle",
            "gpio-line", "gpio-event", "drm", "syncobj_file", "kfd_smi_ev",
            "[i915_perf]", "i915.gem", "[xe_eu_stall]", "[xe_oa]",
            "mshv_vp", "mshv_partition", "iio:buffer", "iio:event",
            "[infinibandevent]", "[devx_async_cmd]", "[devx_async_event]",
            "[iommufd-pgfault]", "[iommufd-viommu-event]", "[iommufd_test_staccess]",
            "request", "ntsync", "tee_shm", "[vduse-domain]", "[vfio-device]",
            "hisi_acc_vf_mig", "mlx5vf_mig", "pds_vfio_lm", "qat_vf_mig",
            "virtiovf_mig", "ne-vm", "[fscontext]", "[cachefiles]", "[fanotify]",
            "[io_uring]", "[io_uring_mock]", "seccomp notify", "bpf_iter",
            "mtty_mig", "[landlock-ruleset]", "[kvm-gmem]", "kvm-vm-stats", "kvm-vm",
            "kvm-vfio", "kvm-arm-vgic-its", "kvm-arm-vgic-v2", "kvm-arm-vgic-v3",
            "kvm-loongarch-eiointc", "kvm-loongarch-ipi", "kvm-loongarch-pch-pic",
            "kvm-xics", "kvm-xive", "kvm-xive-native", "kvm-mpic", "kvm-riscv-aia",
            "kvm-flic", "future-unknown",
        ] {
            let name = format!("anon_inode:{suffix}");
            assert_eq!(super::anonymous_kernel_object(std::path::Path::new(&name)).path_class(),
                PathBearingOrUnknown, "{suffix}");
        }
        for id in 0..128 {
            let name = format!("anon_inode:snd-utimer{id}");
            assert_eq!(super::anonymous_kernel_object(std::path::Path::new(&name)).path_class(),
                PathBearingOrUnknown);
        }
        for id in [0, 1, 127, i32::MAX] {
            for prefix in ["kvm-vcpu:", "kvm-vcpu-stats:"] {
                let name = format!("anon_inode:{prefix}{id}");
                assert_eq!(super::anonymous_kernel_object(std::path::Path::new(&name)).path_class(),
                    PathBearingOrUnknown);
            }
        }
    }
}

/// A pidfd is acquired before any fallible task/resource discovery. Readiness
/// proves death of that exact process generation, not absence of a numeric PID.
pub struct ProcessWitness {
    pub pid: u32,
    pidfd: OwnedFd,
    scope: File,
}
impl ProcessWitness {
    /// None means native pidfd_open ESRCH plus an absent /proc re-pin. It may
    /// discharge departure only under the census's sealed global-selection
    /// model; it is not a witness covering any later numeric-PID generation.
    pub fn capture(pid: u32, deadline: Instant) -> io::Result<Option<Self>> {
        deadline_check(deadline)?;
        let scope = match objects::pin_magic(format!("/proc/{pid}")) {
            Ok(scope) => Some(scope),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let pidfd = match linux::pin_process(pid) {
            Ok(pidfd) => pidfd,
            Err(error) if error.raw_os_error() == Some(3) => {
                return match objects::pin_magic(format!("/proc/{pid}")) {
                    Err(absent) if absent.kind() == io::ErrorKind::NotFound => Ok(None),
                    Err(other) => Err(other),
                    Ok(_) => Err(io::Error::other("process appeared during absence proof")),
                };
            }
            Err(error) => return Err(error),
        };
        let scope = scope.ok_or_else(|| io::Error::other("process appeared during witness pin"))?;
        let witness = Self { pid, pidfd, scope };
        if !witness.covers_current(deadline)? && !witness.terminated()? {
            return Err(io::Error::other("process generation changed during witness pin"));
        }
        Ok(Some(witness))
    }
    pub fn terminated(&self) -> io::Result<bool> { linux::pidfd_terminated(&self.pidfd) }
    /// Exit of the pinned generation, with no live numeric-PID replacement.
    /// Missing proc alone is never evidence: pidfd readiness is mandatory.
    pub fn departed_without_replacement(&self, deadline: Instant) -> io::Result<bool> {
        deadline_check(deadline)?;
        if !self.terminated()? { return Ok(false); }
        match objects::pin_magic(format!("/proc/{}", self.pid)) {
            Ok(current) => Ok(objects::identity(&current)? == objects::identity(&self.scope)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
            Err(error) => Err(error),
        }
    }
    pub fn covers_current(&self, deadline: Instant) -> io::Result<bool> {
        deadline_check(deadline)?;
        match objects::pin_magic(format!("/proc/{}", self.pid)) {
            Ok(current) => Ok(objects::identity(&current)? == objects::identity(&self.scope)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }
    pub fn discover(&self, deadline: Instant) -> io::Result<ProcessScope> {
        if self.terminated()? { return Err(io::Error::from(io::ErrorKind::NotFound)); }
        let captured = match ProcessScope::discover(self.pid, deadline) {
            Err(error) if process_lifecycle_error(&error) && self.terminated()? => {
                return Err(io::Error::from(io::ErrorKind::NotFound));
            }
            result => result?,
        };
        if !self.covers_current(deadline)? || self.terminated()? {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        Ok(captured)
    }
}

#[derive(Debug)]
pub struct TaskMembershipChanged;
impl std::fmt::Display for TaskMembershipChanged {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("new live task not captured")
    }
}
impl std::error::Error for TaskMembershipChanged {}
pub fn task_membership_changed(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|cause| cause.is::<TaskMembershipChanged>())
}

#[derive(Debug)]
struct TaskGenerationReused;
impl std::fmt::Display for TaskGenerationReused {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("retained task number now names a different generation")
    }
}
impl std::error::Error for TaskGenerationReused {}

#[derive(Clone, Copy, Debug)]
enum MappingGenerationChanged {
    IncompleteCapture,
    Membership,
    Object,
    Closing,
}
impl std::fmt::Display for MappingGenerationChanged {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(match self {
            Self::IncompleteCapture => "incomplete mapping capture",
            Self::Membership => "task mapping membership changed",
            Self::Object => "process mapping object changed",
            Self::Closing => "task mappings changed during closing seal",
        })
    }
}
impl std::error::Error for MappingGenerationChanged {}

#[derive(Debug)]
struct ProcessGenerationChanged;
impl std::fmt::Display for ProcessGenerationChanged {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("process generation changed")
    }
}
impl std::error::Error for ProcessGenerationChanged {}
#[derive(Debug)]
enum ResourceProofFailure {
    Descriptor(io::Error),
    MappingClosing { passes: usize, cause: io::Error },
}
impl ResourceProofFailure {
    fn cause(&self) -> &io::Error {
        match self {
            Self::Descriptor(cause) | Self::MappingClosing { cause, .. } => cause,
        }
    }
}
impl std::fmt::Display for ResourceProofFailure {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Descriptor(cause) => write!(out, "unqualified descriptor snapshot: {cause}"),
            Self::MappingClosing { passes, cause } => write!(out,
                "process mapping closing passes exhausted (passes={passes}, last-failure={cause})"),
        }
    }
}
impl std::error::Error for ResourceProofFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> { Some(self.cause()) }
}
/// Only native absence/ESRCH or a typed generation boundary may be discharged
/// by a retained whole-group pidfd. Context preserves the native cause without
/// allowing the request-level retry to discard unqualified object capabilities.
pub fn process_lifecycle_error(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(3)
        || error.get_ref().is_some_and(|cause| cause.is::<ProcessGenerationChanged>())
        || error.get_ref().is_some_and(|cause| cause.is::<MappingGenerationChanged>())
        || error.get_ref().and_then(|cause| cause.downcast_ref::<ResourceProofFailure>())
            .is_some_and(|failure| process_lifecycle_error(failure.cause()))
}

#[derive(Debug)]
pub struct MembershipRoundDiagnostic {
    pub added: usize,
    pub shared_additions: usize,
    pub rejection: Option<MembershipRejection>,
    pub new_departures: usize,
    pub charged_departures: usize,
    pub ordinary_used: usize,
    pub exempt_used: usize,
    pub error: Option<(io::ErrorKind, Option<i32>)>,
    pub exhausted: bool,
}

#[derive(Debug)]
pub enum MembershipRejection {
    Discovery,
    Departure { tid: u32 },
    UncapturedDeparture { tid: u32 },
    Comparison { tid: u32, representative: u32, cause: SharingRejection },
    NoAddition,
}

#[derive(Debug)]
pub enum SharingRejection {
    Tgid,
    Uids,
    TaskPin,
    NamespaceCount,
    Namespace { index: usize },
    Seal { stage: &'static str, kind: io::ErrorKind, errno: Option<i32> },
    Kcmp { resource: &'static str, equal: bool, kind: Option<io::ErrorKind>, errno: Option<i32> },
    #[cfg(test)]
    InjectedFailure,
}

#[derive(Debug)]
pub struct ClosingDiagnostic {
    pub epoch: u64,
    pub pass: usize,
    pub stage: &'static str,
    pub tid: u32,
    pub pairs_used: usize,
    pub pair_limit: usize,
    pub kind: io::ErrorKind,
    pub errno: Option<i32>,
    pub cause: String,
}

pub struct ProcessScope {
    pub identity: Process,
    pidfd: OwnedFd,
    pub scope: File,
    pub tasks: Vec<TaskScope>,
    task_indices: HashMap<u32, usize>,
    file_classes: Vec<FileClass>,
    task_file_class: Vec<usize>,
    resource_epoch: Rc<Cell<u64>>,
    resource_phase_active: Rc<Cell<bool>>,
    closing_passes: Cell<usize>,
    closing_counts: Cell<ClosingCounts>,
    fd_repair_passes: Cell<usize>,
    mapping_passes: Rc<Cell<usize>>,
    memory_classes: Rc<MemoryClasses>,
    task_memory_class: RefCell<Vec<Option<MemoryAlias>>>,
    preferred_memory_class: RefCell<Option<Rc<MemoryClass>>>,
    membership_passes: usize,
    shared_membership_passes: usize,
    departure_charged: Vec<bool>,
    membership_diagnostics: Vec<MembershipRoundDiagnostic>,
    closing_diagnostics: RefCell<Vec<ClosingDiagnostic>>,
    closing_diagnostics_omitted: Cell<usize>,
}

pub struct TaskScope {
    pub tgid: u32,
    pub identity: Process,
    pub uids: [u32; 4],
    pub scope: File,
    /// Top-level /proc/<tid>; nested task directories do not expose map_files.
    pub mapping_scope: File,
    pub namespaces: Vec<File>,
    // One authenticated physical task pin, shared with class/context witnesses.
    // None preserves the distinct pre-PIDFD_THREAD group/task-list fallback.
    task_pin: Option<Rc<OwnedFd>>,
}

/// Pins survive until the owner drops the snapshot. No descriptor contents are read.
pub struct References {
    pub root: Option<Held>,
    pub cwd: Option<Held>,
    pub exe: Option<Held>,
    pub descriptors: Rc<DescriptorSnapshot>,
    pub mappings: Rc<MappingSnapshot>,
    memory: MemoryAlias,
    table: Rc<DescriptorTable>,
    /// Full-process follow-up pins remain alive with the selected snapshot.
    closing_witness: RefCell<Vec<(usize, References)>>,
    no_mm: bool,
}

/// A retained native enrollment for sharing mapping *classification*, not
/// logical references. MM equality alone never grants another task's fs view.
pub struct MappingContext {
    memory: MemoryAlias,
    mappings: Rc<MappingSnapshot>,
    generation: usize,
    task: TaskScope,
    resources: [Option<Held>; 3],
}
impl MappingContext {
    fn present(&self, deadline: Instant) -> io::Result<bool> {
        if !self.memory.class.members.borrow()[self.memory.member].present(deadline)? {
            return Ok(false);
        }
        self.memory.recheck(deadline)?;
        self.task.recheck(deadline)?;
        recheck_mapping_context_resources(&self.task, &self.resources, deadline)?;
        Ok(true)
    }

    pub fn covers(&self, task: &TaskScope, references: &References, deadline: Instant)
        -> io::Result<bool> {
        if !Rc::ptr_eq(&self.memory.class, &references.memory.class)
            || !Rc::ptr_eq(&self.mappings, &references.mappings)
            || self.generation != references.mapping_generation()
            || self.task.uids != task.uids || !self.present(deadline)?
        { return Ok(false); }
        task.recheck(deadline)?;
        references.memory.recheck(deadline)?;
        let selected = [&references.root, &references.cwd, &references.exe];
        for (retained, selected) in self.resources.iter().zip(selected) {
            match (retained, selected) {
                (Some(a), Some(b)) if a.identity == b.identity && a.mount == b.mount
                    && a.directory == b.directory => (),
                (None, None) => (),
                _ => return Ok(false),
            }
        }
        if self.task.namespaces.len() != task.namespaces.len() { return Ok(false); }
        for (a, b) in self.task.namespaces.iter().zip(&task.namespaces) {
            if objects::identity(a)? != objects::identity(b)? { return Ok(false); }
        }
        let same = match linux::same_filesystem_context(self.task.identity.pid, task.identity.pid) {
            Ok(same) => same,
            // Unavailable optimization never substitutes a shared negative.
            Err(error) if matches!(error.raw_os_error(), Some(1 | 13 | 38 | 95)) => false,
            Err(error) => return Err(error),
        };
        if !same { return Ok(false); }
        references.recheck_mapping_context(task, deadline)?;
        if !self.present(deadline)? {
            return Err(io::Error::other("mapping proof context departed during native comparison"));
        }
        Ok(true)
    }
}

fn recheck_mapping_context_resources(task: &TaskScope, resources: &[Option<Held>; 3],
    deadline: Instant) -> io::Result<()> {
    for (name, retained) in ["root", "cwd", "exe"].into_iter().zip(resources) {
        match retained {
            Some(held) => held.recheck(format!("{}/{name}", scope_path(&task.scope)), deadline)?,
            None => match Held::pin(format!("{}/{name}", scope_path(&task.scope)), deadline) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(error),
                Ok(_) => return Err(io::Error::other("mapping context gained task resource")),
            },
        }
    }
    Ok(())
}

/// A physical set of O_PATH pins. Rc copies ownership, never kernel FDs.
pub struct DescriptorSnapshot {
    pins: Vec<(u32, Held)>,
    closed: Vec<ClosedDescriptorObservation>,
    unqualified: Vec<File>,
    charged: Cell<bool>,
    qualified: Cell<bool>,
}
impl Deref for DescriptorSnapshot {
    type Target = Vec<(u32, Held)>;
    fn deref(&self) -> &Self::Target { &self.pins }
}
impl DescriptorSnapshot {
    fn new(pins: Vec<(u32, Held)>) -> Rc<Self> {
        Rc::new(Self { pins, closed: Vec::new(), unqualified: Vec::new(),
            charged: Cell::new(false), qualified: Cell::new(false) })
    }
    fn claim_charge(&self) -> bool { !self.charged.replace(true) }
    /// Closed-slot observations and unsuccessfully qualified native pins are
    /// retained work too; reserve them before any classification can fail.
    pub fn object_count(&self) -> usize { self.pins.len() + self.closed.len() + self.unqualified.len() }
    /// Kernel object type/filesystem are immutable for these retained pins.
    /// Candidate membership and every task/slot seal remain phase-specific.
    pub fn qualify(&self, deadline: Instant) -> io::Result<()> {
        if self.qualified.get() { return Ok(()); }
        if !self.unqualified.is_empty() {
            return Err(io::Error::other("unqualified retained descriptor pin"));
        }
        for (_, held) in self.iter() {
            deadline_check(deadline)?;
            qualify_object(held)?;
        }
        self.qualified.set(true);
        Ok(())
    }
    fn prove(self: &Rc<Self>, task: &TaskScope, references: &References,
        repair: &mut Option<&mut NativeNegativeProof<'_>>, fresh: bool) -> io::Result<()> {
        let proof = repair.as_mut().ok_or_else(|| io::Error::other("missing native descriptor proof"))?;
        let charge = fresh && self.claim_charge();
        proof.descriptors(task, references, self, charge).map_err(descriptor_proof_error)
    }
    fn prove_witness(self: &Rc<Self>, task: &TaskScope,
        repair: &mut Option<&mut NativeNegativeProof<'_>>) -> io::Result<()> {
        let proof = repair.as_mut().ok_or_else(|| io::Error::other("missing native descriptor witness proof"))?;
        let charge = self.claim_charge();
        proof.descriptor_witness(task, self, charge).map_err(descriptor_proof_error)
    }
}
struct DescriptorTable {
    initial: Rc<DescriptorSnapshot>,
    repairs: RefCell<Vec<Rc<DescriptorSnapshot>>>,
    missing: Cell<bool>,
    sealed_epoch: Cell<u64>,
}
struct FileClass {
    representative: usize,
    members: Vec<usize>,
    table: RefCell<Option<Rc<DescriptorTable>>>,
    collected_epoch: Cell<u64>,
}

/// Bounded by the census task budget and owned by one census transaction.
/// No numeric PID or memory-class seal escapes its retained native witnesses.
pub struct MemoryClasses {
    classes: RefCell<Vec<Rc<MemoryClass>>>,
    epoch: Cell<u64>,
    members: Cell<usize>,
    comparison_available: Cell<bool>,
    budget: Rc<MappingBudget>,
}
impl MemoryClasses {
    pub fn new() -> Rc<Self> {
        Self::with_budget(Rc::new(Cell::new(0)), OBJECT_LIMIT)
    }

    /// Share the census's cumulative physical-pin authority, including pins
    /// retained by failed captures and by post-emission alias closure.
    pub fn with_budget(count: Rc<Cell<usize>>, limit: usize) -> Rc<Self> {
        Rc::new(Self { classes: RefCell::new(Vec::new()), epoch: Cell::new(0),
            members: Cell::new(0), comparison_available: Cell::new(true),
            budget: Rc::new(MappingBudget { count, limit }) })
    }

    /// Close every retained member once at a complete transaction boundary.
    /// ProcessScope closes only its own aliases; callers sharing this registry
    /// must also perform this seal after all process/resource closures.
    /// There is no epoch exemption: every call repeats the native proofs.
    pub fn recheck(&self, deadline: Instant) -> io::Result<()> {
        deadline_check(deadline)?;
        for class in self.classes.borrow().iter() { class.recheck(deadline)?; }
        deadline_check(deadline)
    }
}

struct MappingBudget {
    count: Rc<Cell<usize>>,
    limit: usize,
}
impl MappingBudget {
    fn reserve(&self, pins: usize) -> io::Result<()> {
        let total = self.count.get().checked_add(pins)
            .ok_or_else(|| io::Error::other("object count overflow"))?;
        if total > self.limit { return Err(io::Error::other("object census capacity")); }
        self.count.set(total);
        Ok(())
    }
}

pub struct MappingSnapshot {
    pins: Vec<(String, Held)>,
    qualified: Cell<bool>,
    deadline: Instant,
}
impl Deref for MappingSnapshot {
    type Target = Vec<(String, Held)>;
    fn deref(&self) -> &Self::Target { &self.pins }
}
impl MappingSnapshot {
    fn new(pins: Vec<(String, Held)>, budget: &MappingBudget, deadline: Instant) -> io::Result<Rc<Self>> {
        // Reservation precedes transaction ownership, not successful caller
        // classification. Failure drops these local, uncommitted pins.
        budget.reserve(pins.len())?;
        Ok(Rc::new(Self { pins, qualified: Cell::new(false), deadline }))
    }

    /// The immutable native pins are checked once, including changed-object
    /// witnesses. Failed/UNKNOWN pins remain retained and cumulatively charged.
    pub fn qualify(&self) -> io::Result<()> {
        if self.qualified.get() { return Ok(()); }
        for (_, held) in &self.pins {
            deadline_check(self.deadline)?;
            #[cfg(test)]
            MAPPING_QUALIFICATION_WORK.with(|work| work.set(work.get() + 1));
            let qualified: io::Result<()> = (|| {
                if !held.file.metadata()?.is_file() || linux::filesystem_type(&held.file)? == 0x09041934 {
                    return Err(io::Error::other("unqualified mapped kernel object"));
                }
                Ok(())
            })();
            qualified.map_err(descriptor_proof_error)?;
        }
        self.qualified.set(true);
        Ok(())
    }
}
struct MemoryClass {
    members: RefCell<Vec<MemoryMember>>,
    representative: Cell<Option<usize>>,
    initial: RefCell<Option<Rc<MappingSnapshot>>>,
    repairs: RefCell<Vec<Rc<MappingSnapshot>>>,
    incomplete: Cell<bool>,
    passes: Rc<Cell<usize>>,
    budget: Rc<MappingBudget>,
    sealed_epoch: Cell<u64>,
}
/// Independent pins let a cross-TGID class outlive its original representative.
/// Handoff requires native departure, never a stale numeric-PID comparison.
struct MemoryMember {
    identity: Process,
    tgid: u32,
    scope: File,
    mapping_scope: File,
    leader: Process,
    pidfd: OwnedFd,
    task_pin: Option<Rc<OwnedFd>>,
    group: File,
    resource_epoch: Rc<Cell<u64>>,
    resource_phase_active: Rc<Cell<bool>>,
    generation_epoch: Cell<u64>,
}
impl MemoryMember {
    // Parentage is ownership metadata, not an mm-generation identity. A live
    // native-pinned task can be reparented without changing pid/start or mm.
    // TaskScope/runtime policy still use their stronger ownership identity.
    fn same_generation(&self, current: &Process) -> bool {
        current.pid == self.identity.pid && current.start == self.identity.start
    }
    fn departed(&self, deadline: Instant) -> io::Result<bool> {
        deadline_check(deadline)?;
        if let Some(pin) = &self.task_pin {
            if linux::pidfd_terminated(&**pin)? { return Ok(true); }
        }
        proven_task_departure(&self.leader, &self.pidfd, &self.group, self.identity.pid, deadline)
    }
    fn present(&self, deadline: Instant) -> io::Result<bool> {
        deadline_check(deadline)?;
        #[cfg(test)]
        MEMORY_CLASS_WORK.with(|work| { let (members, comparisons) = work.get();
            work.set((members + 1, comparisons)); });
        if let Some(pin) = &self.task_pin {
            if linux::pidfd_terminated(&**pin)? { return Ok(false); }
        }
        if linux::pidfd_terminated(&self.pidfd)? { return Ok(false); }
        // The retained thread pidfd binds this exact start-time generation.
        // Cache only proc-generation/dir seals within its owner's active pass;
        // credentials, namespaces, class comparisons and both pidfd polls stay
        // fresh. Older kernels without PIDFD_THREAD never use this shortcut.
        if self.task_pin.is_some() && self.resource_phase_active.get()
            && self.generation_epoch.get() == self.resource_epoch.get()
        { return Ok(true); }
        let checked: io::Result<()> = (|| {
            #[cfg(test)]
            MEMORY_MEMBER_GENERATION_WORK.with(|work| work.set(work.get() + 1));
            if !self.same_generation(&process::process(self.identity.pid)?) {
                return Err(io::Error::other("memory member generation changed"));
            }
            let current = objects::pin_magic(format!("/proc/{}/task/{}", self.tgid, self.identity.pid))?;
            let mapping = objects::pin_magic(format!("/proc/{}", self.identity.pid))?;
            if objects::identity(&current)? != objects::identity(&self.scope)?
                || objects::identity(&mapping)? != objects::identity(&self.mapping_scope)?
                || !self.same_generation(&process::process(self.identity.pid)?)
            { return Err(io::Error::other("memory member proc generation changed")); }
            Ok(())
        })();
        match checked {
            Ok(()) => {
                if self.task_pin.is_some() && self.resource_phase_active.get() {
                    self.generation_epoch.set(self.resource_epoch.get());
                }
                Ok(true)
            },
            Err(error) if process_lifecycle_error(&error)
                && self.departed(deadline)? => Ok(false),
            Err(error) => Err(error),
        }
    }
}
/// The append-only member index authenticates one logical alias in O(1).
#[derive(Clone)]
struct MemoryAlias {
    class: Rc<MemoryClass>,
    member: usize,
}
impl Deref for MemoryAlias {
    type Target = MemoryClass;
    fn deref(&self) -> &Self::Target { &self.class }
}
impl MemoryAlias {
    fn recheck(&self, deadline: Instant) -> io::Result<()> {
        self.class.recheck_alias(self.member, deadline)
    }
}
impl MemoryClass {
    fn live_representative(&self, members: &[MemoryMember], deadline: Instant)
        -> io::Result<Option<usize>> {
        let Some(index) = self.representative.get() else { return Ok(None); };
        if members[index].present(deadline)? { return Ok(Some(index)); }
        // Only a native-proven departure permits handoff. Each scan happens
        // after the cached representative departs, never on ordinary aliases.
        for (next, member) in members.iter().enumerate().skip(index + 1) {
            if member.present(deadline)? {
                self.representative.set(Some(next));
                return Ok(Some(next));
            }
        }
        self.representative.set(None);
        Ok(None)
    }

    fn recheck_alias(&self, index: usize, deadline: Instant) -> io::Result<()> {
        let members = self.members.borrow();
        let member = &members[index];
        for _ in 0..PROCESS_CLOSING_PASSES {
            if !member.present(deadline)? { return Ok(()); }
            let representative = self.live_representative(&members, deadline)?
                .ok_or_else(|| io::Error::other("live memory alias lacks representative"))?;
            if representative == index { return Ok(()); }
            let first = &members[representative];
            match compare_memory(first.identity.pid, member.identity.pid) {
                Ok(false) => return Err(io::Error::other("memory class membership changed")),
                Err(error) if error.raw_os_error() == Some(3) => {
                    if member.departed(deadline)? { return Ok(()); }
                    if first.departed(deadline)? { continue; }
                    return Err(error);
                }
                Err(error) => return Err(error),
                Ok(true) => (),
            }
            if !member.present(deadline)? { return Ok(()); }
            if !first.present(deadline)? { continue; }
            return Ok(());
        }
        Err(io::Error::other("memory representative departure budget exhausted"))
    }

    /// Full member closure belongs only to complete class/phase boundaries.
    fn recheck(&self, deadline: Instant) -> io::Result<()> {
        for member in self.members.borrow().iter() { member.generation_epoch.set(0); }
        let count = self.members.borrow().len();
        for index in 0..count { self.recheck_alias(index, deadline)?; }
        Ok(())
    }
}

fn compare_memory(first: u32, second: u32) -> io::Result<bool> {
    #[cfg(test)]
    MEMORY_CLASS_WORK.with(|work| { let (members, comparisons) = work.get();
        work.set((members, comparisons + 1)); });
    #[cfg(test)]
    descriptor_capture_step(DescriptorCaptureStage::MemoryComparison(first, second));
    linux::same_memory_space(first, second)
}
#[cfg(test)]
thread_local! {
    static MEMORY_CLASS_WORK: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    static MEMORY_MEMBER_GENERATION_WORK: Cell<usize> = const { Cell::new(0) };
    static MAPPING_QUALIFICATION_WORK: Cell<usize> = const { Cell::new(0) };
}
/// Actual retained-member validations and native KCMP_VM calls, not timing.
#[cfg(test)]
pub(crate) fn memory_class_work(reset: bool) -> (usize, usize) {
    MEMORY_CLASS_WORK.with(|work| if reset { work.replace((0, 0)) } else { work.get() })
}

#[cfg(test)]
pub(crate) fn mapping_qualification_work(reset: bool) -> usize {
    MAPPING_QUALIFICATION_WORK.with(|work| if reset { work.replace(0) } else { work.get() })
}
/// One collection/closure phase. Outside a batch the public per-task APIs
/// create their own phase, so a later direct recheck never reuses an old seal.
pub struct ResourcePhase<'a>(&'a ProcessScope);
impl Drop for ResourcePhase<'_> {
    fn drop(&mut self) { self.0.resource_phase_active.set(false); }
}
#[derive(Debug)]
pub enum DescriptorInstability { StablePair, ProcessClosing, ClassMembership }
impl std::fmt::Display for DescriptorInstability {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(match self {
            Self::StablePair => "descriptor stable-pair budget exhausted",
            Self::ProcessClosing => "process closing pass budget exhausted",
            Self::ClassMembership => "descriptor class membership changed",
        })
    }
}
impl std::error::Error for DescriptorInstability {}

/// Constant-space accounting on the retained process, never a fresh PID lookup.
/// Counts are lifetime observations, not disjoint passes: a failed task seal
/// can also fail multiple class seals in that pass. At most three passes and
/// the retained task/class limits bound all increments. No count grants a
/// capture or changes a negative-proof requirement.
#[derive(Clone, Copy, Debug, Default)]
struct ClosingCounts {
    succeeded: usize,
    incomplete: usize,
    task_seal: usize,
    class_seal: usize,
}

#[derive(Debug)]
struct ClosingExhaustion {
    instability: DescriptorInstability,
    epoch: u64,
    used_at_entry: usize,
    attempted: usize,
    counts: ClosingCounts,
    pair_used_at_entry: usize,
    missing_at_entry: bool,
    last_failure: Option<io::Error>,
}
impl std::fmt::Display for ClosingExhaustion {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "{} (epoch={}, used-at-entry={}, attempted={}, succeeded={}, missing-capture={}, task-seal={}, class-seal={}, pair-used-at-entry={}, missing-at-entry={}",
            self.instability, self.epoch, self.used_at_entry, self.attempted,
            self.counts.succeeded, self.counts.incomplete, self.counts.task_seal,
            self.counts.class_seal, self.pair_used_at_entry, self.missing_at_entry)?;
        if let Some(error) = &self.last_failure { write!(out, ", last-failure={error}")?; }
        out.write_str(")")
    }
}
impl std::error::Error for ClosingExhaustion {}
pub fn descriptor_instability(error: &io::Error) -> Option<&DescriptorInstability> {
    let cause = error.get_ref()?;
    cause.downcast_ref().or_else(|| cause.downcast_ref::<ClosingExhaustion>()
        .map(|failure| &failure.instability))
}


pub struct Held {
    pub file: File,
    pub identity: Identity,
    pub mount: u64,
    pub directory: bool,
}

/// Read only kernel-produced resource metadata through the pinned task scope.
/// PF_KTHREAD is stat field 9, not a name/UID heuristic. Terminal qualification
/// is enabled only after the caller has checked every task in the thread group.
fn no_mm_role(task: &TaskScope, all_terminal: bool, deadline: Instant) -> io::Result<bool> {
    deadline_check(deadline)?;
    let base = scope_path(&task.scope);
    let stat = objects::bounded_text(format!("{base}/stat"), 64 * 1024)?;
    let (_, tail) = stat.rsplit_once(')').ok_or_else(|| io::Error::other("malformed task stat"))?;
    let fields: Vec<_> = tail.split_whitespace().collect();
    if fields.len() < 20 { return Err(io::Error::other("truncated task stat")); }
    let flags = fields[6].parse::<u64>().map_err(|_| io::Error::other("invalid task flags"))?;
    let terminal = matches!(fields[0], "Z" | "X");
    if flags & 0x00200000 == 0 && !(all_terminal && terminal) { return Ok(false); }
    if !objects::bounded_text(format!("{base}/maps"), 1024 * 1024)?.is_empty() {
        return Err(io::Error::other("resource-empty task retains mappings"));
    }
    let statm = objects::bounded_text(format!("{base}/statm"), 4096)?;
    let pages = statm.split_whitespace().map(str::parse::<u64>)
        .collect::<Result<Vec<_>, _>>().map_err(|_| io::Error::other("invalid task statm"))?;
    if pages.len() != 7 || pages.iter().any(|page| *page != 0)
        || !numbers(format!("{base}/fd"), deadline)?.is_empty()
    { return Err(io::Error::other("resource-empty task retains mm or descriptors")); }
    Ok(true)
}

fn pin_optional(path: impl AsRef<Path>, no_mm: bool, deadline: Instant) -> io::Result<Option<Held>> {
    match Held::pin(path, deadline) {
        Ok(held) => Ok(Some(held)),
        Err(error) if no_mm && error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn recheck_namespaces(task: &TaskScope) -> io::Result<()> {
    for (name, retained) in ["user", "pid", "mnt", "net"].into_iter().zip(&task.namespaces) {
        let actual = objects::pin_magic(format!("{}/ns/{name}", scope_path(&task.scope)))?;
        if objects::identity(&actual)? != objects::identity(retained)? {
            return Err(io::Error::other("task namespace changed"));
        }
    }
    if task.namespaces.len() != 4 { return Err(io::Error::other("incomplete task namespaces")); }
    Ok(())
}

pub fn deadline_check(deadline: Instant) -> io::Result<()> {
    if Instant::now() >= deadline {
        Err(io::Error::other("process census deadline"))
    } else {
        Ok(())
    }
}

pub fn scope_path(scope: &File) -> String {
    format!("/proc/self/fd/{}", scope.as_raw_fd())
}

pub fn numbers(path: impl AsRef<Path>, deadline: Instant) -> io::Result<Vec<u32>> {
    let mut values = Vec::new();
    for entry in fs::read_dir(path)? {
        deadline_check(deadline)?;
        let name = entry?.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        if values.len() >= TASK_LIMIT {
            return Err(io::Error::other("proc census capacity"));
        }
        values.push(name.parse().map_err(|_| io::Error::other("proc numeric identifier overflow"))?);
    }
    values.sort_unstable();
    if values.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(io::Error::other("duplicate proc identifier"));
    }
    Ok(values)
}

#[derive(Default)]
struct MappingPinObservation {
    stage: &'static str,
    identity: Option<Identity>,
    mount: Option<u64>,
}

fn mapping_range(name: &str) -> Option<(u64, u64)> {
    let (start, end) = name.split_once('-')?;
    let range = (u64::from_str_radix(start, 16).ok()?, u64::from_str_radix(end, 16).ok()?);
    (range.0 < range.1).then_some(range)
}

fn mapping_range_presence(text: &str, wanted: (u64, u64)) -> (bool, bool, Option<(u32, u32, u64)>) {
    let mut exact = false;
    let mut overlap = false;
    let mut backing = None;
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(range) = fields.next().and_then(mapping_range) else { continue };
        overlap |= range.0 < wanted.1 && wanted.0 < range.1;
        if range != wanted { continue; }
        exact = true;
        let parsed = (|| {
            fields.next()?;
            fields.next()?;
            let (major, minor) = fields.next()?.split_once(':')?;
            Some((u32::from_str_radix(major, 16).ok()?,
                u32::from_str_radix(minor, 16).ok()?, fields.next()?.parse::<u64>().ok()?))
        })();
        backing = parsed.or(backing);
    }
    (exact, overlap, backing)
}

fn mapping_capture_diagnostic(scope: &File, pid: Option<u32>, name: Option<&str>,
    observed: &MappingPinObservation, error: Option<&io::Error>, deadline: Instant) {
    thread_local! { static RECORDS: Cell<u32> = const { Cell::new(0) }; }
    let ordinal = RECORDS.with(|count| {
        let value = count.get();
        if value <= 32 { count.set(value + 1); }
        value
    });
    if ordinal > 32 { return; }
    if ordinal == 32 {
        eprintln!("worktree-holder-evidence: mapping-capture-diagnostic truncated=true limit=32");
        return;
    }
    // Supplemental metadata only, never pins or proof. No path contents are
    // emitted, no read result changes classification, and no deadline resets.
    let range = name.and_then(mapping_range);
    let within_deadline = deadline_check(deadline).is_ok();
    let link = if within_deadline {
        name.map(|name| fs::read_link(format!("{}/map_files/{name}", scope_path(scope))).map(|_| ()))
    } else { None };
    let maps = if within_deadline && range.is_some() {
        Some(objects::bounded_text(format!("{}/maps", scope_path(scope)), 4 * 1024 * 1024)
            .map(|text| mapping_range_presence(&text, range.unwrap())))
    } else { None };
    let errno = |rank: u8| -> Option<i32> {
        let current = match observed.stage { "open" => 1, "fstat" => 2, "mnt_id" => 3, _ => 0 };
        if current == rank { Some(error.and_then(io::Error::raw_os_error).unwrap_or(-1)) }
        else if current > rank { Some(0) } else { None }
    };
    let readlink_errno = link.as_ref().map(|result|
        result.as_ref().err().map(|error| error.raw_os_error().unwrap_or(-1)).unwrap_or(0));
    let maps_errno = maps.as_ref().map(|result|
        result.as_ref().err().map(|error| error.raw_os_error().unwrap_or(-1)).unwrap_or(0));
    let present = maps.as_ref().and_then(|result| result.as_ref().ok());
    eprintln!("worktree-holder-evidence: mapping-capture-diagnostic pid={pid:?} ordinal={ordinal} stage={} entry={} range_start={:?} range_end={:?} pin_errno={:?} pin_kind={:?} readdir_errno={:?} open_errno={:?} fstat_errno={:?} mnt_errno={:?} readlink_reprobe_errno={readlink_errno:?} backing_dev_ino={:?} backing_mnt={:?} maps_errno={maps_errno:?} maps_exact={:?} maps_overlap={:?} maps_backing_major_minor_ino={:?} within_deadline={within_deadline}",
        observed.stage, name.unwrap_or("-"), range.map(|range| range.0), range.map(|range| range.1),
        error.and_then(io::Error::raw_os_error), error.map(io::Error::kind),
        observed.stage.starts_with("readdir").then(|| error.and_then(io::Error::raw_os_error)).flatten(),
        errno(1), errno(2), errno(3), observed.identity, observed.mount,
        present.map(|value| value.0), present.map(|value| value.1), present.and_then(|value| value.2));
}

fn mapping_observations(scope: &File, deadline: Instant) -> io::Result<Vec<String>> {
    mapping_observations_for(scope, None, deadline)
}

fn mapping_observations_for(scope: &File, pid: Option<u32>, deadline: Instant) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    let entries = fs::read_dir(format!("{}/map_files", scope_path(scope))).map_err(|error| {
        mapping_capture_diagnostic(scope, pid, None, &MappingPinObservation {
            stage: "readdir-open", ..Default::default() }, Some(&error), deadline);
        error
    })?;
    for entry in entries {
        deadline_check(deadline)?;
        let entry = entry.map_err(|error| {
            mapping_capture_diagnostic(scope, pid, None, &MappingPinObservation {
                stage: "readdir-next", ..Default::default() }, Some(&error), deadline);
            error
        })?;
        let name = entry.file_name().into_string()
            .map_err(|_| io::Error::other("invalid map_files name"))?;
        let (start, end) = name.split_once('-').ok_or_else(|| io::Error::other("invalid map_files range"))?;
        if start.is_empty() || end.is_empty()
            || !start.bytes().chain(end.bytes()).all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(io::Error::other("invalid map_files address"));
        }
        let start = u64::from_str_radix(start, 16).map_err(|_| io::Error::other("invalid map start"))?;
        let end = u64::from_str_radix(end, 16).map_err(|_| io::Error::other("invalid map end"))?;
        if start >= end || names.len() >= OBJECT_LIMIT {
            return Err(io::Error::other("invalid or excessive map_files ranges"));
        }
        names.push(name);
    }
    names.sort_unstable();
    // proc map_files readdir resumes by VMA position, not by stable name.
    // A split/unmap/reuse between getdents calls may repeat an address range.
    // Preserve observations; only a later native closing seal may repair them.
    Ok(names)
}

pub fn mapping_names(scope: &File, deadline: Instant) -> io::Result<Vec<String>> {
    let names = mapping_observations(scope, deadline)?;
    if names.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(io::Error::other("duplicate mapping range"));
    }
    Ok(names)
}

fn capture_mappings(task: &TaskScope, deadline: Instant)
    -> io::Result<(Vec<(String, Held)>, bool)> {
    let names = mapping_observations_for(&task.mapping_scope, Some(task.identity.pid), deadline)?;
    let mut incomplete = names.windows(2).any(|pair| pair[0] == pair[1]);
    for pair in names.windows(2).filter(|pair| pair[0] == pair[1]) {
        mapping_capture_diagnostic(&task.mapping_scope, Some(task.identity.pid), Some(&pair[0]),
            &MappingPinObservation { stage: "duplicate-range", ..Default::default() }, None, deadline);
    }
    let mut pins = Vec::with_capacity(names.len());
    let base = scope_path(&task.mapping_scope);
    for name in names {
        let mut observed = MappingPinObservation { stage: "deadline", ..Default::default() };
        deadline_check(deadline)?;
        observed.stage = "open";
        let result = objects::pin_magic(format!("{base}/map_files/{name}"))
            .and_then(|file| Held::from_pin_observed(file, &mut observed).map_err(|(_, error)| error));
        if let Err(error) = &result {
            mapping_capture_diagnostic(&task.mapping_scope, Some(task.identity.pid), Some(&name),
                &observed, Some(error), deadline);
        }
        let held = match result {
            Ok(held) => held,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                incomplete = true;
                continue;
            }
            Err(error) => return Err(error),
        };
        #[cfg(test)]
        let identity = held.identity;
        pins.push((name, held));
        #[cfg(test)]
        descriptor_capture_step(DescriptorCaptureStage::MapPinned(task.identity.pid, identity));
    }
    Ok((pins, incomplete))
}

fn check_mappings(pins: &[(String, Held)], task: &TaskScope, deadline: Instant,
    changed: &mut Vec<(String, Held)>) -> io::Result<()> {
    let names = mapping_observations(&task.mapping_scope, deadline)?;
    if names.windows(2).any(|pair| pair[0] == pair[1])
        || !names.iter().map(String::as_str).eq(pins.iter().map(|(name, _)| name.as_str()))
    {
        return Err(io::Error::new(io::ErrorKind::Interrupted, MappingGenerationChanged::Membership));
    }
    let base = scope_path(&task.mapping_scope);
    for (name, held) in pins {
        let actual = Held::pin(format!("{base}/map_files/{name}"), deadline)?;
        if actual.identity != held.identity || actual.mount != held.mount
            || actual.directory != held.directory {
            // A closing read can itself pin a new holder. Retain and prove
            // that object before recapture, even if it vanishes immediately.
            changed.push((name.clone(), actual));
            return Err(io::Error::new(io::ErrorKind::Interrupted, MappingGenerationChanged::Object));
        }
        if objects::identity(&held.file)? != held.identity
            || objects::mount_id(&held.file)? != held.mount {
            return Err(io::Error::other("retained mapping identity changed"));
        }
    }
    if mapping_observations(&task.mapping_scope, deadline)? != names {
        return Err(io::Error::new(io::ErrorKind::Interrupted, MappingGenerationChanged::Closing));
    }
    task.recheck(deadline)
}


impl Held {
    pub fn pin(path: impl AsRef<Path>, deadline: Instant) -> io::Result<Self> {
        deadline_check(deadline)?;
        Self::from_pin(objects::pin_magic(path)?).map_err(|(_, error)| error)
    }

    /// Keep a successfully opened object available even if its metadata fails.
    /// Such a failure can never borrow an earlier readlink's non-path label.
    fn from_pin(file: File) -> Result<Self, (File, io::Error)> {
        Self::from_pin_observed(file, &mut MappingPinObservation::default())
    }

    fn from_pin_observed(file: File, observed: &mut MappingPinObservation)
        -> Result<Self, (File, io::Error)> {
        observed.stage = "fstat";
        #[cfg(test)]
        if DESCRIPTOR_METADATA_FAILURE.with(|failure| failure.replace(false)) {
            return Err((file, io::Error::from_raw_os_error(2)));
        }
        let metadata = match file.metadata() {
            Ok(metadata) => metadata,
            Err(error) => return Err((file, error)),
        };
        observed.identity = Some((metadata.dev(), metadata.ino()));
        observed.stage = "mnt_id";
        let mount = match objects::mount_id(&file) {
            Ok(mount) => mount,
            Err(error) => return Err((file, error)),
        };
        observed.mount = Some(mount);
        Ok(Self { identity: (metadata.dev(), metadata.ino()), mount,
            directory: metadata.is_dir(), file })
    }

    pub fn recheck(&self, path: impl AsRef<Path>, deadline: Instant) -> io::Result<()> {
        let path = path.as_ref();
        let actual = Self::pin(path, deadline)?;
        if actual.identity != self.identity || actual.mount != self.mount
            || actual.directory != self.directory
            || objects::identity(&self.file)? != self.identity
            || objects::mount_id(&self.file)? != self.mount
        {
            // Diagnostics only: do not log foreign paths or turn an optional
            // metadata read failure into a proof or a different veto kind.
            let resource = match path.file_name().and_then(|name| name.to_str()) {
                Some("root") => "root", Some("cwd") => "cwd", Some("exe") => "exe",
                _ if path.parent().and_then(Path::file_name).is_some_and(|name| name == "fd") => "fd",
                _ => "other",
            };
            let slot = if resource == "fd" { path.file_name().and_then(|name| name.to_str())
                .and_then(|name| name.parse::<u32>().ok()) } else { None };
            let describe = |held: &Self| {
                let mode = held.file.metadata().ok().map(|metadata| metadata.mode() & 0o170000);
                let filesystem = linux::filesystem_type(&held.file).ok();
                let anonymous = if filesystem == Some(0x09041934) {
                    fs::read_link(scope_path(&held.file)).ok().map(|name| anonymous_kernel_object(&name))
                } else { None };
                (mode, filesystem, anonymous)
            };
            let (old_type, old_fs, old_anon) = describe(self);
            let (new_type, new_fs, new_anon) = describe(&actual);
            return Err(io::Error::new(io::ErrorKind::Interrupted, format!(
                "process reference changed resource={resource} slot={slot:?} old={:?}:{} new={:?}:{} old_type={old_type:?} new_type={new_type:?} old_fs={old_fs:?} new_fs={new_fs:?} old_anon={old_anon:?} new_anon={new_anon:?}",
                self.identity, self.mount, actual.identity, actual.mount)));
        }
        Ok(())
    }

    fn recheck_fixed_descriptor(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let current = fs::metadata(path)?;
        if (current.dev(), current.ino()) != self.identity || current.is_dir() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "process descriptor identity changed"));
        }
        Ok(())
    }
}
/// Exact non-path object classes do not grant access to a candidate payload.
/// io_uring, fanotify and unrecognized anonymous objects remain unqualified.
pub fn qualify_object(held: &Held) -> io::Result<()> {
    let metadata = held.file.metadata()?;
    let filesystem = linux::filesystem_type(&held.file)?;
    // The agreed model protects accidental path use, not adversarial queued
    // SCM_RIGHTS capability transfer. Sockets/nsfs and terminal devices do not
    // themselves identify a candidate payload path.
    if metadata.file_type().is_block_device() {
        return Err(io::Error::other("unqualified block device"));
    }
    if filesystem == 0x09041934 {
        let name = fs::read_link(scope_path(&held.file))?;
        if anonymous_kernel_object(&name).path_class() == KernelObjectPathClass::PathBearingOrUnknown {
            return Err(io::Error::other("unsupported path-bearing kernel object"));
        }
        return Ok(());
    }
    if metadata.file_type().is_char_device()
        || matches!(filesystem, 0x6e736673 | 0x534f434b | 0x50494446)
        || held.directory || metadata.file_type().is_file()
        || metadata.file_type().is_fifo() || metadata.file_type().is_socket()
    { return Ok(()); }
    Err(io::Error::other("unqualified held object"))
}

/// Whole-group pidfd readiness proves every old task departed, including the
/// leader. Otherwise require absence inside the original retained live group.
fn proven_task_departure(leader: &Process, pidfd: &OwnedFd, scope: &File,
    tid: u32, deadline: Instant) -> io::Result<bool>
{
    deadline_check(deadline)?;
    if linux::pidfd_terminated(pidfd)? { return Ok(true); }
    if tid == leader.pid { return Ok(false); }
    for pass in 0..2 {
        match process::process(leader.pid) {
            Ok(current) if current.same_identity(leader) => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound
                && linux::pidfd_terminated(pidfd)? => return Ok(true),
            Err(error) => return Err(error),
            Ok(_) if linux::pidfd_terminated(pidfd)? => return Ok(true),
            Ok(_) => return Err(io::Error::other(ProcessGenerationChanged)),
        }
        if pass == 0 {
            #[cfg(test)]
            descriptor_capture_step(DescriptorCaptureStage::TaskMembership(leader.pid));
            match numbers(format!("{}/task", scope_path(scope)), deadline) {
                Ok(current) if current.binary_search(&tid).is_ok() => return Ok(false),
                Ok(_) => (),
                Err(error) if error.kind() == io::ErrorKind::NotFound
                    && linux::pidfd_terminated(pidfd)? => return Ok(true),
                Err(error) => return Err(error),
            }
        }
        if linux::pidfd_terminated(pidfd)? { return Ok(true); }
    }
    Ok(true)
}

impl ProcessScope {
    /// Attach the transaction-owned registry before any resource collection.
    /// A shared-registry owner must additionally call MemoryClasses::recheck
    /// at the complete transaction boundary, including post-emission closure.
    pub fn use_memory_classes(&mut self, classes: Rc<MemoryClasses>) -> io::Result<()> {
        if self.resource_epoch.get() != 0 || !self.task_memory_class.borrow().is_empty() {
            return Err(io::Error::other("memory registry changed after collection"));
        }
        self.memory_classes = classes;
        Ok(())
    }

    fn memory_class(&self, index: usize, deadline: Instant) -> io::Result<MemoryAlias> {
        if let Some(Some(alias)) = self.task_memory_class.borrow().get(index) {
            alias.recheck(deadline)?;
            return Ok(alias.clone());
        }
        if self.memory_classes.members.get() >= TASK_LIMIT {
            return Err(io::Error::other("memory class task capacity"));
        }
        let task = &self.tasks[index];
        task.recheck(deadline)?;
        let mut shared = None;
        // A TGID-local hint is only ordering, never sharing authority. The
        // native comparison remains mandatory, including CLONE_VM outsiders.
        let preferred = self.preferred_memory_class.borrow().clone();
        let classes = self.memory_classes.classes.borrow();
        for class in preferred.iter().chain(classes.iter().filter(|class|
            preferred.as_ref().is_none_or(|hint| !Rc::ptr_eq(hint, class)))) {
            if !self.memory_classes.comparison_available.get() { break; }
            for pass in 0..PROCESS_CLOSING_PASSES {
                let members = class.members.borrow();
                let Some(representative) = class.live_representative(&members, deadline)? else { break; };
                let member = &members[representative];
                let same = match compare_memory(member.identity.pid, task.identity.pid) {
                    Ok(same) => same,
                    // Denied optimization requires independent full capture.
                    Err(error) if matches!(error.raw_os_error(), Some(1 | 13 | 38 | 95)) => {
                        self.memory_classes.comparison_available.set(false);
                        false
                    }
                    Err(error) if error.raw_os_error() == Some(3) => {
                        if self.task_departed(index, deadline)? {
                            return Err(io::Error::from(io::ErrorKind::NotFound));
                        }
                        if member.departed(deadline)? && pass + 1 < PROCESS_CLOSING_PASSES { continue; }
                        return Err(error);
                    }
                    Err(error) => return Err(error),
                };
                if !member.present(deadline)? {
                    if pass + 1 < PROCESS_CLOSING_PASSES { continue; }
                    return Err(io::Error::other("memory representative departure budget exhausted"));
                }
                // Unequal comparisons only reject a sharing optimization. The
                // opening target seal and final admission seal bracket that
                // search; re-reading credentials/namespaces for every rejected
                // class adds quadratic metadata work without new authority.
                if same {
                    task.recheck(deadline)?;
                    shared = Some(Rc::clone(class));
                }
                break;
            }
            if shared.is_some() { break; }
        }
        drop(classes);
        let member = MemoryMember {
            identity: process::process(task.identity.pid)?, tgid: task.tgid,
            scope: task.scope.try_clone()?, mapping_scope: task.mapping_scope.try_clone()?,
            leader: self.recheck_leader(deadline)?, pidfd: self.pidfd.try_clone()?,
            task_pin: task.task_pin.clone(),
            group: self.scope.try_clone()?,
            resource_epoch: Rc::clone(&self.resource_epoch),
            resource_phase_active: Rc::clone(&self.resource_phase_active),
            generation_epoch: Cell::new(0),
        };
        task.recheck(deadline)?;
        let class = match shared {
            Some(class) => class,
            None => {
                let class = Rc::new(MemoryClass { members: RefCell::new(Vec::new()),
                    representative: Cell::new(Some(0)),
                    initial: RefCell::new(None), repairs: RefCell::new(Vec::new()),
                    incomplete: Cell::new(false), passes: Rc::clone(&self.mapping_passes),
                    budget: Rc::clone(&self.memory_classes.budget),
                    sealed_epoch: Cell::new(0) });
                self.memory_classes.classes.borrow_mut().push(Rc::clone(&class));
                class
            }
        };
        let member_index = class.members.borrow().len();
        class.members.borrow_mut().push(member);
        self.memory_classes.members.set(self.memory_classes.members.get() + 1);
        let alias = MemoryAlias { class: Rc::clone(&class), member: member_index };
        alias.recheck(deadline)?;
        *self.preferred_memory_class.borrow_mut() = Some(class);
        let mut slots = self.task_memory_class.borrow_mut();
        slots.resize_with(self.tasks.len(), || None);
        slots[index] = Some(alias.clone());
        Ok(alias)
    }

    fn recheck_memory_aliases(&self, deadline: Instant) -> io::Result<()> {
        // Each retained slot is one logical member, not one distinct class.
        // Cross-TGID classes must not make every process close all foreign
        // members again; their complete closure belongs to MemoryClasses.
        for alias in self.task_memory_class.borrow().iter().flatten() {
            alias.recheck(deadline)?;
        }
        Ok(())
    }

    pub fn discover(pid: u32, deadline: Instant) -> io::Result<Self> {
        deadline_check(deadline)?;
        let identity = process::process(pid)?;
        let pidfd = linux::pin_process(pid)?;
        let scope = objects::pin_magic(format!("/proc/{pid}"))?;
        if !process::process(pid)?.same_identity(&identity) {
            return Err(io::Error::other(ProcessGenerationChanged));
        }
        let base = scope_path(&scope);
        let tids = numbers(format!("{base}/task"), deadline)?;
        let mut tasks = Vec::new();
        for tid in &tids {
            let captured: io::Result<TaskScope> = (|| {
                let identity = process::process(*tid)?;
                let task_scope = objects::pin_magic(format!("{base}/task/{tid}"))?;
                let mapping_scope = objects::pin_magic(format!("/proc/{tid}"))?;
                let task_pin = pin_task_liveness(pid, &identity, &task_scope, &mapping_scope, deadline)?;
                let uids = process::uids(*tid)?;
                let mut namespaces = Vec::with_capacity(4);
                for name in ["user", "pid", "mnt", "net"] {
                    namespaces.push(objects::pin_magic(format!("{}/ns/{name}", scope_path(&task_scope)))?);
                }
                if !process::process(*tid)?.same_identity(&identity) {
                    return Err(io::Error::other("task changed during pin"));
                }
                Ok(TaskScope { tgid: pid, identity, uids, scope: task_scope, mapping_scope, namespaces, task_pin })
            })();
            match captured {
                Ok(task) => tasks.push(task),
                Err(error) if error.kind() == io::ErrorKind::NotFound
                    && proven_task_departure(&identity, &pidfd, &scope, *tid, deadline)? => (),
                Err(error) => return Err(error),
            }
        }
        if tasks.is_empty() || !tasks.iter().any(|task| task.identity.pid == pid) {
            if linux::pidfd_terminated(&pidfd)? { return Err(io::Error::from(io::ErrorKind::NotFound)); }
            return Err(io::Error::other("process task discovery did not close"));
        }
        let departure_charged = vec![false; tasks.len()];
        let task_indices = tasks.iter().enumerate().map(|(index, task)| (task.identity.pid, index)).collect();
        let mut captured = Self { identity, pidfd, scope, tasks, task_indices,
            file_classes: Vec::new(), task_file_class: Vec::new(),
            resource_epoch: Rc::new(Cell::new(0)), resource_phase_active: Rc::new(Cell::new(false)),
            closing_passes: Cell::new(0), fd_repair_passes: Cell::new(0), membership_passes: 0,
            shared_membership_passes: 0,
            departure_charged, membership_diagnostics: Vec::new(),
            closing_diagnostics: RefCell::new(Vec::new()),
            closing_diagnostics_omitted: Cell::new(0),
            closing_counts: Cell::new(ClosingCounts::default()),
            mapping_passes: Rc::new(Cell::new(0)), memory_classes: MemoryClasses::new(),
            task_memory_class: RefCell::new(Vec::new()), preferred_memory_class: RefCell::new(None) };
        captured.close_discovery_membership(deadline)?;
        captured.file_classes.clear();
        captured.task_file_class.clear();
        let mut comparison_available = true;
        for index in 0..captured.tasks.len() {
            let mut shared = None;
            for (class_index, class) in captured.file_classes.iter().enumerate() {
                if !comparison_available { break; }
                deadline_check(deadline)?;
                #[cfg(test)]
                descriptor_capture_step(DescriptorCaptureStage::FilesComparison(
                    captured.tasks[class.representative].identity.pid, captured.tasks[index].identity.pid));
                match linux::same_files(captured.tasks[class.representative].identity.pid,
                    captured.tasks[index].identity.pid) {
                    Ok(true) => { shared = Some(class_index); break; }
                    Ok(false) => (),
                    // Unavailable kernel proof means independent capture.
                    Err(error) if matches!(error.raw_os_error(), Some(1 | 13 | 38 | 95)) => {
                        comparison_available = false; break;
                    }
                    Err(error) if error.raw_os_error() == Some(3) => (),
                    Err(error) => return Err(error),
                }
            }
            let class_index = shared.unwrap_or_else(|| {
                captured.file_classes.push(FileClass { representative: index,
                    members: Vec::new(), table: RefCell::new(None), collected_epoch: Cell::new(0) });
                captured.file_classes.len() - 1
            });
            captured.file_classes[class_index].members.push(index);
            captured.task_file_class.push(class_index);
        }
        captured.close_discovery_membership(deadline)?;
        Ok(captured)
    }

    pub fn task_index(&self, tid: u32) -> io::Result<usize> {
        self.task_indices.get(&tid).copied().ok_or_else(|| io::Error::other("unknown native proof task"))
    }

    fn close_discovery_membership(&mut self, deadline: Instant) -> io::Result<()> {
        for pass in 0..=PROCESS_CLOSING_PASSES {
            match self.recheck(deadline) {
                Err(error) if task_membership_changed(&error) && pass < PROCESS_CLOSING_PASSES => {
                    self.reconcile_tasks(std::iter::empty(), deadline)?;
                }
                result => return result,
            }
        }
        unreachable!()
    }

    /// Append only: every old task index, class, pin and resource obligation
    /// remains valid. Every new task gets an independent files class and the
    /// caller must still collect and charge all of its references.
    /// `proven` contains only earlier tasks with successfully retained References.
    /// Discovery passes an empty iterator. Sharing affects work accounting only.
    pub fn reconcile_tasks(&mut self, proven: impl Iterator<Item = usize> + Clone,
        deadline: Instant) -> io::Result<usize> {
        let before = self.tasks.len();
        let mut departures = BTreeSet::new();
        let mut uncaptured_departures = 0;
        let mut shared_additions = 0;
        let mut rejection = None;
        let result: io::Result<(usize, bool)> = (|| {
            self.recheck_leader(deadline)?;
            let tids = numbers(format!("{}/task", scope_path(&self.scope)), deadline)?;
            let mut shared_only = proven.clone().any(|index| index < before);
            if !shared_only { rejection = Some(MembershipRejection::Discovery); }
            // A previously charged departure remains retained, but does not
            // turn every future round into a mixed birth/departure round.
            for index in 0..before {
                if !self.task_present(index, deadline)? && !self.departure_charged[index] {
                    departures.insert(index);
                    shared_only = false;
                    rejection.get_or_insert(MembershipRejection::Departure {
                        tid: self.tasks[index].identity.pid });
                }
            }
            for tid in tids {
                if let Some(index) = self.task_indices.get(&tid) {
                    let current = match process::process(tid) {
                        Ok(current) => current,
                        Err(error) if error.kind() == io::ErrorKind::NotFound
                            && self.task_departed(*index, deadline)? => {
                                if !self.departure_charged[*index] {
                                    departures.insert(*index);
                                    shared_only = false;
                                    rejection.get_or_insert(MembershipRejection::Departure { tid });
                                }
                                continue;
                            }
                        Err(error) => return Err(error),
                    };
                    if !current.same_identity(&self.tasks[*index].identity) {
                        return Err(io::Error::other("reused task during membership reconciliation"));
                    }
                    continue;
                }
                if self.tasks.len() >= TASK_LIMIT { return Err(io::Error::other("task census capacity")); }
                #[cfg(test)]
                descriptor_capture_step(DescriptorCaptureStage::MembershipBeforeCapture(tid));
                let task = match TaskScope::capture(self.identity.pid, tid, &self.scope, deadline) {
                    Ok(task) => task,
                    Err(error) if error.kind() == io::ErrorKind::NotFound
                        && self.task_departed_by_id(tid, deadline)? => {
                            uncaptured_departures += 1;
                            shared_only = false;
                            rejection.get_or_insert(MembershipRejection::UncapturedDeparture { tid });
                            continue;
                        }
                    Err(error) => return Err(error),
                };
                let mut shared = false;
                let mut comparison_failure = None;
                if shared_only {
                    for index in proven.clone().filter(|index| *index < before) {
                        match task.shared_membership_context(&self.tasks[index], deadline) {
                            Ok(()) => { shared = true; break; }
                            Err(cause) => comparison_failure = Some(MembershipRejection::Comparison {
                                tid, representative: self.tasks[index].identity.pid, cause }),
                        }
                    }
                    if !shared { rejection = comparison_failure; }
                }
                if shared { shared_additions += 1; }
                shared_only &= shared;
                #[cfg(test)]
                descriptor_capture_step(DescriptorCaptureStage::MembershipClassified(shared));
                let index = self.tasks.len();
                self.tasks.push(task);
                self.departure_charged.push(false);
                self.task_indices.insert(tid, index);
                self.task_file_class.push(self.file_classes.len());
                self.file_classes.push(FileClass { representative: index, members: vec![index],
                    table: RefCell::new(None), collected_epoch: Cell::new(0) });
            }
            #[cfg(test)]
            descriptor_capture_step(DescriptorCaptureStage::MembershipBeforePostScan);
            self.recheck_leader(deadline)?;
            for index in 0..self.tasks.len() {
                if !self.task_present(index, deadline)? && !self.departure_charged[index] {
                    departures.insert(index);
                    shared_only = false;
                    rejection.get_or_insert(MembershipRejection::Departure {
                        tid: self.tasks[index].identity.pid });
                }
            }
            let added = self.tasks.len() - before;
            if added == 0 { rejection.get_or_insert(MembershipRejection::NoAddition); }
            Ok((added, shared_only && added != 0))
        })();
        let shared = matches!(result, Ok((_, true)));
        let (used, limit) = if shared {
            (&mut self.shared_membership_passes, SHARED_MEMBERSHIP_PASSES)
        } else {
            (&mut self.membership_passes, PROCESS_CLOSING_PASSES)
        };
        let exhausted = *used >= limit;
        let mut charged_departures = 0;
        if !exhausted {
            *used += 1;
            if !shared {
                for index in &departures {
                    self.departure_charged[*index] = true;
                    charged_departures += 1;
                }
            }
        }
        // Retain every charged round and the latest exhausted attempt, even
        // if an external caller retries after the terminal allowance failure.
        if self.membership_diagnostics.len() == PROCESS_CLOSING_PASSES + SHARED_MEMBERSHIP_PASSES + 1 {
            self.membership_diagnostics.pop();
        }
        self.membership_diagnostics.push(MembershipRoundDiagnostic {
            added: self.tasks.len() - before, shared_additions, rejection,
            new_departures: departures.len() + uncaptured_departures, charged_departures,
            ordinary_used: self.membership_passes, exempt_used: self.shared_membership_passes,
            error: result.as_ref().err().map(|error| (error.kind(), error.raw_os_error())), exhausted });
        eprintln!("worktree-holder-evidence: task-membership-budget pid={} ordinary_used={} ordinary_limit={} exempt_used={} exempt_limit={} added={} shared={} error={} exhausted={} new_departures={} charged_departures={}",
            self.identity.pid, self.membership_passes, PROCESS_CLOSING_PASSES,
            self.shared_membership_passes, SHARED_MEMBERSHIP_PASSES,
            self.tasks.len() - before, shared, result.is_err(), exhausted,
            departures.len() + uncaptured_departures, charged_departures);
        if exhausted { return Err(io::Error::other(TaskMembershipChanged)); }
        result.map(|(added, _)| added)
    }

    pub fn membership_round_counts(&self) -> (usize, usize) {
        (self.membership_passes, self.shared_membership_passes)
    }

    pub fn membership_diagnostics(&self) -> impl std::fmt::Debug + '_ {
        (self.membership_passes, PROCESS_CLOSING_PASSES,
            self.shared_membership_passes, SHARED_MEMBERSHIP_PASSES, &self.membership_diagnostics)
    }

    pub fn closing_diagnostics(&self) -> (std::cell::Ref<'_, Vec<ClosingDiagnostic>>, usize) {
        (self.closing_diagnostics.borrow(), self.closing_diagnostics_omitted.get())
    }

    fn record_closing_failure(&self, stage: &'static str, tid: u32, pairs_used: usize, error: &io::Error) {
        let mut records = self.closing_diagnostics.borrow_mut();
        if records.len() == 64 {
            self.closing_diagnostics_omitted.set(self.closing_diagnostics_omitted.get() + 1);
            return;
        }
        let detail = error.to_string();
        // Hex is bounded and cannot inject log delimiters.
        let mut cause = String::new();
        use std::fmt::Write;
        for byte in detail.as_bytes().iter().take(256) { let _ = write!(cause, "{byte:02x}"); }
        records.push(ClosingDiagnostic {
            epoch: self.resource_epoch.get(), pass: self.closing_passes.get(), stage, tid,
            pairs_used, pair_limit: FD_SNAPSHOT_PASSES, kind: error.kind(),
            errno: error.raw_os_error(), cause });
    }

    fn live_file_representative(&self, class: &FileClass, deadline: Instant) -> io::Result<Option<usize>> {
        for index in &class.members {
            if !self.task_present(*index, deadline)? { continue; }
            match self.tasks[*index].recheck(deadline) {
                Ok(()) => return Ok(Some(*index)),
                Err(error) if error.kind() == io::ErrorKind::NotFound
                    && self.task_departed(*index, deadline)? => (),
                Err(error) => return Err(error),
            }
        }
        // Every existing member has native-qualified departure. Retained
        // tables/witnesses remain owned; there is no live inventory to reopen.
        Ok(None)
    }

    fn recheck_file_class(&self, class: &FileClass, deadline: Instant) -> io::Result<()> {
        if class.members.len() == 1 { return Ok(()); }
        'handoff: for _ in 0..PROCESS_CLOSING_PASSES {
            let Some(representative) = self.live_file_representative(class, deadline)?
                else { return Ok(()); };
            let first = &self.tasks[representative];
            for index in &class.members {
                if *index == representative || !self.task_present(*index, deadline)? { continue; }
                deadline_check(deadline)?;
                #[cfg(test)]
                descriptor_capture_step(DescriptorCaptureStage::FilesComparison(
                    first.identity.pid, self.tasks[*index].identity.pid));
                match linux::same_files(first.identity.pid, self.tasks[*index].identity.pid) {
                    Ok(false) => return Err(io::Error::other(DescriptorInstability::ClassMembership)),
                    Err(error) if error.raw_os_error() == Some(3) => {
                        if self.task_departed(*index, deadline)? { continue; }
                        if self.task_departed(representative, deadline)? { continue 'handoff; }
                        return Err(error);
                    }
                    Err(error) => return Err(error),
                    Ok(true) => (),
                }
                if !self.task_present(*index, deadline)? { continue; }
                if !self.task_present(representative, deadline)? { continue 'handoff; }
            }
            return Ok(());
        }
        Err(io::Error::other("descriptor representative departure budget exhausted"))
    }

    fn recheck_file_classes(&self, deadline: Instant) -> io::Result<()> {
        for class in &self.file_classes { self.recheck_file_class(class, deadline)?; }
        Ok(())
    }

    /// Standalone task checks authenticate only the physical files class.
    /// A sibling's native namespace/root authority still belongs to its own
    /// logical task check and the caller's mandatory complete-group seals.
    fn recheck_task_file_class(&self, index: usize, deadline: Instant) -> io::Result<()> {
        let class = self.task_file_class.get(index).and_then(|class| self.file_classes.get(*class))
            .ok_or_else(|| io::Error::other("unknown task descriptor class"))?;
        for pass in 0..2 {
            for member in &class.members {
                if self.task_present(*member, deadline)?
                    && process::uids(self.tasks[*member].identity.pid)? != self.tasks[*member].uids
                { return Err(io::Error::other("descriptor class credentials changed")); }
            }
            if pass == 0 { self.recheck_file_class(class, deadline)?; }
        }
        self.recheck_leader(deadline).map(|_| ())
    }

    /// Batch admission authenticates the entire retained process.
    pub fn resource_phase(&self, deadline: Instant) -> io::Result<ResourcePhase<'_>> {
        if self.resource_phase_active.get() { return Err(io::Error::other("nested process resource phase")); }
        self.recheck(deadline)?;
        self.start_resource_phase(deadline)
    }

    fn start_resource_phase(&self, deadline: Instant) -> io::Result<ResourcePhase<'_>> {
        deadline_check(deadline)?;
        if self.resource_phase_active.get() { return Err(io::Error::other("nested process resource phase")); }
        let epoch = self.memory_classes.epoch.get().checked_add(1)
            .ok_or_else(|| io::Error::other("resource epoch exhausted"))?;
        self.memory_classes.epoch.set(epoch);
        self.resource_epoch.set(epoch);
        self.fd_repair_passes.set(0);
        self.resource_phase_active.set(true);
        Ok(ResourcePhase(self))
    }

    fn ensure_resource_phase(&self, deadline: Instant) -> io::Result<Option<ResourcePhase<'_>>> {
        if self.resource_phase_active.get() { Ok(None) } else { self.start_resource_phase(deadline).map(Some) }
    }

    /// Close each physical class once after every logical task context ran.
    /// New/failed snapshots still qualify in *every* member's native view.
    pub fn finish_resource_phase<'a>(&self,
        resources: impl Iterator<Item = (usize, &'a References)> + Clone, deadline: Instant,
        mut proof: Option<&mut NativeNegativeProof<'_>>) -> io::Result<()> {
        let _phase = self.ensure_resource_phase(deadline)?;
        if _phase.is_some() { self.recheck(deadline)?; }
        else { self.recheck_task_scopes(deadline)?; }
        let mut seen = BTreeSet::new();
        for (index, references) in resources.clone() {
            let class = self.task_file_class[index];
            if !self.task_present(index, deadline)? || !seen.insert(class) { continue; }
            references.table.sealed_epoch.set(0);
            match proof.as_mut() {
                Some(proof) => self.recheck_resources(index, references, deadline, Some(&mut **proof))?,
                None => self.recheck_resources(index, references, deadline, None)?,
            }
        }
        for (index, references) in resources.clone() {
            if !self.task_present(index, deadline)? { continue; }
            references.prove_repaired_descriptors(&self.tasks[index], &mut proof)?;
        }
        self.recheck_task_scopes(deadline)?;
        let mut repaired_classes = BTreeSet::new();
        for (index, references) in resources.clone() {
            if !self.task_present(index, deadline)? || !seen.remove(&self.task_file_class[index]) { continue; }
            let old_repairs = references.table.repairs.borrow().len();
            match check_descriptors(&references.table, &self.tasks[index], deadline, &mut proof, &self.fd_repair_passes) {
                Ok(()) => (),
                Err(error) if descriptor_instability(&error).is_some()
                    || matches!(error.kind(), io::ErrorKind::Interrupted | io::ErrorKind::NotFound) => {
                    self.close_missing_descriptors(index, references, deadline, &mut proof)
                        .map_err(descriptor_proof_error)?;
                }
                Err(error) => return Err(error),
            }
            if references.table.repairs.borrow().len() != old_repairs {
                repaired_classes.insert(self.task_file_class[index]);
            }
        }
        // A final class seal may itself retain a fresh non-path pair. Do not
        // let that representative's view stand in for its other members.
        if !repaired_classes.is_empty() {
            for (index, references) in resources.clone() {
                if repaired_classes.contains(&self.task_file_class[index])
                    && self.task_present(index, deadline)? {
                    references.prove_repaired_descriptors(&self.tasks[index], &mut proof)?;
                }
            }
        }
        self.finish_mapping_classes(resources, deadline, &mut proof)?;
        self.recheck(deadline)
    }

    fn finish_mapping_classes<'a>(&self,
        resources: impl Iterator<Item = (usize, &'a References)> + Clone, deadline: Instant,
        proof: &mut Option<&mut NativeNegativeProof<'_>>) -> io::Result<()> {
        let mut seen = BTreeSet::new();
        for (index, references) in resources.clone() {
            if !self.task_present(index, deadline)?
                || !seen.insert(Rc::as_ptr(&references.memory.class) as usize) { continue; }
            references.memory.sealed_epoch.set(0);
            references.recheck_mappings(&self.tasks[index], deadline, proof, self.resource_epoch.get())
                .map_err(descriptor_proof_error)?;
        }
        // Logical task views remain independent even when their mm is shared.
        // A final class repair is classified in every live alias's own view.
        for (index, references) in resources {
            if !self.task_present(index, deadline)? { continue; }
            references.prove_mapping_repairs(&self.tasks[index], proof)?;
            references.memory.recheck(deadline)?;
        }
        Ok(())
    }


    /// A standalone selected-task phase is not a complete-process census.
    /// Reclose its FD pair after root/cwd/exe/maps, without checking unrelated
    /// sibling namespaces. Real FD instability still invokes the full-process
    /// closing witness and therefore cannot waive any changed sibling context.
    fn finish_task_resource_phase(&self, index: usize, references: &References,
        deadline: Instant, mut proof: Option<&mut NativeNegativeProof<'_>>) -> io::Result<()> {
        let finished = (|| {
            if !self.task_present(index, deadline)? { return Ok(()); }
            references.table.sealed_epoch.set(0);
            if let Err(error) = references.recheck_descriptors(&self.tasks[index], deadline,
                &mut proof, self.resource_epoch.get(), &self.fd_repair_passes) {
                if !references.table.missing.get() && descriptor_instability(&error).is_none() {
                    return Err(error);
                }
                self.close_missing_descriptors(index, references, deadline, &mut proof)
                    .map_err(descriptor_proof_error)?;
            }
            self.finish_mapping_classes(std::iter::once((index, references)), deadline, &mut proof)?;
            self.tasks[index].recheck(deadline)?;
            self.recheck_task_file_class(index, deadline)
        })();
        match finished {
            Err(error) if error.kind() == io::ErrorKind::NotFound
                && self.task_departed(index, deadline)? => Ok(()),
            result => result,
        }
    }

    pub fn descriptor_class_count(&self) -> usize { self.file_classes.len() }
    /// Diagnostics only: never begins an epoch or refunds either allowance.
    pub fn descriptor_budget_counts(&self) -> (u64, usize, usize, usize, usize) {
        (self.resource_epoch.get(), self.fd_repair_passes.get(), FD_SNAPSHOT_PASSES,
            self.closing_passes.get(), PROCESS_CLOSING_PASSES)
    }
    #[cfg(test)]
    pub(crate) fn closing_pass_counts(&self) -> [usize; 5] {
        let counts = self.closing_counts.get();
        [self.closing_passes.get(), counts.succeeded, counts.incomplete,
            counts.task_seal, counts.class_seal]
    }


    /// An authenticated thread pidfd may prove non-leader departure while
    /// siblings live. Leader-only exit remains unproven until group termination.
    pub fn task_present(&self, index: usize, deadline: Instant) -> io::Result<bool> {
        deadline_check(deadline)?;
        let task = self.tasks.get(index).ok_or_else(|| io::Error::other("unknown task index"))?;
        if task.thread_terminated()? { return Ok(false); }
        match process::process(task.identity.pid) {
            Ok(current) if current.same_identity(&task.identity) => Ok(true),
            Ok(_) => Err(io::Error::other("task generation changed")),
            Err(error) if error.kind() == io::ErrorKind::NotFound
                && self.task_departed(index, deadline)? => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// `self` is the retained before set; `other` is its later recapture.
    pub fn same_selection(&self, other: &Self, deadline: Instant) -> io::Result<bool> {
        self.recheck(deadline)?;
        other.recheck(deadline)?;
        if !self.identity.same_identity(&other.identity)
            || objects::identity(&self.scope)? != objects::identity(&other.scope)?
        { return Ok(false); }
        for after in &other.tasks {
            let Some(index) = self.task_indices.get(&after.identity.pid).copied()
                else { return Ok(false); };
            let before = &self.tasks[index];
            if !before.identity.same_identity(&after.identity) || before.uids != after.uids
                || objects::identity(&before.scope)? != objects::identity(&after.scope)?
                || before.tgid != after.tgid
                || objects::identity(&before.mapping_scope)? != objects::identity(&after.mapping_scope)?
                || before.namespaces.len() != after.namespaces.len()
            { return Ok(false); }
            for (a, b) in before.namespaces.iter().zip(&after.namespaces) {
                if objects::identity(a)? != objects::identity(b)? { return Ok(false); }
            }
        }
        for before in &self.tasks {
            if !other.task_indices.contains_key(&before.identity.pid)
                && !self.task_departed_by_id(before.identity.pid, deadline)?
            { return Ok(false); }
        }
        self.recheck(deadline)?;
        Ok(true)
    }

    fn task_departed_by_id(&self, tid: u32, deadline: Instant) -> io::Result<bool> {
        deadline_check(deadline)?;
        if let Some(index) = self.task_indices.get(&tid) {
            let task = &self.tasks[*index];
            // A pidfd retains struct pid, not its numeric allocator slot. Even
            // readiness must not discharge a replacement with private resources.
            match task.recheck_current_generation(deadline) {
                Ok(()) => (),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(error),
            }
            if task.thread_terminated()? { return Ok(true); }
        }
        proven_task_departure(&self.identity, &self.pidfd, &self.scope, tid, deadline)
    }

    pub fn task_departed(&self, index: usize, deadline: Instant) -> io::Result<bool> {
        let task = self.tasks.get(index).ok_or_else(|| io::Error::other("unknown task index"))?;
        self.task_departed_by_id(task.identity.pid, deadline)
    }

    fn recheck_membership(&self, deadline: Instant) -> io::Result<()> {
        #[cfg(test)]
        descriptor_capture_step(DescriptorCaptureStage::TaskMembership(self.identity.pid));
        let current = numbers(format!("{}/task", scope_path(&self.scope)), deadline)?;
        for tid in current {
            if let Some(index) = self.task_indices.get(&tid) {
                match self.tasks[*index].recheck_current_generation(deadline) {
                    Ok(()) => (),
                    Err(error) if error.kind() == io::ErrorKind::NotFound
                        && self.task_departed_by_id(tid, deadline)? => (),
                    Err(error) => return Err(error),
                }
            } else if !self.task_departed_by_id(tid, deadline)? {
                return Err(io::Error::other(TaskMembershipChanged));
            }
        }
        for task in &self.tasks {
            match task.recheck(deadline) {
                Ok(()) => (),
                Err(error) if error.kind() == io::ErrorKind::NotFound
                    && self.task_departed_by_id(task.identity.pid, deadline)? => (),
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Reclose task membership, generations, all UID fields and namespaces.
    /// A batch retains every existing group seal, but need not repeat physical
    /// files-class comparisons between its admission and final class closure.
    fn recheck_task_scopes(&self, deadline: Instant) -> io::Result<()> {
        deadline_check(deadline)?;
        let pid = self.identity.pid;
        if !process::process(pid)?.same_identity(&self.identity) {
            return Err(io::Error::other(ProcessGenerationChanged));
        }
        self.recheck_membership(deadline)?;
        self.recheck_membership(deadline)?;
        if !process::process(pid)?.same_identity(&self.identity) {
            return Err(io::Error::other(ProcessGenerationChanged));
        }
        Ok(())
    }

    /// Public complete-process closure always re-proves every files class.
    pub fn recheck(&self, deadline: Instant) -> io::Result<()> {
        self.recheck_task_scopes(deadline)?;
        self.recheck_file_classes(deadline)?;
        // Complete process closure cannot consume an interior pass memo.
        // Temporarily suspend it even when the caller still owns its phase.
        let active = self.resource_phase_active.replace(false);
        let checked = self.recheck_memory_aliases(deadline);
        self.resource_phase_active.set(active);
        checked?;
        self.recheck_leader(deadline).map(|_| ())
    }

    /// Actual pidfd readiness is exposed separately: terminal processes may
    /// remain in the census, and a terminal leader can have live siblings.
    pub fn terminated(&self) -> io::Result<bool> {
        linux::pidfd_terminated(&self.pidfd)
    }

    fn recheck_leader(&self, deadline: Instant) -> io::Result<Process> {
        deadline_check(deadline)?;
        let current = process::process(self.identity.pid)?;
        if !current.same_identity(&self.identity) {
            return Err(io::Error::other(ProcessGenerationChanged));
        }
        Ok(current)
    }

    fn terminal_group(&self, deadline: Instant) -> io::Result<bool> {
        // One authenticated live leader disproves whole-group termination.
        // Do not rescan every sibling for every ordinary live task.
        if !matches!(self.recheck_leader(deadline)?.state, b'Z' | b'X') {
            return Ok(false);
        }
        self.recheck(deadline)?;
        let mut terminal = !self.tasks.is_empty();
        for (index, task) in self.tasks.iter().enumerate() {
            if !self.task_present(index, deadline)? { continue; }
            terminal &= matches!(process::process(task.identity.pid)?.state, b'Z' | b'X');
        }
        Ok(terminal)
    }

    /// None denotes a re-proven departed nonleader, never a generic read error.
    /// This closes the selected task and leader, not all sibling resources.
    /// Callers must retain every task slot and recheck the complete ProcessScope
    /// before and after the process resource phase, including final closure.
    pub fn collect_resources(&self, index: usize, deadline: Instant,
        mut repair: Option<&mut NativeNegativeProof<'_>>) -> io::Result<Option<References>> {
        let _phase = self.ensure_resource_phase(deadline)?;
        if _phase.is_some() { self.recheck_task_file_class(index, deadline)?; }
        let mut attempts = 0;
        loop {
            self.recheck_leader(deadline)?;
            if !self.task_present(index, deadline)? { return Ok(None); }
            attempts += 1;
            let captured: io::Result<References> = (|| {
                let all_terminal = self.terminal_group(deadline)?;
                let task = self.tasks.get(index).ok_or_else(|| io::Error::other("unknown task index"))?;
                let class = &self.file_classes[self.task_file_class[index]];
                let prior = if class.collected_epoch.get() == self.resource_epoch.get() {
                    class.table.borrow().clone()
                } else { None };
                let memory = self.memory_class(index, deadline)?;
                let references = References::collect(task, all_terminal, deadline, &mut repair, prior, memory)?;
                *class.table.borrow_mut() = Some(Rc::clone(&references.table));
                class.collected_epoch.set(self.resource_epoch.get());
                if references.table.missing.get() {
                    self.close_missing_descriptors(index, &references, deadline, &mut repair)
                        .map_err(descriptor_proof_error)?;
                }
                if let Err(error) = references.recheck_task(task, all_terminal, deadline, &mut repair,
                    self.resource_epoch.get(), &self.fd_repair_passes) {
                    if !references.table.missing.get() && descriptor_instability(&error).is_none() { return Err(error); }
                    self.close_missing_descriptors(index, &references, deadline, &mut repair)
                        .map_err(descriptor_proof_error)?;
                    references.recheck_task(task, all_terminal, deadline, &mut repair,
                        self.resource_epoch.get(), &self.fd_repair_passes)?;
                }
                self.recheck_leader(deadline)?;
                Ok(references)
            })();
            match captured {
                Ok(references) => {
                    if _phase.is_some() {
                        self.finish_task_resource_phase(index, &references, deadline, repair)?;
                    }
                    return Ok(Some(references));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound
                    && self.task_departed(index, deadline)? => return Ok(None),
                Err(error) => {
                    // Whole-task recapture remains unpublished and bounded.
                    // Once an FD was pinned, native negative proof is required
                    // before this retry can forget it; positives/unknowns HOLD.
                    if attempts == 3 || !matches!(error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::Interrupted)
                    { return Err(error); }
                    self.recheck_leader(deadline)?;
                }
            }
        }
    }

    pub fn recheck_resources(&self, index: usize, references: &References,
        deadline: Instant, mut repair: Option<&mut NativeNegativeProof<'_>>) -> io::Result<()> {
        let _phase = self.ensure_resource_phase(deadline)?;
        if _phase.is_some() { self.recheck_task_file_class(index, deadline)?; }
        self.recheck_leader(deadline)?;
        if !self.task_present(index, deadline)? { return Ok(()); }
        let checked: io::Result<()> = (|| {
            let all_terminal = self.terminal_group(deadline)?;
            let task = self.tasks.get(index).ok_or_else(|| io::Error::other("unknown task index"))?;
            if let Err(error) = references.recheck_task(task, all_terminal, deadline, &mut repair,
                self.resource_epoch.get(), &self.fd_repair_passes) {
                if !references.table.missing.get() && descriptor_instability(&error).is_none() { return Err(error); }
                self.close_missing_descriptors(index, references, deadline, &mut repair)
                    .map_err(descriptor_proof_error)?;
                references.recheck_task(task, all_terminal, deadline, &mut repair,
                    self.resource_epoch.get(), &self.fd_repair_passes)?;
            }
            references.prove_closing_witness(self, &mut repair)?;
            self.recheck_leader(deadline).map(|_| ())
        })();
        if checked.is_ok() && _phase.is_some() {
            self.finish_task_resource_phase(index, references, deadline, repair)?;
        }
        match checked {
            Err(error) if error.kind() == io::ErrorKind::NotFound
                && self.task_departed(index, deadline)? => Ok(()),
            result => result,
        }
    }

    /// Missing-before-pin is uncertainty, not absence. Discharge it only with a
    /// complete native-negative process pass and closing task/resource seals.
    /// Never infer CLONE_FILES/CLONE_FS sharing from thread-group membership.
    fn close_missing_descriptors(&self, selected: usize, references: &References,
        deadline: Instant, repair: &mut Option<&mut NativeNegativeProof<'_>>) -> io::Result<()> {
        if repair.is_none() { return Err(io::Error::other("missing descriptor requires process closing proof")); }
        references.prove_resources(&self.tasks[selected], repair, false)?;
        for class in &self.file_classes {
            if let Some(table) = class.table.borrow().as_ref() {
                for index in &class.members {
                    if self.task_present(*index, deadline)? {
                        // Historical tables have no per-member References here.
                        // Keep this exceptional witness proof independent: a
                        // selected task's mapping/fs context cannot qualify a
                        // different member's batch.
                        let proof = repair.as_mut().ok_or_else(||
                            io::Error::other("missing descriptor closing proof"))?;
                        for snapshot in std::iter::once(&table.initial).chain(table.repairs.borrow().iter()) {
                            snapshot.qualify(deadline)?;
                            for (_, held) in snapshot.iter() {
                                proof.object(&self.tasks[*index], held, ResourceKind::Fd, false)
                                    .map_err(descriptor_proof_error)?;
                            }
                        }
                    }
                }
            }
        }
        let used_at_entry = self.closing_passes.get();
        let pair_used_at_entry = self.fd_repair_passes.get();
        let missing_at_entry = references.table.missing.get();
        let mut last_failure = None;
        while self.closing_passes.get() < PROCESS_CLOSING_PASSES {
            self.closing_passes.set(self.closing_passes.get() + 1);
            self.recheck(deadline)?;
            for class in self.task_memory_class.borrow().iter().flatten() {
                class.sealed_epoch.set(0);
            }
            let all_terminal = self.terminal_group(deadline)?;
            let mut pass = Vec::new();
            let mut incomplete = false;
            let mut tables = vec![None; self.file_classes.len()];
            let closing_pair_budget = Cell::new(0);
            for (index, task) in self.tasks.iter().enumerate() {
                if !self.task_present(index, deadline)? { continue; }
                let class = self.task_file_class[index];
                let memory = self.memory_class(index, deadline)?;
                let snapshot = References::collect(task, all_terminal, deadline, repair,
                    tables[class].clone(), memory)?;
                tables[class] = Some(Rc::clone(&snapshot.table));
                snapshot.prove_resources(task, repair, true)?;
                incomplete |= snapshot.table.missing.get();
                pass.push((index, snapshot));
            }
            // Retain even incomplete passes. No previously pinned positive or
            // opaque capability can be forgotten by a subsequent negative.
            let start = references.closing_witness.borrow().len();
            references.closing_witness.borrow_mut().extend(pass);
            if incomplete {
                let mut counts = self.closing_counts.get();
                counts.incomplete += 1;
                self.closing_counts.set(counts);
                last_failure = None;
                continue;
            }
            let mut sealed = true;
            {
                let witness = references.closing_witness.borrow();
                for (index, snapshot) in &witness[start..] {
                    if !self.task_present(*index, deadline)? { continue; }
                    match snapshot.recheck_task(&self.tasks[*index], all_terminal, deadline, repair,
                        self.resource_epoch.get(), &closing_pair_budget) {
                        Ok(()) => (),
                        Err(error) if snapshot.table.missing.get() || descriptor_instability(&error).is_some()
                            || matches!(error.kind(), io::ErrorKind::Interrupted | io::ErrorKind::NotFound) => {
                            sealed = false;
                            let mut counts = self.closing_counts.get();
                            counts.task_seal += 1;
                            self.closing_counts.set(counts);
                            self.record_closing_failure("task-seal", self.tasks[*index].identity.pid,
                                closing_pair_budget.get(), &error);
                            last_failure = Some(error);
                            break;
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
            for (class, table) in self.file_classes.iter().zip(&tables) {
                if let Some(table) = table {
                    let checked = (|| {
                        self.recheck_file_class(class, deadline)?;
                        let Some(index) = self.live_file_representative(class, deadline)?
                            else { return Ok(()); };
                        check_descriptors(table, &self.tasks[index], deadline, repair, &closing_pair_budget)?;
                        self.tasks[index].recheck(deadline)?;
                        self.recheck_file_class(class, deadline)
                    })();
                    match checked {
                        Ok(()) => (),
                        Err(error) if descriptor_instability(&error).is_some()
                            || matches!(error.kind(), io::ErrorKind::Interrupted | io::ErrorKind::NotFound) => {
                            sealed = false;
                            let mut counts = self.closing_counts.get();
                            counts.class_seal += 1;
                            self.closing_counts.set(counts);
                            self.record_closing_failure("class-seal", self.tasks[class.representative].identity.pid,
                                closing_pair_budget.get(), &error);
                            last_failure = Some(error);
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
            if !sealed { continue; }
            self.recheck(deadline)?;
            references.prove_closing_witness(self, repair)?;
            // Adopt the sealed physical table of every class without copying
            // FDs. All old snapshots remain pinned and native-negative.
            for (class, latest) in self.file_classes.iter().zip(tables) {
                let Some(latest) = latest else { continue; };
                let mut cached = class.table.borrow_mut();
                if let Some(original) = cached.as_ref() {
                    original.repairs.borrow_mut().push(latest.latest());
                    original.missing.set(false);
                    original.sealed_epoch.set(self.resource_epoch.get());
                } else {
                    *cached = Some(latest);
                }
                class.collected_epoch.set(self.resource_epoch.get());
            }
            let mut counts = self.closing_counts.get();
            counts.succeeded += 1;
            self.closing_counts.set(counts);
            return Ok(());
        }
        Err(io::Error::other(ClosingExhaustion {
            instability: DescriptorInstability::ProcessClosing,
            epoch: self.resource_epoch.get(),
            used_at_entry,
            attempted: self.closing_passes.get() - used_at_entry,
            counts: self.closing_counts.get(),
            last_failure,
            pair_used_at_entry,
            missing_at_entry,
        }))
    }
}


// Numeric pidfd_open does not reserve a PID. Authenticate both proc-directory
// identities and the process generation before and after opening the task pin.
fn pin_task_liveness(tgid: u32, identity: &Process, scope: &File, mapping: &File,
    deadline: Instant) -> io::Result<Option<Rc<OwnedFd>>> {
    let authenticate = || -> io::Result<()> {
        deadline_check(deadline)?;
        if !process::process(identity.pid)?.same_identity(identity) {
            return Err(io::Error::other("task generation changed during liveness pin"));
        }
        let current = objects::pin_magic(format!("/proc/{tgid}/task/{}", identity.pid))?;
        let current_mapping = objects::pin_magic(format!("/proc/{}", identity.pid))?;
        if objects::identity(&current)? != objects::identity(scope)?
            || objects::identity(&current_mapping)? != objects::identity(mapping)?
            || !process::process(identity.pid)?.same_identity(identity)
        { return Err(io::Error::other("task proc generation changed during liveness pin")); }
        Ok(())
    };
    authenticate()?;
    let pin = match linux::pin_task(identity.pid) {
        Ok(pin) => Some(Rc::new(pin)),
        // No new negative proof on unsupported/denied thread pinning.
        // The independently retained group pidfd/task-list contract remains.
        Err(error) if matches!(error.raw_os_error(), Some(1 | 13 | 22 | 38 | 95)) => None,
        Err(error) => return Err(error),
    };
    authenticate()?;
    Ok(pin)
}

impl TaskScope {
    /// Unlike recheck(), this never stops at an OLD thread pidfd's readiness.
    /// Pinned proc-directory identities also distinguish reuse in one clock tick.
    fn recheck_current_generation(&self, deadline: Instant) -> io::Result<()> {
        deadline_check(deadline)?;
        let scope = objects::pin_magic(format!("/proc/{}/task/{}", self.tgid, self.identity.pid))?;
        if !process::process(self.identity.pid)?.same_identity(&self.identity) {
            return Err(io::Error::other(TaskGenerationReused));
        }
        let mapping = objects::pin_magic(format!("/proc/{}", self.identity.pid))?;
        if objects::identity(&scope)? != objects::identity(&self.scope)?
            || objects::identity(&mapping)? != objects::identity(&self.mapping_scope)?
            || !process::process(self.identity.pid)?.same_identity(&self.identity)
        { return Err(io::Error::other(TaskGenerationReused)); }
        Ok(())
    }

    /// A failed native comparison is ordinary work, with its exact typed cause.
    fn shared_membership_context(&self, earlier: &Self, deadline: Instant) -> Result<(), SharingRejection> {
        let seal = |stage, error: io::Error| SharingRejection::Seal {
            stage, kind: error.kind(), errno: error.raw_os_error() };
        if self.tgid != earlier.tgid { return Err(SharingRejection::Tgid); }
        if self.uids != earlier.uids { return Err(SharingRejection::Uids); }
        if self.task_pin.is_none() || earlier.task_pin.is_none() { return Err(SharingRejection::TaskPin); }
        if self.namespaces.len() != earlier.namespaces.len() { return Err(SharingRejection::NamespaceCount); }
        self.recheck(deadline).map_err(|error| seal("task-opening", error))?;
        earlier.recheck(deadline).map_err(|error| seal("representative-opening", error))?;
        for (index, (left, right)) in self.namespaces.iter().zip(&earlier.namespaces).enumerate() {
            let left = objects::identity(left).map_err(|error| seal("namespace-left", error))?;
            let right = objects::identity(right).map_err(|error| seal("namespace-right", error))?;
            if left != right { return Err(SharingRejection::Namespace { index }); }
        }
        #[cfg(test)]
        descriptor_capture_step(DescriptorCaptureStage::MembershipComparison(earlier.identity.pid));
        for (resource, compare) in [
            ("FILES", linux::same_files as fn(u32, u32) -> io::Result<bool>),
            ("FS", linux::same_filesystem_context),
            ("VM", linux::same_memory_space),
        ] {
            match compare(self.identity.pid, earlier.identity.pid) {
                Ok(true) => (),
                Ok(false) => return Err(SharingRejection::Kcmp { resource, equal: false, kind: None, errno: None }),
                Err(error) => return Err(SharingRejection::Kcmp { resource, equal: false,
                    kind: Some(error.kind()), errno: error.raw_os_error() }),
            }
        }
        self.recheck(deadline).map_err(|error| seal("task-closing", error))?;
        earlier.recheck(deadline).map_err(|error| seal("representative-closing", error))?;
        #[cfg(test)]
        if MEMBERSHIP_COMPARISON_FAILURE.with(Cell::get) { return Err(SharingRejection::InjectedFailure); }
        Ok(())
    }

    /// Capture and authenticate a real task from its retained group proc scope.
    pub fn capture(tgid: u32, tid: u32, scope: &File, deadline: Instant) -> io::Result<Self> {
        deadline_check(deadline)?;
        let identity = process::process(tid)?;
        let task_scope = objects::pin_magic(format!("{}/task/{tid}", scope_path(scope)))?;
        let mapping_scope = objects::pin_magic(format!("/proc/{tid}"))?;
        let task_pin = pin_task_liveness(tgid, &identity, &task_scope, &mapping_scope, deadline)?;
        let uids = process::uids(tid)?;
        let mut namespaces = Vec::with_capacity(4);
        for name in ["user", "pid", "mnt", "net"] {
            namespaces.push(objects::pin_magic(format!("{}/ns/{name}", scope_path(&task_scope)))?);
        }
        let task = Self { tgid, identity, uids, scope: task_scope, mapping_scope, namespaces, task_pin };
        task.recheck(deadline)?;
        Ok(task)
    }
    fn thread_terminated(&self) -> io::Result<bool> {
        match &self.task_pin {
            Some(pin) => linux::pidfd_terminated(&**pin),
            None => Ok(false),
        }
    }
    pub fn recheck(&self, deadline: Instant) -> io::Result<()> {
        deadline_check(deadline)?;
        if self.thread_terminated()? { return Err(io::Error::from(io::ErrorKind::NotFound)); }
        if !process::process(self.identity.pid)?.same_identity(&self.identity)
            || process::uids(self.identity.pid)? != self.uids
        { return Err(io::Error::other("task identity or credentials changed")); }
        let task_scope = objects::pin_magic(format!("/proc/{}/task/{}", self.tgid, self.identity.pid))?;
        let mapping_scope = objects::pin_magic(format!("/proc/{}", self.identity.pid))?;
        if objects::identity(&task_scope)? != objects::identity(&self.scope)?
            || objects::identity(&mapping_scope)? != objects::identity(&self.mapping_scope)?
        { return Err(io::Error::other("task proc directory generation changed")); }
        recheck_namespaces(self)?;
        if !process::process(self.identity.pid)?.same_identity(&self.identity)
            || process::uids(self.identity.pid)? != self.uids
        { return Err(io::Error::other("task generation or credentials did not close")); }
        if self.thread_terminated()? { return Err(io::Error::from(io::ErrorKind::NotFound)); }
        #[cfg(test)]
        descriptor_capture_step(DescriptorCaptureStage::TaskValidated(self.identity.pid));
        Ok(())
    }
}

impl DescriptorTable {
    fn capture(task: &TaskScope, deadline: Instant) -> io::Result<Rc<Self>> {
        let (pins, missing) = capture_descriptors(task, deadline)?;
        Ok(Rc::new(Self { initial: DescriptorSnapshot::new(pins), repairs: RefCell::new(Vec::new()),
            missing: Cell::new(missing), sealed_epoch: Cell::new(0) }))
    }
    fn latest(&self) -> Rc<DescriptorSnapshot> {
        self.repairs.borrow().last().unwrap_or(&self.initial).clone()
    }
    fn prove(&self, task: &TaskScope, references: &References,
        repair: &mut Option<&mut NativeNegativeProof<'_>>, fresh: bool) -> io::Result<()> {
        for snapshot in std::iter::once(&self.initial).chain(self.repairs.borrow().iter()) {
            snapshot.prove(task, references, repair, fresh)?;
        }
        Ok(())
    }
}

impl References {
    fn collect(task: &TaskScope, all_terminal: bool, deadline: Instant,
        _repair: &mut Option<&mut NativeNegativeProof<'_>>,
        prior: Option<Rc<DescriptorTable>>, memory: MemoryAlias) -> io::Result<Self> {
        let base = scope_path(&task.scope);
        let no_mm = no_mm_role(task, all_terminal, deadline)?;
        let root = pin_optional(format!("{base}/root"), no_mm, deadline)?;
        let cwd = pin_optional(format!("{base}/cwd"), no_mm, deadline)?;
        let exe = pin_optional(format!("{base}/exe"), no_mm, deadline)?;
        if root.as_ref().is_some_and(|held| !held.directory)
            || cwd.as_ref().is_some_and(|held| !held.directory)
        { return Err(io::Error::other("invalid task directory capability")); }
        let table = match prior { Some(table) => table, None => DescriptorTable::capture(task, deadline)? };
        let descriptors = Rc::clone(&table.initial);
        memory.recheck(deadline)?;
        if memory.initial.borrow().is_none() {
            let (pins, incomplete) = capture_mappings(task, deadline).map_err(descriptor_proof_error)?;
            *memory.initial.borrow_mut() = Some(MappingSnapshot::new(pins, &memory.budget, deadline)?);
            memory.incomplete.set(incomplete);
            #[cfg(test)]
            descriptor_capture_step(DescriptorCaptureStage::MappingRetained(task.identity.pid));
            memory.recheck(deadline)?;
        }
        let mappings = Rc::clone(memory.initial.borrow().as_ref().unwrap());
        mappings.qualify()?;
        if no_mm && (exe.is_some() || !descriptors.is_empty() || table.missing.get() || !mappings.is_empty()) {
            return Err(io::Error::other("resource-empty task gained user resources"));
        }
        for held in root.iter().chain(cwd.iter()).chain(exe.iter()) { qualify_object(held)?; }
        Ok(Self { root, cwd, exe, descriptors, mappings, no_mm, table, memory,
            closing_witness: RefCell::new(Vec::new()) })
    }

    fn recheck_task(&self, task: &TaskScope, all_terminal: bool, deadline: Instant,
        repair: &mut Option<&mut NativeNegativeProof<'_>>, epoch: u64, budget: &Cell<usize>) -> io::Result<()> {
        let checked: io::Result<()> = (|| {
        task.recheck(deadline)?;
        let base = scope_path(&task.scope);
        if no_mm_role(task, all_terminal, deadline)? != self.no_mm {
            return Err(io::Error::other("task mm resource role changed"));
        }
        for (name, held) in [("root", &self.root), ("cwd", &self.cwd), ("exe", &self.exe)] {
            match held {
                Some(held) => { held.recheck(format!("{base}/{name}"), deadline)?; qualify_object(held)?; }
                None => if pin_optional(format!("{base}/{name}"), self.no_mm, deadline)?.is_some() {
                    return Err(io::Error::other("task gained root cwd or executable"));
                },
            }
        }
        self.recheck_descriptors(task, deadline, repair, epoch, budget)?;
        // Mapping failures cannot escape into whole-task recapture.
        self.recheck_mappings(task, deadline, repair, epoch).map_err(descriptor_proof_error)?;
        if no_mm_role(task, all_terminal, deadline)? != self.no_mm {
            return Err(io::Error::other("task resources changed during recheck"));
        }
        task.recheck(deadline)
        })();
        if let Err(error) = &checked {
            if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::Interrupted) {
                if repair.is_some() { self.table.prove(task, self, repair, false)?; }
            }
        }
        checked
    }

    pub fn mapping_generation(&self) -> usize { self.memory.repairs.borrow().len() }

    fn recheck_mapping_context(&self, task: &TaskScope, deadline: Instant) -> io::Result<()> {
        task.recheck(deadline)?;
        self.memory.recheck(deadline)?;
        for (name, held) in [("root", &self.root), ("cwd", &self.cwd), ("exe", &self.exe)] {
            match held {
                Some(held) => held.recheck(format!("{}/{name}", scope_path(&task.scope)), deadline)?,
                None => if pin_optional(format!("{}/{name}", scope_path(&task.scope)), self.no_mm, deadline)?.is_some() {
                    return Err(io::Error::other("mapping context gained root cwd or executable"));
                },
            }
        }
        task.recheck(deadline)
    }

    pub fn mapping_context(&self, task: &TaskScope, deadline: Instant) -> io::Result<MappingContext> {
        self.recheck_mapping_context(task, deadline)?;
        // These are additional retained resource-witness FDs, not Rc copies
        // of mapping pins. Reserve them against the same global authority.
        self.memory.budget.reserve(self.root.iter().count() + self.cwd.iter().count()
            + self.exe.iter().count())?;
        let duplicate = |held: &Option<Held>| -> io::Result<Option<Held>> {
            held.as_ref().map(|held| Ok(Held { file: held.file.try_clone()?,
                identity: held.identity, mount: held.mount, directory: held.directory })).transpose()
        };
        let context = MappingContext { memory: self.memory.clone(), mappings: Rc::clone(&self.mappings),
            generation: self.mapping_generation(),
            task: TaskScope { tgid: task.tgid, identity: process::process(task.identity.pid)?,
                uids: task.uids, scope: task.scope.try_clone()?, mapping_scope: task.mapping_scope.try_clone()?,
                task_pin: task.task_pin.clone(),
                namespaces: task.namespaces.iter().map(File::try_clone).collect::<io::Result<_>>()? },
            resources: [duplicate(&self.root)?, duplicate(&self.cwd)?, duplicate(&self.exe)?] };
        self.recheck_mapping_context(task, deadline)?;
        Ok(context)
    }

    fn prove_resources(&self, task: &TaskScope,
        repair: &mut Option<&mut NativeNegativeProof<'_>>, fresh: bool) -> io::Result<()> {
        let proof = repair.as_mut().ok_or_else(|| io::Error::other("missing native process proof"))?;
        for (kind, held) in self.root.iter().map(|held| (ResourceKind::Root, held))
            .chain(self.cwd.iter().map(|held| (ResourceKind::Cwd, held)))
            .chain(self.exe.iter().map(|held| (ResourceKind::Exe, held))) {
            qualify_object(held)?;
            proof.object(task, held, kind, fresh).map_err(descriptor_proof_error)?;
        }
        self.prove_mapping_snapshot(&self.mappings, task, repair)?;
        self.prove_mapping_repairs(task, repair)?;
        self.table.prove(task, self, repair, fresh)?;
        Ok(())
    }

    fn prove_mapping_snapshot(&self, snapshot: &Rc<MappingSnapshot>, task: &TaskScope,
        repair: &mut Option<&mut NativeNegativeProof<'_>>) -> io::Result<()> {
        let proof = repair.as_mut().ok_or_else(|| io::Error::other("missing native mapping proof"))?;
        snapshot.qualify()?;
        proof.mappings(task, self, snapshot).map_err(descriptor_proof_error)
    }

    fn prove_repaired_descriptors(&self, task: &TaskScope,
        repair: &mut Option<&mut NativeNegativeProof<'_>>) -> io::Result<()> {
        if !self.table.repairs.borrow().is_empty() { self.table.prove(task, self, repair, false)?; }
        Ok(())
    }

    pub fn uncharged_descriptor_pin_count(&self) -> usize {
        if self.descriptors.claim_charge() { self.descriptors.len() } else { 0 }
    }

    fn prove_closing_witness(&self, process: &ProcessScope,
        repair: &mut Option<&mut NativeNegativeProof<'_>>) -> io::Result<()> {
        for (index, snapshot) in self.closing_witness.borrow().iter() {
            snapshot.prove_resources(&process.tasks[*index], repair, false)?;
        }
        Ok(())
    }

    /// Departure releases live-slot seals, never the retained capability graph.
    pub fn qualify_retained(&self, deadline: Instant) -> io::Result<()> {
        for held in self.root.iter().chain(self.cwd.iter()).chain(self.exe.iter()) {
            deadline_check(deadline)?;
            qualify_object(held)?;
        }
        deadline_check(deadline)?;
        self.mappings.qualify()?;
        for snapshot in self.memory.repairs.borrow().iter() {
            deadline_check(deadline)?;
            snapshot.qualify()?;
        }
        for snapshot in std::iter::once(&self.table.initial).chain(self.table.repairs.borrow().iter()) {
            if !snapshot.unqualified.is_empty() {
                return Err(io::Error::other("unqualified retained descriptor pin"));
            }
            for (_, held) in snapshot.iter() {
                deadline_check(deadline)?;
                qualify_object(held)?;
            }
        }
        for (_, witness) in self.closing_witness.borrow().iter() { witness.qualify_retained(deadline)?; }
        Ok(())
    }

    pub fn descriptor_pin_count(&self) -> usize {
        self.unique_descriptor_pin_count(&mut BTreeSet::new())
    }

    pub fn unique_descriptor_pin_count(&self, seen: &mut BTreeSet<usize>) -> usize {
        let mut total = 0;
        for snapshot in std::iter::once(&self.table.initial).chain(self.table.repairs.borrow().iter()) {
            if seen.insert(Rc::as_ptr(snapshot) as usize) {
                total += snapshot.len() + snapshot.unqualified.len();
            }
        }
        for (_, witness) in self.closing_witness.borrow().iter() {
            total += witness.unique_descriptor_pin_count(seen);
        }
        total
    }

    /// Root-local scope-digest provenance, not admission authority. Count every
    /// retained observation; the caller bounds detail across the whole response.
    pub fn write_closed_descriptor_receipt(&self, seen: &mut BTreeSet<usize>,
        receipt: &mut Vec<u8>, remaining: &mut usize, deadline: Instant) -> io::Result<usize> {
        use std::io::Write as _;
        let mut count = 0;
        for snapshot in std::iter::once(&self.table.initial).chain(self.table.repairs.borrow().iter()) {
            if !snapshot.closed.is_empty() && seen.insert(Rc::as_ptr(snapshot) as usize) {
                for observed in &snapshot.closed {
                    deadline_check(deadline)?;
                    count += 1;
                    if *remaining != 0 {
                        writeln!(receipt, "closed_nonpath_descriptor task={} start={} fd={} kind={:?}",
                            observed.task, observed.start, observed.number, observed.kind)?;
                        *remaining -= 1;
                    }
                }
            }
        }
        for (_, witness) in self.closing_witness.borrow().iter() {
            count += witness.write_closed_descriptor_receipt(seen, receipt, remaining, deadline)?;
        }
        Ok(count)
    }

    pub fn closing_non_descriptor_pin_count(&self) -> usize {
        self.memory.repairs.borrow().iter().map(|snapshot| snapshot.len()).sum::<usize>()
            + self.closing_witness.borrow().iter().map(|(_, snapshot)|
                snapshot.root.iter().count() + snapshot.cwd.iter().count()
                    + snapshot.exe.iter().count() + snapshot.mappings.len()
                    + snapshot.closing_non_descriptor_pin_count()).sum::<usize>()
    }


    /// Count physical mapping pins across all logical aliases and witnesses.
    pub fn unique_mapping_pin_count(&self, seen: &mut BTreeSet<usize>) -> usize {
        let mut total = 0;
        for snapshot in std::iter::once(&self.mappings).chain(self.memory.repairs.borrow().iter()) {
            if seen.insert(Rc::as_ptr(snapshot) as usize) { total += snapshot.len(); }
        }
        for (_, witness) in self.closing_witness.borrow().iter() {
            total += witness.unique_mapping_pin_count(seen);
        }
        total
    }

    pub fn closing_context_pin_count(&self) -> usize {
        self.closing_witness.borrow().iter().map(|(_, snapshot)|
            snapshot.root.iter().count() + snapshot.cwd.iter().count()
                + snapshot.exe.iter().count() + snapshot.closing_context_pin_count()).sum()
    }

    pub fn current_descriptor_count(&self) -> usize {
        self.table.latest().len()
    }

    fn prove_mapping_repairs(&self, task: &TaskScope,
        repair: &mut Option<&mut NativeNegativeProof<'_>>) -> io::Result<()> {
        for snapshot in self.memory.repairs.borrow().iter() {
            self.prove_mapping_snapshot(snapshot, task, repair)?;
        }
        Ok(())
    }

    fn recheck_mappings(&self, task: &TaskScope, deadline: Instant,
        repair: &mut Option<&mut NativeNegativeProof<'_>>, epoch: u64) -> io::Result<()> {
        self.memory.recheck(deadline)?;
        if self.memory.sealed_epoch.get() == epoch {
            return self.prove_mapping_repairs(task, repair);
        }
        loop {
            let mut changed = Vec::new();
            let checked = {
                let snapshots = self.memory.repairs.borrow();
                let latest = snapshots.last().unwrap_or(&self.mappings);
                if self.memory.incomplete.get() {
                    Err(io::Error::new(io::ErrorKind::Interrupted, MappingGenerationChanged::IncompleteCapture))
                } else { check_mappings(latest, task, deadline, &mut changed) }
            };
            if !changed.is_empty() {
                let snapshot = MappingSnapshot::new(changed, &self.memory.budget, deadline)?;
                self.memory.repairs.borrow_mut().push(Rc::clone(&snapshot));
                self.memory.incomplete.set(true);
                if repair.is_some() { self.prove_mapping_snapshot(&snapshot, task, repair)?; }
            }
            let retry_error = match checked {
                Ok(()) => {
                    self.memory.recheck(deadline)?;
                    self.prove_mapping_repairs(task, repair)?;
                    self.memory.sealed_epoch.set(epoch);
                    return Ok(());
                }
                Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::Interrupted)
                    && repair.is_some() => error,
                Err(error) => return Err(error),
            };
            // Every old/replacement pin survives and must be native negative.
            self.prove_mapping_snapshot(&self.mappings, task, repair)?;
            self.prove_mapping_repairs(task, repair)?;
            if self.memory.passes.get() >= PROCESS_CLOSING_PASSES {
                return Err(io::Error::other(ResourceProofFailure::MappingClosing {
                    passes: self.memory.passes.get(), cause: retry_error,
                }));
            }
            self.memory.passes.set(self.memory.passes.get() + 1);
            self.memory.recheck(deadline)?;
            task.recheck(deadline)?;
            let (pins, incomplete) = capture_mappings(task, deadline)?;
            let snapshot = MappingSnapshot::new(pins, &self.memory.budget, deadline)?;
            // Diagnostics only: map_files already excludes no-file anonymous
            // VMAs. Distinguish range splits from genuinely new backing objects
            // using only the pins already charged by this ordinary repair.
            {
                let prior = self.memory.repairs.borrow();
                let latest = prior.last().unwrap_or(&self.mappings);
                let seen: BTreeSet<_> = std::iter::once(&self.mappings).chain(prior.iter())
                    .flat_map(|pins| pins.iter().map(|(_, held)| (held.identity, held.mount))).collect();
                let fresh: BTreeSet<_> = snapshot.iter()
                    .map(|(_, held)| (held.identity, held.mount)).collect();
                let added = snapshot.iter().filter(|(name, _)|
                    latest.binary_search_by(|(old, _)| old.cmp(name)).is_err()).count();
                let removed = latest.iter().filter(|(name, _)|
                    snapshot.binary_search_by(|(new, _)| new.cmp(name)).is_err()).count();
                eprintln!("worktree-holder-evidence: mapping-repair-delta pid={} pass={} old_ranges={} fresh_ranges={} added_ranges={} removed_ranges={} seen_identities={} fresh_identities={} new_identities={} known_identities={} incomplete={}",
                    task.identity.pid, self.memory.passes.get(), latest.len(), snapshot.len(),
                    added, removed, seen.len(), fresh.len(), fresh.difference(&seen).count(),
                    fresh.intersection(&seen).count(), incomplete);
            }
            self.memory.repairs.borrow_mut().push(Rc::clone(&snapshot));
            self.memory.incomplete.set(incomplete);
            self.prove_mapping_snapshot(&snapshot, task, repair)?;
        }
    }

    fn recheck_descriptors(&self, task: &TaskScope, deadline: Instant,
        repair: &mut Option<&mut NativeNegativeProof<'_>>, epoch: u64, budget: &Cell<usize>) -> io::Result<()> {
        if self.table.missing.get() {
            return Err(io::Error::other("missing descriptor requires process closing proof"));
        }
        if self.table.sealed_epoch.get() == epoch {
            return self.prove_repaired_descriptors(task, repair);
        }
        let checked = check_descriptors(&self.table, task, deadline, repair, budget);
        if checked.is_ok() {
            self.prove_repaired_descriptors(task, repair)?;
            self.table.sealed_epoch.set(epoch);
            return Ok(());
        }
        if let Err(error) = &checked {
            if !matches!(error.kind(), io::ErrorKind::Interrupted | io::ErrorKind::NotFound) { return checked; }
        }
        if repair.is_none() { return checked; }
        for pass in 0..FD_SNAPSHOT_PASSES {
            if budget.get() == FD_SNAPSHOT_PASSES {
                return Err(io::Error::other(DescriptorInstability::StablePair));
            }
            budget.set(budget.get() + 1);
            if pass != 0 {
                task.recheck(deadline)?;
                let (pins, missing) = capture_descriptors(task, deadline)?;
                let snapshot = DescriptorSnapshot::new(pins);
                self.table.repairs.borrow_mut().push(Rc::clone(&snapshot));
                self.table.missing.set(missing);
                snapshot.prove(task, self, repair, true)?;
                self.table.prove(task, self, repair, false)?;
                if missing { return Err(io::Error::other("missing descriptor requires process closing proof")); }
            } else {
                self.table.prove(task, self, repair, false)?;
            }
            match check_descriptors(&self.table, task, deadline, repair, budget) {
                Ok(()) => {
                    task.recheck(deadline)?;
                    self.table.sealed_epoch.set(epoch);
                    return Ok(());
                }
                Err(error) if matches!(error.kind(), io::ErrorKind::Interrupted | io::ErrorKind::NotFound) => (),
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::other(DescriptorInstability::StablePair))
    }
}


fn descriptor_proof_error(error: io::Error) -> io::Error {
    if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::Interrupted) {
        // The request-level ENOENT retry must not forget an unclassified FD.
        io::Error::other(ResourceProofFailure::Descriptor(error))
    } else { error }
}

#[cfg(test)]
mod descriptor_failure_tests {
    #[test]
    fn failed_native_proof_cannot_enter_outer_capture_retry() {
        for errno in [2, 4] {
            let error = super::descriptor_proof_error(std::io::Error::from_raw_os_error(errno));
            assert_eq!(error.kind(), std::io::ErrorKind::Other);
            assert_eq!(error.raw_os_error(), None);
            assert_eq!(super::process_lifecycle_error(&error), errno == 2);
        }
        for errno in [1, 13, 95] {
            let error = super::descriptor_proof_error(std::io::Error::from_raw_os_error(errno));
            assert_eq!(error.raw_os_error(), Some(errno));
        }
    }

    #[test]
    fn mapping_closing_budget_preserves_only_native_lifecycle_causes() {
        for errno in [2, 3, 4, 13, 95] {
            let error = std::io::Error::other(super::ResourceProofFailure::MappingClosing {
                passes: super::PROCESS_CLOSING_PASSES,
                cause: std::io::Error::from_raw_os_error(errno),
            });
            assert_eq!(error.kind(), std::io::ErrorKind::Other);
            assert_eq!(super::process_lifecycle_error(&error), matches!(errno, 2 | 3));
            assert!(error.to_string().contains("passes=3, last-failure="));
        }
        let error = std::io::Error::other(super::ResourceProofFailure::MappingClosing {
            passes: super::PROCESS_CLOSING_PASSES,
            cause: std::io::Error::other("unqualified mapping"),
        });
        assert!(!super::process_lifecycle_error(&error));
        for change in [super::MappingGenerationChanged::IncompleteCapture,
            super::MappingGenerationChanged::Membership, super::MappingGenerationChanged::Object,
            super::MappingGenerationChanged::Closing] {
            let error = std::io::Error::other(super::ResourceProofFailure::MappingClosing {
                passes: super::PROCESS_CLOSING_PASSES,
                cause: std::io::Error::new(std::io::ErrorKind::Interrupted, change),
            });
            assert!(super::process_lifecycle_error(&error),
                "native mapping churn is eligible only for later retained-pidfd exit proof");
        }
        assert!(!super::process_lifecycle_error(&std::io::Error::new(
            std::io::ErrorKind::Interrupted, "process mapping object changed")),
            "a matching string or arbitrary interruption is not typed native evidence");
    }

    #[test]
    fn closing_diagnostics_preserve_typed_fail_closed_classification() {
        let error = std::io::Error::other(super::ClosingExhaustion {
            instability: super::DescriptorInstability::ProcessClosing,
            epoch: 7,
            used_at_entry: 2,
            attempted: 1,
            pair_used_at_entry: 5,
            missing_at_entry: false,
            counts: super::ClosingCounts {
                succeeded: 1, incomplete: 1, task_seal: 1, class_seal: 1,
            },
            last_failure: Some(std::io::Error::new(std::io::ErrorKind::Interrupted,
                "descriptor slot changed")),
        });
        assert!(matches!(super::descriptor_instability(&error),
            Some(super::DescriptorInstability::ProcessClosing)));
        assert!(!super::process_lifecycle_error(&error));
        assert_eq!(error.kind(), std::io::ErrorKind::Other);
        assert_eq!(error.to_string(), "process closing pass budget exhausted (epoch=7, used-at-entry=2, attempted=1, succeeded=1, missing-capture=1, task-seal=1, class-seal=1, pair-used-at-entry=5, missing-at-entry=false, last-failure=descriptor slot changed)");
    }
}

/// Deterministic owned-target races; the separate metadata-failure switch is
/// an explicitly injected classifier-boundary negative, not a native stat error.
#[cfg(test)]
pub(crate) enum DescriptorCaptureStage {
    BeforePin(u32, u32), Missing(u32, u32), Complete(u32), BeforeSeal(u32),
    FilesComparison(u32, u32), TaskMembership(u32), TaskValidated(u32),
    MapPinned(u32, Identity),
    MappingRetained(u32),
    MemoryComparison(u32, u32),
    NonpathBeforePin(u32, u32), NonpathAfterReadlink(u32, u32),
    NonpathAfterOpen(u32, u32), NonpathComplete(u32),
    MembershipComparison(u32), MembershipClassified(bool),
    MembershipBeforeCapture(u32), MembershipBeforePostScan,
}
#[cfg(test)]
thread_local! {
    static DESCRIPTOR_METADATA_FAILURE: Cell<bool> = const { Cell::new(false) };
    // Explicit classifier-boundary negative, not a claimed native KCMP errno.
    static MEMBERSHIP_COMPARISON_FAILURE: Cell<bool> = const { Cell::new(false) };
    static DESCRIPTOR_CAPTURE_HOOK:
        RefCell<Option<Box<dyn FnMut(DescriptorCaptureStage)>>> = RefCell::new(None);
}
#[cfg(test)]
pub(crate) fn membership_comparison_failure(failed: bool) {
    MEMBERSHIP_COMPARISON_FAILURE.with(|slot| slot.set(failed));
}
#[cfg(test)]
pub(crate) fn descriptor_capture_hook(hook: Option<Box<dyn FnMut(DescriptorCaptureStage)>>) {
    DESCRIPTOR_CAPTURE_HOOK.with(|slot| *slot.borrow_mut() = hook);
}
#[cfg(test)]
fn descriptor_capture_step(stage: DescriptorCaptureStage) {
    DESCRIPTOR_CAPTURE_HOOK.with(|slot| {
        if let Some(hook) = slot.borrow_mut().as_mut() { hook(stage); }
    });
}

fn capture_descriptors(task: &TaskScope, deadline: Instant) -> io::Result<(Vec<(u32, Held)>, bool)> {
    let base = scope_path(&task.scope);
    let mut descriptors = Vec::new();
    let mut missing = false;
    for number in numbers(format!("{base}/fd"), deadline)? {
        if descriptors.len() >= OBJECT_LIMIT { return Err(io::Error::other("descriptor capacity")); }
        #[cfg(test)]
        descriptor_capture_step(DescriptorCaptureStage::BeforePin(task.identity.pid, number));
        // ENOENT is recorded as unresolved uncertainty, never as a negative.
        // Only ProcessScope's full-process closing witness may discharge it.
        let held = match Held::pin(format!("{base}/fd/{number}"), deadline) {
            Ok(held) => held,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                missing = true;
                #[cfg(test)]
                descriptor_capture_step(DescriptorCaptureStage::Missing(task.identity.pid, number));
                continue;
            }
            Err(error) => return Err(descriptor_proof_error(error)),
        };
        qualify_object(&held)?;
        descriptors.push((number, held));
    }
    #[cfg(test)]
    descriptor_capture_step(DescriptorCaptureStage::Complete(task.identity.pid));
    Ok((descriptors, missing))
}

/// Keep the strict fast path. Only a failed descriptor pair can enter the
/// bounded non-path repair; task, view, class and all other seals stay outside.
fn check_descriptors(table: &DescriptorTable, task: &TaskScope,
    deadline: Instant, repair: &mut Option<&mut NativeNegativeProof<'_>>,
    budget: &Cell<usize>) -> io::Result<()> {
    let previous = table.latest();
    match check_descriptor_snapshot(&previous, task, deadline, repair) {
        Err(error) if repair.is_some()
            && matches!(error.kind(), io::ErrorKind::Interrupted | io::ErrorKind::NotFound) => {
            if budget.get() >= FD_SNAPSHOT_PASSES {
                return Err(io::Error::other(DescriptorInstability::StablePair));
            }
            budget.set(budget.get() + 1);
            check_nonpath_descriptor_pair(table, &previous, task, deadline, repair)
        }
        result => result,
    }
}

/// Filesystem magic, never file type: a FIFO/socket/device inode on a candidate
/// filesystem is path-bearing. Namespace custody and file/memfd churn remain
/// strict. Anonymous objects use the existing closed, typed qualification.
fn nonpath_descriptor(held: &Held) -> io::Result<bool> {
    Ok(match linux::filesystem_type(&held.file)? {
        0x50495045 | 0x534f434b => true,
        0x09041934 => anonymous_kernel_object(&fs::read_link(scope_path(&held.file))?)
            .path_class() == KernelObjectPathClass::NonPathKernelObject,
        _ => false,
    })
}

fn check_nonpath_descriptor_pair(table: &DescriptorTable, previous: &Rc<DescriptorSnapshot>,
    task: &TaskScope, deadline: Instant,
    repair: &mut Option<&mut NativeNegativeProof<'_>>) -> io::Result<()> {
    let base = scope_path(&task.scope);
    let mut pins = Vec::new();
    let mut closed = Vec::new();
    let mut unqualified = Vec::new();
    let mut capture_error = None;
    let mut missing = None;
    // E1: attempt a fresh native open for EVERY current occupant. A label is
    // evidence only when that open itself returns ENOENT, never after opening.
    for (visited, number) in numbers(format!("{base}/fd"), deadline)?.into_iter().enumerate() {
        if visited >= OBJECT_LIMIT { return Err(io::Error::other("descriptor capacity")); }
        deadline_check(deadline)?;
        let path = format!("{base}/fd/{number}");
        #[cfg(test)]
        descriptor_capture_step(DescriptorCaptureStage::NonpathBeforePin(task.identity.pid, number));
        let observed = fs::read_link(&path);
        #[cfg(test)]
        descriptor_capture_step(DescriptorCaptureStage::NonpathAfterReadlink(task.identity.pid, number));
        deadline_check(deadline)?;
        match objects::pin_magic(&path) {
            Ok(file) => {
                #[cfg(test)]
                descriptor_capture_step(DescriptorCaptureStage::NonpathAfterOpen(task.identity.pid, number));
                match Held::from_pin(file) {
                    Ok(held) => pins.push((number, held)),
                    Err((file, error)) => {
                        unqualified.push(file);
                        capture_error.get_or_insert_with(|| descriptor_proof_error(error));
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if let Some(kind) = observed.as_deref().ok().and_then(observed_closed_kind) {
                    closed.push(ClosedDescriptorObservation { number, kind,
                        task: task.identity.pid, start: task.identity.start });
                } else {
                    missing.get_or_insert_with(|| {
                        let observed_name = observed.as_ref().ok().map(|name|
                            objects::diagnostic_kernel_name(name, deadline));
                        io::Error::other(format!(
                            "non-path descriptor slot vanished unobserved task={} start={} slot={} pin_errno={:?} pin_kind={:?} readlink_ok={} readlink_errno={:?} readlink_kind={:?} observed_object={:?} observed_name={:?}",
                            task.identity.pid, task.identity.start, number, error.raw_os_error(), error.kind(),
                            observed.is_ok(), observed.as_ref().err().and_then(io::Error::raw_os_error),
                            observed.as_ref().err().map(io::Error::kind),
                            observed.as_ref().ok().map(|name| anonymous_kernel_object(name)), observed_name))
                    });
                }
            }
            Err(error) => { capture_error.get_or_insert_with(|| descriptor_proof_error(error)); }
        }
    }
    let snapshot = Rc::new(DescriptorSnapshot { pins, closed, unqualified,
        charged: Cell::new(false), qualified: Cell::new(false) });
    // Retain before proof, including closed observations and failed/positive
    // native opens. Each epoch must observe anew; old labels grant no authority.
    table.repairs.borrow_mut().push(Rc::clone(&snapshot));
    if missing.is_some() || capture_error.is_some() { table.missing.set(true); }
    snapshot.prove_witness(task, repair)?;
    previous.prove_witness(task, repair)?;
    if let Some(error) = capture_error { return Err(error); }
    if let Some(error) = missing { return Err(error); }
    #[cfg(test)]
    descriptor_capture_step(DescriptorCaptureStage::NonpathComplete(task.identity.pid));
    for (number, old) in previous.iter() {
        match snapshot.binary_search_by_key(number, |(number, _)| *number) {
            Ok(index) => {
                let current = &snapshot[index].1;
                if current.identity == old.identity && current.mount == old.mount
                    && current.directory == old.directory { continue; }
                if !nonpath_descriptor(old)? || !nonpath_descriptor(current)? {
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "path-bearing descriptor slot changed"));
                }
            }
            Err(_) if nonpath_descriptor(old)? => (),
            Err(_) => return Err(io::Error::new(io::ErrorKind::Interrupted, "path-bearing descriptor slot closed")),
        }
    }
    for (number, current) in snapshot.iter() {
        if previous.binary_search_by_key(number, |(number, _)| *number).is_err()
            && !nonpath_descriptor(current)? {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "path-bearing descriptor slot appeared"));
        }
    }
    // E2 may lose already observed closed numbers, never gain an unpinned
    // number. The caller's existing cumulative retries handle any new slot.
    for number in numbers(format!("{base}/fd"), deadline)? {
        if snapshot.binary_search_by_key(&number, |(number, _)| *number).is_err() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "descriptor subset pair did not close"));
        }
    }
    Ok(())
}

fn check_descriptor_snapshot(descriptors: &[(u32, Held)], task: &TaskScope,
    deadline: Instant, repair: &mut Option<&mut NativeNegativeProof<'_>>) -> io::Result<()> {
    #[cfg(test)]
    descriptor_capture_step(DescriptorCaptureStage::BeforeSeal(task.identity.pid));
    let base = scope_path(&task.scope);
    let current = numbers(format!("{base}/fd"), deadline)?;
    if !current.iter().copied().eq(descriptors.iter().map(|(number, _)| *number)) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "task descriptor membership changed"));
    }
    for (number, held) in descriptors {
        deadline_check(deadline)?;
        if repair.as_mut().map(|proof| proof.fixed_descriptor_disjoint(held)).transpose()?.unwrap_or(false) {
            // Inspect the CURRENT slot, not just its retained old pin: closing
            // a disjoint FD and reusing its number for a candidate must HOLD.
            // Fixed objects cannot traverse mount edges, so an unchanged inode
            // needs no duplicate O_PATH pin or per-object mount-ID reseal.
            held.recheck_fixed_descriptor(format!("{base}/fd/{number}"))?;
        } else {
            held.recheck(format!("{base}/fd/{number}"), deadline)?;
            qualify_object(held)?;
        }
    }
    if numbers(format!("{base}/fd"), deadline)? != current {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "task descriptor pair did not close"));
    }
    Ok(())
}

/// Enumerate all visible thread-group leaders without a UID/name filter.
pub fn process_ids(deadline: Instant) -> io::Result<Vec<u32>> { numbers("/proc", deadline) }

#[cfg(test)]
mod fixed_descriptor_tests {
    use super::*;
    #[test]
    fn actual_fixed_descriptor_slot_reuse_keeps_candidate_identity_veto() {
        struct Owned(std::path::PathBuf);
        impl Drop for Owned {
            fn drop(&mut self) {
                let _ = fs::remove_file(self.0.join("outside"));
                let _ = fs::remove_file(self.0.join("candidate"));
                let _ = fs::remove_dir(&self.0);
            }
        }
        let root = std::env::temp_dir().join(format!("holder-fixed-fd-{}-{}",
            std::process::id(), linux::boot_time_ns().unwrap()));
        fs::create_dir(&root).unwrap();
        let root = Owned(root);
        fs::write(root.0.join("outside"), b"old excluded inode").unwrap();
        fs::write(root.0.join("candidate"), b"candidate inode").unwrap();
        let original = File::open(root.0.join("outside")).unwrap();
        let candidate = File::open(root.0.join("candidate")).unwrap();
        let slot = format!("/proc/self/fd/{}", original.as_raw_fd());
        let held = Held::pin(&slot, Instant::now() + std::time::Duration::from_secs(5)).unwrap();
        held.recheck_fixed_descriptor(&slot).unwrap();
        assert_ne!(held.identity, objects::identity(&candidate).unwrap());
        unsafe extern "C" { fn dup2(old: i32, new: i32) -> i32; }
        // Both descriptors are owned by this test. Replace only its original
        // slot, retaining the old O_PATH pin exactly as a census would.
        assert_eq!(unsafe { dup2(candidate.as_raw_fd(), original.as_raw_fd()) }, original.as_raw_fd());
        assert_eq!(objects::identity(&held.file).unwrap(), held.identity);
        assert_eq!(held.recheck_fixed_descriptor(&slot).unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(objects::identity(&original).unwrap(), objects::identity(&candidate).unwrap());
    }
}

#[cfg(test)]
mod member_generation_memo_tests {
    use super::*;
    #[test]
    #[ignore = "requires real-root native pidfd and proc inspection"]
    fn actual_member_generation_memo_expires_and_keeps_native_exit_witness() {
        struct Owned(std::process::Child);
        impl Drop for Owned {
            fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
        }
        let mut child = Owned(std::process::Command::new("sleep").arg("30").spawn().unwrap());
        let pid = child.0.id();
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        let group = objects::pin_magic(format!("/proc/{pid}")).unwrap();
        let task = TaskScope::capture(pid, pid, &group, deadline).unwrap();
        assert!(task.task_pin.is_some(), "native PIDFD_THREAD proof required");
        let active = Rc::new(Cell::new(true));
        let epoch = Rc::new(Cell::new(1));
        let member = MemoryMember {
            identity: process::process(pid).unwrap(), tgid: pid,
            scope: task.scope.try_clone().unwrap(),
            mapping_scope: task.mapping_scope.try_clone().unwrap(),
            leader: process::process(pid).unwrap(), pidfd: linux::pin_process(pid).unwrap(),
            task_pin: task.task_pin.clone(), group,
            resource_epoch: Rc::clone(&epoch), resource_phase_active: Rc::clone(&active),
            generation_epoch: Cell::new(0),
        };
        MEMORY_MEMBER_GENERATION_WORK.with(|work| work.set(0));
        for _ in 0..8 { assert!(member.present(deadline).unwrap()); }
        assert_eq!(MEMORY_MEMBER_GENERATION_WORK.with(Cell::get), 1);
        active.set(false);
        for _ in 0..2 { assert!(member.present(deadline).unwrap()); }
        assert_eq!(MEMORY_MEMBER_GENERATION_WORK.with(Cell::get), 3);
        epoch.set(2);
        active.set(true);
        for _ in 0..8 { assert!(member.present(deadline).unwrap()); }
        assert_eq!(MEMORY_MEMBER_GENERATION_WORK.with(Cell::get), 4);
        let class = MemoryClass {
            members: RefCell::new(vec![member]), representative: Cell::new(Some(0)),
            initial: RefCell::new(None), repairs: RefCell::new(Vec::new()),
            incomplete: Cell::new(false), passes: Rc::new(Cell::new(0)),
            budget: Rc::new(MappingBudget { count: Rc::new(Cell::new(0)), limit: 16 }),
            sealed_epoch: Cell::new(0),
        };
        class.recheck(deadline).unwrap();
        assert_eq!(MEMORY_MEMBER_GENERATION_WORK.with(Cell::get), 5);
        class.recheck(deadline).unwrap();
        assert_eq!(MEMORY_MEMBER_GENERATION_WORK.with(Cell::get), 6);
        // No task pin means no memo, even with a matching epoch.
        {
            let mut members = class.members.borrow_mut();
            let pin = members[0].task_pin.take();
            for _ in 0..2 { assert!(members[0].present(deadline).unwrap()); }
            assert_eq!(MEMORY_MEMBER_GENERATION_WORK.with(Cell::get), 8);
            members[0].task_pin = pin;
        }
        // The native exit witness must veto a hot generation memo.
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        assert!(!class.members.borrow()[0].present(deadline).unwrap());
    }

    #[test]
    #[ignore = "real-root Linux pidfds/KCMP_VM; packaged owned memory fixture; serial"]
    fn actual_reparented_memory_representative_keeps_generation_and_candidate_pins() {
        use std::io::{BufRead, Write};
        use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
        struct Owned {
            child: Child, input: Option<ChildStdin>,
            output: std::io::BufReader<ChildStdout>, root: std::path::PathBuf,
        }
        impl Drop for Owned {
            fn drop(&mut self) {
                self.input.take();
                let _ = self.child.kill(); let _ = self.child.wait();
                let _ = fs::remove_file(self.root.join("candidate"));
                let _ = fs::remove_dir(&self.root);
            }
        }
        let root = std::env::temp_dir().join(format!("holder-reparent-{}-{}",
            std::process::id(), linux::boot_time_ns().unwrap()));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("candidate"), [0u8; 4096]).unwrap();
        let candidate = File::open(root.join("candidate")).unwrap();
        let candidate_identity = objects::identity(&candidate).unwrap();
        let fixture = std::env::var_os("HOLDER_MEMORY_FIXTURE")
            .expect("provide the packaged owned memory fixture");
        let mut child = Command::new(fixture).arg("reparent").arg(root.join("candidate"))
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let input = child.stdin.take();
        let output = std::io::BufReader::new(child.stdout.take().unwrap());
        let mut owner = Owned { child, input, output, root };
        let mut line = String::new();
        assert_ne!(owner.output.read_line(&mut line).unwrap(), 0);
        let ready = line.split_whitespace().collect::<Vec<_>>();
        assert_eq!(ready.len(), 3); assert_eq!(ready[0], "READY");
        let parent = ready[1].parse::<u32>().unwrap();
        let pid = ready[2].parse::<u32>().unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(15);
        let before = process::process(pid).unwrap();
        assert_eq!(before.parent, parent);
        let classes = MemoryClasses::new();
        let mut original = ProcessScope::discover(pid, deadline).unwrap();
        original.use_memory_classes(Rc::clone(&classes)).unwrap();
        let index = original.task_index(pid).unwrap();
        let alias = original.memory_class(index, deadline).unwrap();
        let pins = original.collect_resources(index, deadline, None).unwrap().unwrap();
        assert!(pins.mappings.iter().any(|(_, held)| held.identity == candidate_identity));
        owner.input.as_mut().unwrap().write_all(b"p").unwrap();
        line.clear(); assert_ne!(owner.output.read_line(&mut line).unwrap(), 0);
        assert_eq!(line.trim(), "REPARENTED");
        let after = process::process(pid).unwrap();
        assert_eq!((before.pid, before.start), (after.pid, after.start));
        assert_eq!(after.parent, owner.child.id());
        assert!(!before.same_identity(&after), "ownership identity must still include parentage");
        assert!(!original.terminated().unwrap());
        assert!(alias.class.members.borrow()[alias.member].present(deadline).unwrap());
        alias.recheck(deadline).unwrap();
        // Parentage policy remains strict outside native memory-class identity.
        assert!(original.recheck(deadline).is_err());
        let mut current = ProcessScope::discover(pid, deadline).unwrap();
        current.use_memory_classes(Rc::clone(&classes)).unwrap();
        let current_index = current.task_index(pid).unwrap();
        let admitted = current.memory_class(current_index, deadline).unwrap();
        assert!(Rc::ptr_eq(&alias.class, &admitted.class));
        let current_pins = current.collect_resources(current_index, deadline, None).unwrap().unwrap();
        assert!(current_pins.mappings.iter().any(|(_, held)| held.identity == candidate_identity));
        classes.recheck(deadline).unwrap();
        assert!(pins.mappings.iter().any(|(_, held)| held.identity == candidate_identity));
        owner.input.as_mut().unwrap().write_all(b"q").unwrap();
        assert!(owner.child.wait().unwrap().success());
    }

    #[test]
    #[ignore = "requires isolated native-root Linux pidfds/KCMP_VM; serial, 60s/512M"]
    fn actual_many_distinct_memory_classes_bound_target_seals_and_keep_admission_vetoes() {
        use std::{cell::RefCell, process::{Child, Command, Stdio}, time::Duration};
        struct Owned(Vec<Child>);
        impl Drop for Owned {
            fn drop(&mut self) {
                for child in &mut self.0 { let _ = child.kill(); let _ = child.wait(); }
            }
        }
        struct Hook;
        impl Drop for Hook { fn drop(&mut self) { descriptor_capture_hook(None); } }
        fn spawn() -> Child {
            Command::new("sleep").arg("60").stdin(Stdio::null())
                .stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()
        }
        fn scope(pid: u32, classes: &Rc<MemoryClasses>, deadline: Instant) -> ProcessScope {
            let mut process = ProcessScope::discover(pid, deadline).unwrap();
            process.use_memory_classes(Rc::clone(classes)).unwrap();
            process
        }
        const DISTINCT: usize = 64;
        let deadline = Instant::now() + Duration::from_secs(30);
        let classes = MemoryClasses::new();
        let mut children = Owned(Vec::with_capacity(DISTINCT + 1));
        let mut scopes = Vec::with_capacity(DISTINCT + 1);
        for _ in 0..DISTINCT {
            children.0.push(spawn());
            let pid = children.0.last().unwrap().id();
            let process = scope(pid, &classes, deadline);
            process.memory_class(0, deadline).unwrap();
            scopes.push(process);
        }
        assert!(classes.comparison_available.get(), "must exercise native comparisons");
        assert_eq!(classes.classes.borrow().len(), DISTINCT, "exec'd children have distinct mm");
        children.0.push(spawn());
        let pid = children.0.last().unwrap().id();
        let target = scope(pid, &classes, deadline);
        let validations = Rc::new(Cell::new(0));
        let observed = Rc::clone(&validations);
        descriptor_capture_hook(Some(Box::new(move |stage| {
            if matches!(stage, DescriptorCaptureStage::TaskValidated(tid) if tid == pid) {
                observed.set(observed.get() + 1);
            }
        })));
        let hook = Hook;
        memory_class_work(true);
        let started = Instant::now();
        let admitted = target.memory_class(0, deadline).unwrap();
        assert!(started.elapsed() < Duration::from_secs(2), "bounded native negative class search");
        assert_eq!(validations.get(), 2, "one opening and closing target seal, not two per class");
        assert!(memory_class_work(false).1 >= DISTINCT, "the real unequal KCMP search must run");
        assert_eq!(classes.classes.borrow().len(), DISTINCT + 1);

        // A positive lookup after every unequal class still keeps its fresh
        // positive-admission seal and native sharing authority.
        let same = scope(pid, &classes, deadline);
        validations.set(0);
        let shared = same.memory_class(0, deadline).unwrap();
        assert!(Rc::ptr_eq(&admitted.class, &shared.class));
        assert_eq!(validations.get(), 3, "positive admission keeps its extra fresh seal");
        drop(hook);

        let dying = Rc::new(RefCell::new(Owned(vec![spawn()])));
        let dying_pid = dying.borrow().0[0].id();
        let process = scope(dying_pid, &classes, deadline);
        let kill = Rc::clone(&dying);
        descriptor_capture_hook(Some(Box::new(move |stage| {
            if matches!(stage, DescriptorCaptureStage::TaskValidated(tid) if tid == dying_pid) {
                let mut owner = kill.borrow_mut();
                let child = &mut owner.0[0];
                child.kill().unwrap(); child.wait().unwrap();
            }
        })));
        let hook = Hook;
        assert!(process.memory_class(0, deadline).is_err(),
            "departure after the opening seal cannot acquire sharing authority");
        assert_eq!(classes.classes.borrow().len(), DISTINCT + 1);
        drop(hook);
        classes.recheck(deadline).unwrap();
    }
}

#[cfg(test)]
mod nonpath_descriptor_pair_tests {
    use super::*;
    use std::io::{BufRead, Write};
    use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
    use std::time::Duration;

    #[derive(Clone, Copy)]
    enum Case { Pipe, FinalClassBudget, Candidate, Vanished, Memfd, NewCandidate, EndlessNumbers }

    struct Worker {
        child: Child, input: Option<ChildStdin>, output: io::BufReader<ChildStdout>,
    }
    impl Worker {
        fn ack(&mut self) -> u32 {
            loop {
                let mut line = String::new();
                assert_ne!(self.output.read_line(&mut line).unwrap(), 0, "owned helper exited");
                if let Some((_, number)) = line.split_once("MISSING-FD-ACK ") {
                    return number.trim().parse().unwrap();
                }
            }
        }
        fn command(&mut self, command: &str) {
            writeln!(self.input.as_mut().unwrap(), "{command}").unwrap();
            self.input.as_mut().unwrap().flush().unwrap();
            self.ack();
        }
    }
    impl Drop for Worker {
        fn drop(&mut self) { self.input.take(); let _ = self.child.wait(); }
    }
    struct Root(std::path::PathBuf);
    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0.join("outside"));
            let _ = fs::remove_file(self.0.join("candidate"));
            let _ = fs::remove_file(self.0.join("candidate-fifo"));
            let _ = fs::remove_file(self.0.join("candidate-socket"));
            let _ = fs::remove_dir(&self.0);
        }
    }
    struct Hook;
    impl Drop for Hook {
        fn drop(&mut self) {
            descriptor_capture_hook(None);
            DESCRIPTOR_METADATA_FAILURE.with(|failure| failure.set(false));
        }
    }

    fn run(case: Case) {
        let root = Root(std::env::temp_dir().join(format!("holder-nonpath-pair-{}-{}",
            std::process::id(), linux::boot_time_ns().unwrap())));
        fs::create_dir(&root.0).unwrap();
        fs::write(root.0.join("outside"), b"outside").unwrap();
        fs::write(root.0.join("candidate"), b"candidate").unwrap();
        let candidate = objects::identity(&File::open(root.0.join("candidate")).unwrap()).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "tests::actual_missing_descriptor_worker", "--nocapture", "--test-threads=1"])
            .env("HOLDER_MISSING_FD_ROOT", &root.0).stdin(Stdio::piped()).stdout(Stdio::piped())
            .spawn().unwrap();
        let input = child.stdin.take();
        let output = io::BufReader::new(child.stdout.take().unwrap());
        let worker = Rc::new(RefCell::new(Worker { child, input, output }));
        let slot = worker.borrow_mut().ack();
        worker.borrow_mut().command("open-pipe");
        let pid = worker.borrow().child.id();
        let deadline = Instant::now() + Duration::from_secs(20);
        let process = ProcessScope::discover(pid, deadline).unwrap();
        let _phase = process.resource_phase(deadline).unwrap();
        let charged = Cell::new(0usize);
        let positive = Cell::new(false);
        let mut negative = |_: &TaskScope, held: &Held, _: ResourceKind, fresh: bool| {
            if fresh { charged.set(charged.get() + 1); }
            if held.identity == candidate {
                positive.set(true);
                return Err(io::Error::other("owned candidate pin veto"));
            }
            Ok(())
        };
        let mut resources = Vec::new();
        for index in 0..process.tasks.len() {
            if let Some(references) = process.collect_resources(index, deadline, Some(&mut negative)).unwrap() {
                resources.push((index, references));
            }
        }
        let (index, references) = resources.iter().find(|(index, _)| process.tasks[*index].identity.pid == pid).unwrap();
        assert!(process.tasks.len() >= 2, "the real helper has a shared-table test worker");
        assert_eq!(process.descriptor_class_count(), 1, "requires actual KCMP_FILES authority");
        let original_pins = references.descriptor_pin_count();
        let original_charge = charged.get();
        let fixture = Rc::clone(&worker);
        let seal_count = Rc::new(Cell::new(0));
        let observed_seals = Rc::clone(&seal_count);
        descriptor_capture_hook(Some(Box::new(move |stage| {
            match stage {
                DescriptorCaptureStage::BeforeSeal(target) if target == pid => {
                    observed_seals.set(observed_seals.get() + 1);
                    if !matches!(case, Case::FinalClassBudget)
                        || observed_seals.get() <= FD_SNAPSHOT_PASSES
                        || observed_seals.get() == FD_SNAPSHOT_PASSES + 2 {
                        fixture.borrow_mut().command(if matches!(case, Case::Memfd) { "open-memfd" } else { "open-pipe" });
                    }
                }
                DescriptorCaptureStage::NonpathBeforePin(target, number) if target == pid && number == slot => {
                    match case {
                        Case::Candidate => {
                            fixture.borrow_mut().command("close");
                            fixture.borrow_mut().command("open-candidate");
                        }
                        Case::Vanished => fixture.borrow_mut().command("close"),
                        _ => (),
                    }
                }
                DescriptorCaptureStage::NonpathComplete(target) if target == pid => match case {
                    Case::NewCandidate => fixture.borrow_mut().command("duplicate"),
                    Case::EndlessNumbers => fixture.borrow_mut().command("grow-pipe"),
                    _ => (),
                },
                _ => (),
            }
        })));
        let hook = Hook;
        let mut proof: Option<&mut NativeNegativeProof<'_>> = Some(&mut negative);
        let budget = Cell::new(0);
        match case {
            Case::Pipe => {
                check_descriptors(&references.table, &process.tasks[*index], deadline, &mut proof, &budget).unwrap();
                assert_eq!(budget.get(), 1);
                assert!(references.descriptor_pin_count() > original_pins, "keep every fresh physical table");
                assert!(charged.get() > original_charge, "new pins consume the cumulative budget");
                process.finish_resource_phase(resources.iter().map(|(index, references)| (*index, references)),
                    deadline, Some(&mut **proof.as_mut().unwrap())).unwrap();
            }
            Case::FinalClassBudget => {
                for _ in 0..FD_SNAPSHOT_PASSES {
                    check_descriptors(&references.table, &process.tasks[*index], deadline,
                        &mut proof, &process.fd_repair_passes).unwrap();
                }
                assert_eq!(process.fd_repair_passes.get(), FD_SNAPSHOT_PASSES,
                    "consume real retained native-negative pipe repairs, never inject budget state");
                process.finish_resource_phase(resources.iter().map(|(index, references)| (*index, references)),
                    deadline, Some(&mut **proof.as_mut().unwrap())).unwrap();
                assert!(seal_count.get() >= FD_SNAPSHOT_PASSES + 2,
                    "drive the final physical class seal after real pair-budget exhaustion");
                assert_eq!(process.closing_pass_counts(), [1, 1, 0, 0, 0],
                    "the exhausted final pair enters exactly one existing successful process witness");
                assert_eq!(process.descriptor_budget_counts().1, FD_SNAPSHOT_PASSES,
                    "the process witness cannot refund the phase's exhausted pair allowance");
                assert_eq!(process.descriptor_budget_counts().4, PROCESS_CLOSING_PASSES);
                assert_eq!(budget.get(), 0, "no independent test allowance was used");
            }
            Case::Candidate => {
                assert!(check_descriptors(&references.table, &process.tasks[*index], deadline, &mut proof, &budget).is_err());
                assert!(positive.get(), "the fresh filesystem candidate must reach native proof");
                drop(hook);
                worker.borrow_mut().command("close");
                worker.borrow_mut().command("open-pipe");
                assert!(references.table.prove(&process.tasks[*index], references, &mut proof, false).is_err(),
                    "a previously observed candidate stays positive after replacement");
                return;
            }
            Case::Vanished => {
                let error = check_descriptors(&references.table, &process.tasks[*index], deadline, &mut proof, &budget).unwrap_err();
                assert!(error.to_string().contains("vanished unobserved"));
                assert!(references.table.missing.get());
            }
            Case::NewCandidate => {
                let error = check_descriptors(&references.table, &process.tasks[*index], deadline, &mut proof, &budget).unwrap_err();
                assert!(error.to_string().contains("subset pair"));
                drop(hook);
                let (pins, missing) = capture_descriptors(&process.tasks[*index], deadline).unwrap();
                assert!(!missing);
                let snapshot = DescriptorSnapshot::new(pins);
                references.table.repairs.borrow_mut().push(Rc::clone(&snapshot));
                assert!(snapshot.prove_witness(&process.tasks[*index], &mut proof).is_err());
                assert!(positive.get(), "the new number's actual candidate pin must veto");
                return;
            }
            Case::Memfd | Case::EndlessNumbers => {
                for _ in 0..FD_SNAPSHOT_PASSES {
                    assert!(check_descriptors(&references.table, &process.tasks[*index], deadline, &mut proof, &budget).is_err());
                }
                assert_eq!(budget.get(), FD_SNAPSHOT_PASSES);
                let pins = references.descriptor_pin_count();
                assert!(check_descriptors(&references.table, &process.tasks[*index], deadline, &mut proof, &budget).is_err());
                assert_eq!(references.descriptor_pin_count(), pins, "exhausted budget cannot capture again");
                assert!(Instant::now() < deadline, "termination is bounded, not a retry storm");
            }
        }
        drop(hook);
    }

    #[test]
    fn actual_candidate_filesystem_fifo_socket_and_namespace_are_not_nonpath() {
        use std::os::unix::net::UnixListener;
        use std::ffi::CString;
        unsafe extern "C" { fn mkfifo(path: *const std::ffi::c_char, mode: u32) -> i32; }
        let root = std::env::temp_dir().join(format!("holder-path-object-{}-{}",
            std::process::id(), linux::boot_time_ns().unwrap()));
        fs::create_dir(&root).unwrap();
        struct Owned(std::path::PathBuf);
        impl Drop for Owned {
            fn drop(&mut self) {
                let _ = fs::remove_file(self.0.join("fifo"));
                let _ = fs::remove_file(self.0.join("socket"));
                let _ = fs::remove_dir(&self.0);
            }
        }
        let root = Owned(root);
        let fifo = root.0.join("fifo");
        let name = CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: create only this fixture's private, previously absent inode.
        assert_eq!(unsafe { mkfifo(name.as_ptr(), 0o600) }, 0);
        let socket = root.0.join("socket");
        let _listener = UnixListener::bind(&socket).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        for path in [&fifo, &socket, &root.0] {
            let held = Held::pin(path, deadline).unwrap();
            qualify_object(&held).unwrap();
            assert!(!nonpath_descriptor(&held).unwrap(), "filesystem mode alone cannot waive a slot");
        }
        let namespace = Held::pin("/proc/self/ns/mnt", deadline).unwrap();
        qualify_object(&namespace).unwrap();
        assert_eq!(linux::filesystem_type(&namespace.file).unwrap(), 0x6e736673);
        assert!(!nonpath_descriptor(&namespace).unwrap(), "namespace custody stays strict");
    }

    #[test]
    #[ignore = "requires root native pidfd/KCMP task visibility"]
    fn actual_final_class_pair_exhaustion_uses_existing_closing_witness() { run(Case::FinalClassBudget); }
    #[test]
    #[ignore = "requires root native pidfd/KCMP task visibility"]
    fn actual_pipe_churn_closes_with_retained_charged_shared_table() { run(Case::Pipe); }
    #[test]
    #[ignore = "requires root native pidfd/KCMP task visibility"]
    fn actual_pipe_slot_candidate_reuse_stays_positive() { run(Case::Candidate); }
    #[test]
    #[ignore = "requires root native pidfd/KCMP task visibility"]
    fn actual_nonpath_listed_but_vanished_slot_holds() { run(Case::Vanished); }
    #[test]
    #[ignore = "requires root native pidfd/KCMP task visibility"]
    fn actual_memfd_churn_does_not_get_nonpath_waiver() { run(Case::Memfd); }
    #[test]
    #[ignore = "requires root native pidfd/KCMP task visibility"]
    fn actual_new_candidate_number_requires_another_pass_and_vetoes() { run(Case::NewCandidate); }
    #[test]
    #[ignore = "requires root native pidfd/KCMP task visibility"]
    fn actual_endless_nonpath_numbers_hold_at_original_budget() { run(Case::EndlessNumbers); }

    #[test]
    fn observed_close_label_policy_is_closed_and_bounded() {
        use std::os::unix::ffi::OsStrExt;
        for label in ["socket:[1]", "socket:[18446744073709551615]", "pipe:[42]",
            "anon_inode:[eventfd]", "anon_inode:[timerfd]", "anon_inode:[signalfd]",
            "anon_inode:[eventpoll]"] {
            assert!(observed_closed_kind(Path::new(label)).is_some(), "{label}");
        }
        for label in ["socket:[]", "socket:[-1]", "socket:[+1]", "socket:[1]x",
            "socket:[1] (deleted)", "socket:[18446744073709551616]",
            "pipe:[1/2]", "pipe:[１２]", "anon_inode:[pidfd]", "anon_inode:pidfd",
            "anon_inode:bpf-map", "anon_inode:bpf-prog", "anon_inode:bpf-link",
            "anon_inode:btf", "anon_inode:bpf-stats", "anon_inode:[perf_event]",
            "anon_inode:inotify", "anon_inode:[userfaultfd]", "anon_inode:[io_uring]",
            "anon_inode:[fanotify]", "mnt:[42]", "/memfd:test (deleted)",
            "/candidate/socket:[1]", "/candidate/pipe:[1]", "anon_inode:dmabuf",
            "anon_inode:[eventfd]suffix", "anon_inode:[unknown]", ""] {
            assert_eq!(observed_closed_kind(Path::new(label)), None, "{label}");
        }
        assert_eq!(observed_closed_kind(Path::new(std::ffi::OsStr::from_bytes(
            b"socket:[1]\xff"))), None);
        assert_eq!(observed_closed_kind(Path::new(&format!("socket:[{}]", "1".repeat(128)))), None);
    }

    #[derive(Clone, Copy)]
    enum ClosedCase {
        Accept(&'static str), Exclude(&'static str), Candidate, EscapedCandidate,
        MetadataFailure, ChargeLimit, Endless,
        MissingReadlinkBenign, MissingReadlinkCandidate, MissingReadlinkClosed,
    }
    struct ClosedProof {
        candidate: Identity,
        charged: usize,
        limit: usize,
        positive: bool,
        deadline: Instant,
    }
    impl ClosedProof {
        fn reserve(&mut self, additional: usize) -> io::Result<()> {
            let next = self.charged.checked_add(additional)
                .filter(|next| *next <= self.limit)
                .ok_or_else(|| io::Error::other("owned cumulative object capacity"))?;
            self.charged = next;
            Ok(())
        }
    }
    impl NativeProof for ClosedProof {
        fn object(&mut self, _: &TaskScope, held: &Held, _: ResourceKind, fresh: bool)
            -> io::Result<()> {
            if fresh { self.reserve(1)?; }
            if held.identity == self.candidate {
                self.positive = true;
                return Err(io::Error::other("owned candidate pin veto"));
            }
            Ok(())
        }
        fn descriptor_witness(&mut self, task: &TaskScope,
            snapshot: &Rc<DescriptorSnapshot>, fresh: bool) -> io::Result<()> {
            // Same whole-table reservation-before-classification contract as
            // production, including closed observations and unqualified pins.
            if fresh { self.reserve(snapshot.object_count())?; }
            snapshot.qualify(self.deadline)?;
            for (_, held) in snapshot.iter() { self.object(task, held, ResourceKind::Fd, false)?; }
            Ok(())
        }
    }

    fn observed_run(case: ClosedCase) {
        let root = Root(std::env::temp_dir().join(format!("holder-observed-close-{}-{}",
            std::process::id(), linux::boot_time_ns().unwrap())));
        fs::create_dir(&root.0).unwrap();
        fs::write(root.0.join("outside"), b"outside").unwrap();
        fs::write(root.0.join("candidate"), b"candidate").unwrap();
        let candidate = objects::identity(&File::open(root.0.join("candidate")).unwrap()).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "tests::actual_missing_descriptor_worker",
                "--nocapture", "--test-threads=1"])
            .env("HOLDER_MISSING_FD_ROOT", &root.0).stdin(Stdio::piped()).stdout(Stdio::piped())
            .spawn().unwrap();
        let input = child.stdin.take();
        let output = io::BufReader::new(child.stdout.take().unwrap());
        let worker = Rc::new(RefCell::new(Worker { child, input, output }));
        let slot = worker.borrow_mut().ack();
        worker.borrow_mut().command("open-pipe");
        let pid = worker.borrow().child.id();
        let deadline = Instant::now() + Duration::from_secs(20);
        let process = ProcessScope::discover(pid, deadline).unwrap();
        let _phase = process.resource_phase(deadline).unwrap();
        let mut proof = ClosedProof { candidate, charged: 0, limit: OBJECT_LIMIT,
            positive: false, deadline };
        let mut resources = Vec::new();
        for index in 0..process.tasks.len() {
            if let Some(references) = process.collect_resources(index, deadline, Some(&mut proof)).unwrap() {
                // Match the production collector's initial physical-table
                // reservation; sharing claims it once, before later witnesses.
                proof.reserve(references.uncharged_descriptor_pin_count()).unwrap();
                resources.push((index, references));
            }
        }
        let (index, references) = resources.iter()
            .find(|(index, _)| process.tasks[*index].identity.pid == pid).unwrap();
        assert!(process.tasks.len() >= 2);
        assert_eq!(process.descriptor_class_count(), 1, "real KCMP_FILES shared table");
        let initial_charge = proof.charged;
        let initial_pins = references.table.latest().len();
        if matches!(case, ClosedCase::ChargeLimit) {
            // Fresh pins alone fit; its one closed observation must overflow.
            proof.limit = initial_charge + initial_pins - 1;
        }
        let fixture = Rc::clone(&worker);
        descriptor_capture_hook(Some(Box::new(move |stage| {
            match stage {
                DescriptorCaptureStage::BeforeSeal(target) if target == pid =>
                    fixture.borrow_mut().command("open-pipe"),
                DescriptorCaptureStage::NonpathBeforePin(target, number)
                    if target == pid && number == slot => {
                    if let ClosedCase::Accept(command) | ClosedCase::Exclude(command) = case {
                        if command == "open-candidate" { fixture.borrow_mut().command("close"); }
                        fixture.borrow_mut().command(command);
                    }
                    if matches!(case, ClosedCase::MissingReadlinkBenign
                        | ClosedCase::MissingReadlinkCandidate | ClosedCase::MissingReadlinkClosed) {
                        fixture.borrow_mut().command("close");
                    }
                }
                DescriptorCaptureStage::NonpathAfterReadlink(target, number)
                    if target == pid && number == slot => {
                    if matches!(case, ClosedCase::MissingReadlinkBenign
                        | ClosedCase::MissingReadlinkCandidate | ClosedCase::MissingReadlinkClosed) {
                        assert_eq!(fs::read_link(format!("/proc/{pid}/fd/{slot}")).unwrap_err().kind(),
                            io::ErrorKind::NotFound, "real slot absent across the actual readlink");
                        match case {
                            ClosedCase::MissingReadlinkBenign => fixture.borrow_mut().command("open-pipe"),
                            ClosedCase::MissingReadlinkCandidate => fixture.borrow_mut().command("open-candidate"),
                            ClosedCase::MissingReadlinkClosed => (),
                            _ => unreachable!(),
                        }
                    } else if matches!(case, ClosedCase::Candidate | ClosedCase::EscapedCandidate
                        | ClosedCase::MetadataFailure) {
                        fixture.borrow_mut().command("close");
                        fixture.borrow_mut().command("open-candidate");
                        if matches!(case, ClosedCase::EscapedCandidate) {
                            fixture.borrow_mut().command("duplicate-slot");
                            fixture.borrow_mut().command("close");
                        }
                    } else { fixture.borrow_mut().command("close"); }
                }
                DescriptorCaptureStage::NonpathAfterOpen(target, number)
                    if target == pid && number == slot && matches!(case, ClosedCase::MetadataFailure) =>
                    DESCRIPTOR_METADATA_FAILURE.with(|failure| failure.set(true)),
                _ => (),
            }
        })));
        let hook = Hook;
        let budget = Cell::new(0);
        let mut native: Option<&mut NativeNegativeProof<'_>> = Some(&mut proof);
        if matches!(case, ClosedCase::Endless) {
            for _ in 0..FD_SNAPSHOT_PASSES {
                check_descriptors(&references.table, &process.tasks[*index],
                    deadline, &mut native, &budget).unwrap();
            }
            let retained = references.table.repairs.borrow().len();
            let error = check_descriptors(&references.table, &process.tasks[*index],
                deadline, &mut native, &budget).unwrap_err();
            assert!(matches!(descriptor_instability(&error), Some(DescriptorInstability::StablePair)));
            assert_eq!(budget.get(), FD_SNAPSHOT_PASSES);
            assert_eq!(references.table.repairs.borrow().len(), retained);
            drop(native);
            assert!(proof.charged > initial_charge);
            assert!(Instant::now() < deadline);
            return;
        }
        let result = check_descriptors(&references.table, &process.tasks[*index],
            deadline, &mut native, &budget);
        drop(native);
        assert_eq!(budget.get(), 1);
        match case {
            ClosedCase::Accept(_) => {
                result.unwrap();
                let snapshot = references.table.latest();
                assert_eq!(snapshot.closed.len(), 1);
                let observed = &snapshot.closed[0];
                assert_eq!((observed.number, observed.task, observed.start),
                    (slot, pid, process.tasks[*index].identity.start));
                assert!(matches!(observed.kind, ObservedClosedKind::Socket | ObservedClosedKind::Pipe
                    | ObservedClosedKind::EventFd | ObservedClosedKind::TimerFd
                    | ObservedClosedKind::SignalFd | ObservedClosedKind::Epoll));
                assert_eq!(proof.charged, initial_charge + snapshot.object_count());
                assert!(snapshot.binary_search_by_key(&slot, |(number, _)| *number).is_err());
                let mut receipt = Vec::new();
                let mut seen = BTreeSet::new();
                let mut remaining = 64;
                let total = resources.iter().map(|(_, references)|
                    references.write_closed_descriptor_receipt(&mut seen, &mut receipt,
                        &mut remaining, deadline).unwrap()).sum::<usize>();
                assert_eq!(total, 1, "physical observation counted once across native shared members");
                assert_eq!(remaining, 63);
                assert!(std::str::from_utf8(&receipt).unwrap().contains(&format!(
                    "task={pid} start={} fd={slot} kind={:?}", observed.start, observed.kind)));
                let mut repeated = Vec::new();
                let mut seen_again = BTreeSet::new();
                let mut room = 64;
                let repeated_count = resources.iter().map(|(_, references)|
                    references.write_closed_descriptor_receipt(&mut seen_again, &mut repeated,
                        &mut room, deadline).unwrap()).sum::<usize>();
                assert_eq!(repeated_count, total);
                assert_eq!(repeated, receipt, "unchanged retained graph has deterministic digest input");
                let mut omitted = Vec::new();
                let mut seen_omitted = BTreeSet::new();
                let mut no_room = 0;
                let omitted_count = resources.iter().map(|(_, references)|
                    references.write_closed_descriptor_receipt(&mut seen_omitted, &mut omitted,
                        &mut no_room, deadline).unwrap()).sum::<usize>();
                assert_eq!(omitted_count, total, "detail cap never truncates the full count");
                assert!(omitted.is_empty());
                drop(hook);
                process.finish_resource_phase(resources.iter().map(|(index, references)| (*index, references)),
                    deadline, Some(&mut proof)).unwrap();
            }
            ClosedCase::MissingReadlinkBenign => {
                result.unwrap();
                let snapshot = references.table.latest();
                assert!(snapshot.closed.is_empty() && snapshot.unqualified.is_empty());
                assert!(!references.table.missing.get());
                let current = snapshot.binary_search_by_key(&slot, |(number, _)| *number).unwrap();
                assert!(nonpath_descriptor(&snapshot[current].1).unwrap());
                assert!(!proof.positive);
                assert_eq!(proof.charged, initial_charge + snapshot.object_count());
                drop(hook);
                process.finish_resource_phase(resources.iter().map(|(index, references)| (*index, references)),
                    deadline, Some(&mut proof)).unwrap();
            }
            ClosedCase::Candidate | ClosedCase::MissingReadlinkCandidate => {
                assert!(result.is_err());
                assert!(proof.positive, "successful native candidate pin wins over old pipe label");
                drop(hook);
                worker.borrow_mut().command("close");
                assert!(references.table.prove(&process.tasks[*index], references,
                    &mut Some(&mut proof), false).is_err(), "retained positive stays sticky");
            }
            ClosedCase::EscapedCandidate => {
                let error = result.unwrap_err();
                assert_eq!(error.to_string(), "descriptor subset pair did not close");
                assert!(references.table.latest().closed.iter().any(|observed| observed.number == slot));
                drop(hook);
                assert!(process.finish_resource_phase(resources.iter().map(|(index, references)| (*index, references)),
                    deadline, Some(&mut proof)).is_err());
                assert!(proof.positive, "next full witness finds escaped candidate FD");
            }
            ClosedCase::MetadataFailure => {
                assert_eq!(result.unwrap_err().to_string(), "unqualified retained descriptor pin");
                let snapshot = references.table.latest();
                assert!(snapshot.closed.is_empty());
                assert_eq!(snapshot.unqualified.len(), 1);
                assert_eq!(objects::identity(&snapshot.unqualified[0]).unwrap(), candidate);
                assert_eq!(proof.charged, initial_charge + snapshot.object_count());
            }
            ClosedCase::ChargeLimit => {
                assert_eq!(result.unwrap_err().to_string(), "owned cumulative object capacity");
                assert_eq!(proof.charged, initial_charge, "failed reservation cannot erase old work");
                assert_eq!(references.table.latest().closed.len(), 1, "failed observation stays retained");
            }
            ClosedCase::Exclude(_) | ClosedCase::MissingReadlinkClosed => {
                let message = result.unwrap_err().to_string();
                assert!(message.contains("vanished unobserved"));
                assert!(message.contains(&format!("task={pid}")));
                assert!(message.contains(&format!("slot={slot}")));
                assert!(message.contains("pin_errno=Some(2)") && message.contains("pin_kind=NotFound"));
                if matches!(case, ClosedCase::MissingReadlinkClosed) {
                    assert!(message.contains("readlink_ok=false"));
                    assert!(message.contains("readlink_errno=Some(2)") && message.contains("readlink_kind=Some(NotFound)"));
                } else { assert!(message.contains("readlink_ok=true")); }
                assert!(references.table.missing.get());
                assert!(references.table.latest().closed.is_empty());
            }
            ClosedCase::Endless => unreachable!(),
        }
    }

    macro_rules! observed_controls {
        ($($name:ident => $case:expr),+ $(,)?) => {$(
            #[test]
            #[ignore = "requires root native pidfd/KCMP task visibility"]
            fn $name() { observed_run($case); }
        )+};
    }
    observed_controls! {
        actual_observed_socket_close_is_retained_and_charged => ClosedCase::Accept("open-socket"),
        actual_observed_pipe_close_is_retained_and_charged => ClosedCase::Accept("open-pipe"),
        actual_observed_eventfd_close_is_retained_and_charged => ClosedCase::Accept("open-eventfd"),
        actual_observed_timerfd_close_is_retained_and_charged => ClosedCase::Accept("open-timerfd"),
        actual_observed_signalfd_close_is_retained_and_charged => ClosedCase::Accept("open-signalfd"),
        actual_observed_epoll_close_is_retained_and_charged => ClosedCase::Accept("open-epoll"),
        actual_observed_pipe_label_cannot_waive_candidate_reuse => ClosedCase::Candidate,
        actual_failed_readlink_then_native_pipe_pin_passes => ClosedCase::MissingReadlinkBenign,
        actual_failed_readlink_then_native_candidate_pin_holds => ClosedCase::MissingReadlinkCandidate,
        actual_failed_readlink_and_native_open_stay_unknown => ClosedCase::MissingReadlinkClosed,
        actual_observed_close_escape_to_new_fd_holds => ClosedCase::EscapedCandidate,
        actual_opened_candidate_metadata_fault_is_retained_and_holds => ClosedCase::MetadataFailure,
        actual_closed_observation_consumes_cumulative_capacity => ClosedCase::ChargeLimit,
        actual_endless_observed_close_churn_keeps_pair_budget => ClosedCase::Endless,
        actual_observed_memfd_close_stays_unknown => ClosedCase::Exclude("open-memfd"),
        actual_observed_pidfd_close_stays_unknown => ClosedCase::Exclude("open-pidfd"),
        actual_observed_namespace_close_stays_unknown => ClosedCase::Exclude("open-namespace"),
        actual_observed_inotify_close_stays_unknown => ClosedCase::Exclude("open-inotify"),
        actual_observed_perf_close_stays_unknown => ClosedCase::Exclude("open-perf"),
        actual_observed_bpf_close_stays_unknown => ClosedCase::Exclude("open-bpf"),
        actual_observed_regular_path_close_stays_unknown => ClosedCase::Exclude("open-candidate"),
        actual_observed_filesystem_fifo_close_stays_unknown => ClosedCase::Exclude("open-fifo"),
        actual_observed_filesystem_socket_close_stays_unknown => ClosedCase::Exclude("open-path-socket"),
    }
}

#[cfg(test)]
mod membership_charge_tests {
    use super::*;
    use std::io::{BufRead, Write};
    use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Case {
        KcmpFailure, MixedBatch, RepresentativeDeparture, PostClassificationHolder,
        ZeroAdded, NoProvenRepresentative, DifferentGroup, PolicyInputs,
    }

    struct Fixture { child: Child, input: Option<ChildStdin>, output: std::io::BufReader<ChildStdout> }
    impl Fixture {
        fn new(mode: &str, candidate: &Path) -> Self {
            let executable = std::env::var_os("HOLDER_MEMORY_FIXTURE")
                .or_else(|| option_env!("HOLDER_MEMORY_FIXTURE").map(std::ffi::OsString::from))
                .expect("provide the packaged native memory fixture");
            let mut child = Command::new(executable).arg(mode).arg(candidate)
                .current_dir("/").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            let input = child.stdin.take();
            let output = std::io::BufReader::new(child.stdout.take().unwrap());
            let mut fixture = Self { child, input, output };
            fixture.expect("EXECUTED\n");
            fixture
        }
        fn expect(&mut self, expected: &str) {
            let mut line = String::new();
            self.output.read_line(&mut line).unwrap();
            assert_eq!(line, expected);
        }
        fn command(&mut self, command: u8, expected: &str) {
            self.input.as_mut().unwrap().write_all(&[command]).unwrap();
            self.expect(expected);
        }
        fn depart(&mut self, tid: u32, deadline: Instant) {
            let pin = linux::pin_task(tid).expect("owned native thread pidfd before departure");
            self.command(b'd', "DEPARTED\n");
            // pthread_join's acknowledgement alone is not our native pidfd
            // readiness barrier. Order the fixture, never the census proof.
            while !linux::pidfd_terminated(&pin).unwrap() {
                assert!(Instant::now() < deadline, "owned native departure barrier deadline");
                std::thread::yield_now();
            }
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) { self.input.take(); let _ = self.child.wait(); }
    }
    struct Directory(std::path::PathBuf);
    impl Drop for Directory {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            descriptor_capture_hook(None);
            membership_comparison_failure(false);
        }
    }

    /// Owned native library controls, not a host-completeness claim. The server
    /// controls separately exercise the actual cumulative task/object accounting.
    fn native_case(case: Case) {
        let path = std::env::temp_dir().join(format!("holder-membership-{}-{case:?}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        let directory = Directory(path);
        let candidate = directory.0.join("candidate");
        std::fs::create_dir(&candidate).unwrap();
        let target = File::open(&candidate).unwrap();
        let identity = objects::identity(&target).unwrap();
        let mode = if case == Case::PostClassificationHolder { "late-post-holder-threads" } else { "late-threads" };
        let fixture = Rc::new(RefCell::new(Fixture::new(mode, &candidate)));
        let pid = fixture.borrow().child.id();
        let deadline = Instant::now() + std::time::Duration::from_secs(15);
        let mut scope = ProcessScope::discover(pid, deadline).unwrap();
        assert_eq!(scope.tasks.len(), 1);
        let mut retained = vec![scope.collect_resources(0, deadline, None).unwrap()];
        assert!(retained[0].as_ref().unwrap().descriptors.iter().all(|(_, pin)| pin.identity != identity));
        let _reset = Reset;

        if case == Case::DifferentGroup {
            let other = Fixture::new("late-threads", &candidate);
            let other_scope = ProcessScope::discover(other.child.id(), deadline).unwrap();
            assert!(!linux::same_memory_space(pid, other.child.id()).unwrap(),
                "the separate actual exec has a different mm");
            assert!(other_scope.tasks[0].shared_membership_context(&scope.tasks[0], deadline).is_err());
            assert_eq!(scope.membership_round_counts(), (0, 0));
            return;
        }
        if case == Case::PolicyInputs {
            // Real native baseline; only classifier inputs below are injected.
            // Do not claim a kernel credential, namespace or pidfd failure.
            let mut task = TaskScope::capture(pid, pid, &scope.scope, deadline).unwrap();
            assert!(task.shared_membership_context(&scope.tasks[0], deadline).is_ok());
            let pin = task.task_pin.take();
            assert!(pin.is_some());
            assert!(task.shared_membership_context(&scope.tasks[0], deadline).is_err());
            task.task_pin = pin;
            task.uids[0] ^= 1;
            assert!(task.shared_membership_context(&scope.tasks[0], deadline).is_err());
            task.uids[0] ^= 1;
            let namespace = task.namespaces.pop().unwrap();
            assert!(task.shared_membership_context(&scope.tasks[0], deadline).is_err());
            task.namespaces.push(namespace);
            task.tgid = pid + 1;
            assert!(task.shared_membership_context(&scope.tasks[0], deadline).is_err());
            return;
        }

        let representative = if case == Case::RepresentativeDeparture {
            fixture.borrow_mut().command(b'b', "THREAD\n");
            assert_eq!(scope.reconcile_tasks(std::iter::once(0), deadline).unwrap(), 1);
            retained.push(scope.collect_resources(1, deadline, None).unwrap());
            assert!(retained[1].is_some());
            1
        } else { 0 };
        let before = scope.tasks.len();
        if case != Case::ZeroAdded { fixture.borrow_mut().command(b'b', "THREAD\n"); }
        if case == Case::MixedBatch { fixture.borrow_mut().command(b'f', "THREAD\n"); }
        if case == Case::KcmpFailure {
            let tid = numbers(format!("{}/task", scope_path(&scope.scope)), deadline).unwrap()
                .into_iter().find(|tid| !scope.task_indices.contains_key(tid)).unwrap();
            assert!(linux::same_files(tid, pid).unwrap());
            assert!(linux::same_filesystem_context(tid, pid).unwrap());
            assert!(linux::same_memory_space(tid, pid).unwrap());
            // Explicit classifier-boundary negative after real native success.
            membership_comparison_failure(true);
        }
        let fired = Rc::new(Cell::new(false));
        if matches!(case, Case::RepresentativeDeparture | Case::PostClassificationHolder) {
            let worker = Rc::clone(&fixture);
            let witness = Rc::clone(&fired);
            let earlier_tid = scope.tasks[representative].identity.pid;
            descriptor_capture_hook(Some(Box::new(move |stage| {
                let trigger = match stage {
                    DescriptorCaptureStage::MembershipComparison(earlier)
                        if case == Case::RepresentativeDeparture => earlier == earlier_tid,
                    DescriptorCaptureStage::MembershipClassified(shared)
                        if case == Case::PostClassificationHolder => shared,
                    _ => false,
                };
                if trigger && !witness.replace(true) {
                    if case == Case::RepresentativeDeparture {
                        worker.borrow_mut().depart(earlier_tid, deadline);
                    } else {
                        worker.borrow_mut().command(b'h', "HELD\n");
                    }
                }
            })));
        }
        let eligible = std::iter::once(representative)
            .take(usize::from(case != Case::NoProvenRepresentative));
        let added = scope.reconcile_tasks(eligible, deadline).unwrap();
        assert_eq!(added, if case == Case::ZeroAdded { 0 } else if case == Case::MixedBatch { 2 } else { 1 });
        assert_eq!(scope.tasks.len(), before + added);
        assert_eq!(scope.membership_round_counts(), match case {
            Case::RepresentativeDeparture => (1, 1),
            Case::PostClassificationHolder => (0, 1),
            _ => (1, 0),
        });
        if matches!(case, Case::RepresentativeDeparture | Case::PostClassificationHolder) {
            assert!(fired.get(), "the native scheduling boundary must actually run");
        }
        if case == Case::RepresentativeDeparture {
            assert!(!scope.task_present(representative, deadline).unwrap(),
                "the owned earlier thread really exited before comparison");
        }
        descriptor_capture_hook(None);
        membership_comparison_failure(false);
        for index in retained.len()..scope.tasks.len() {
            let captured = scope.collect_resources(index, deadline, None).unwrap().unwrap();
            assert!(captured.root.is_some() && captured.cwd.is_some() && captured.exe.is_some());
            assert!(!captured.mappings.is_empty());
            if case == Case::PostClassificationHolder {
                assert!(captured.descriptors.iter().any(|(_, pin)| pin.identity == identity),
                    "a reference opened AFTER shared classification is independently pinned positive");
            } else {
                assert!(captured.descriptors.iter().all(|(_, pin)| pin.identity != identity));
            }
            scope.recheck_resources(index, &captured, deadline, None).unwrap();
            retained.push(Some(captured));
        }
        assert_eq!(retained.len(), scope.tasks.len(), "no earlier or new proof is discarded");
        scope.recheck(deadline).unwrap();
    }

    #[test]
    #[ignore = "isolated root Linux; real three-KCMP baseline plus explicitly injected classifier failure"]
    fn actual_membership_kcmp_failure_boundary_charges_ordinary_round() { native_case(Case::KcmpFailure); }
    #[test]
    #[ignore = "isolated root Linux; one actual shared and one unshare(CLONE_FILES) task in the same batch"]
    fn actual_membership_mixed_batch_charges_ordinary_round() { native_case(Case::MixedBatch); }
    #[test]
    #[ignore = "isolated root Linux; earlier owned representative joined between native opening seal and KCMP"]
    fn actual_membership_representative_departure_charges_ordinary_round() { native_case(Case::RepresentativeDeparture); }
    #[test]
    #[ignore = "isolated root Linux; real candidate opened after classification must be positively pinned"]
    fn actual_membership_shared_classification_keeps_later_candidate_pin() { native_case(Case::PostClassificationHolder); }
    #[test]
    #[ignore = "isolated root Linux; native unchanged task set is not an exempt round"]
    fn actual_membership_zero_added_charges_ordinary_round() { native_case(Case::ZeroAdded); }
    #[test]
    #[ignore = "isolated root Linux; shared native birth without earlier proven representative"]
    fn actual_membership_no_proven_representative_charges_ordinary_round() { native_case(Case::NoProvenRepresentative); }
    #[test]
    #[ignore = "isolated root Linux; two actual execs with distinct TGID and KCMP_VM"]
    fn actual_membership_separate_group_and_mm_are_not_shared() { native_case(Case::DifferentGroup); }
    #[test]
    #[ignore = "isolated root Linux baseline; missing pin/UID/namespace/TGID classifier inputs explicitly injected"]
    fn actual_membership_policy_input_boundaries_are_conservative() { native_case(Case::PolicyInputs); }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum DepartureRound { Old, Mixed, PostScan, PriorSeal, Transient, Error, OrdinaryLimit, ExemptLimit, ChargedRepresentative }

    fn departure_round_case(case: DepartureRound) {
        let path = std::env::temp_dir().join(format!("holder-departure-round-{}-{case:?}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        let directory = Directory(path);
        let candidate = directory.0.join("candidate");
        std::fs::create_dir(&candidate).unwrap();
        let fixture = Rc::new(RefCell::new(Fixture::new("late-threads", &candidate)));
        let deadline = Instant::now() + std::time::Duration::from_secs(30);
        let pid = fixture.borrow().child.id();
        let mut scope = ProcessScope::discover(pid, deadline).unwrap();
        let mut retained = vec![scope.collect_resources(0, deadline, None).unwrap()];
        fixture.borrow_mut().command(b'b', "THREAD\n");
        scope.reconcile_tasks(std::iter::once(0), deadline).unwrap();
        retained.push(scope.collect_resources(1, deadline, None).unwrap());
        let _reset = Reset;

        if case == DepartureRound::ExemptLimit {
            for _ in 1..SHARED_MEMBERSHIP_PASSES {
                fixture.borrow_mut().command(b'b', "THREAD\n");
                scope.reconcile_tasks(std::iter::once(0), deadline).unwrap();
                retained.push(scope.collect_resources(scope.tasks.len() - 1, deadline, None).unwrap());
            }
            fixture.borrow_mut().command(b'b', "THREAD\n");
            assert!(task_membership_changed(&scope.reconcile_tasks(std::iter::once(0), deadline).unwrap_err()));
            assert_eq!(scope.membership_round_counts(), (0, 16));
            assert!(scope.membership_diagnostics.last().unwrap().exhausted);
            return;
        }
        if case == DepartureRound::OrdinaryLimit {
            for round in 0..=PROCESS_CLOSING_PASSES {
                fixture.borrow_mut().depart(scope.tasks[round + 1].identity.pid, deadline);
                fixture.borrow_mut().command(b'b', "THREAD\n");
                let result = scope.reconcile_tasks(std::iter::once(0), deadline);
                if round == PROCESS_CLOSING_PASSES {
                    assert!(task_membership_changed(&result.unwrap_err()));
                } else {
                    result.unwrap();
                    retained.push(scope.collect_resources(scope.tasks.len() - 1, deadline, None).unwrap());
                }
            }
            assert_eq!(scope.membership_round_counts(), (3, 1));
            assert!(!scope.departure_charged[4], "exhausted ordinary round cannot mark a departure charged");
            return;
        }

        if case != DepartureRound::PostScan {
            fixture.borrow_mut().depart(scope.tasks[1].identity.pid, deadline);
        }
        if matches!(case, DepartureRound::Old | DepartureRound::Transient | DepartureRound::ChargedRepresentative) {
            scope.reconcile_tasks(std::iter::once(0), deadline).unwrap();
            assert!(scope.departure_charged[1]);
            assert_eq!(scope.membership_round_counts(), (1, 1));
        }
        if case == DepartureRound::PriorSeal {
            let prior_seal = scope.recheck(deadline);
            // A closed native thread can already discharge, or its old
            // resource seal can still report absence. Neither charges work.
            if let Err(error) = &prior_seal {
                assert_eq!(error.kind(), io::ErrorKind::NotFound);
            }
            eprintln!("prior_seal_before_departure_charge={prior_seal:?}");
            assert!(scope.task_departed(1, deadline).unwrap());
            assert!(!scope.departure_charged[1], "resource/membership seals cannot charge a departure");
        }
        fixture.borrow_mut().command(b'b', "THREAD\n");
        let fired = Rc::new(Cell::new(false));
        if matches!(case, DepartureRound::PostScan | DepartureRound::Transient | DepartureRound::Error) {
            let worker = Rc::clone(&fixture);
            let observed = Rc::clone(&fired);
            let old_tid = scope.tasks[1].identity.pid;
            descriptor_capture_hook(Some(Box::new(move |stage| {
                let (trigger, departing_tid) = match stage {
                    DescriptorCaptureStage::MembershipBeforeCapture(tid) =>
                        (case == DepartureRound::Transient && tid != pid, tid),
                    DescriptorCaptureStage::MembershipBeforePostScan =>
                        (matches!(case, DepartureRound::PostScan | DepartureRound::Error), old_tid),
                    _ => (false, 0),
                };
                if trigger && !observed.replace(true) {
                    if case == DepartureRound::Error {
                        worker.borrow_mut().child.kill().unwrap();
                        worker.borrow_mut().child.wait().unwrap();
                    } else {
                        worker.borrow_mut().depart(departing_tid, deadline);
                    }
                }
            })));
        }
        let representative = if case == DepartureRound::ChargedRepresentative { 1 } else { 0 };
        let result = scope.reconcile_tasks(std::iter::once(representative), deadline);
        descriptor_capture_hook(None);
        if case == DepartureRound::Error {
            assert!(result.is_err());
            assert!(fired.get());
            assert!(scope.departure_charged[1], "errored ordinary round still charges its witnessed departure");
            assert_eq!(scope.membership_round_counts(), (1, 1));
            assert!(scope.membership_diagnostics.last().unwrap().error.is_some());
            return;
        }
        result.unwrap();
        if case == DepartureRound::Transient {
            assert!(fired.get());
            assert_eq!(scope.membership_round_counts(), (2, 1));
            assert!(matches!(scope.membership_diagnostics.last().unwrap().rejection,
                Some(MembershipRejection::UncapturedDeparture { .. })));
            return;
        }
        if case == DepartureRound::Old {
            assert_eq!(scope.membership_round_counts(), (1, 2));
        } else if case == DepartureRound::ChargedRepresentative {
            assert_eq!(scope.membership_round_counts(), (2, 1));
            assert_eq!(scope.membership_diagnostics.last().unwrap().new_departures, 0);
            assert!(matches!(scope.membership_diagnostics.last().unwrap().rejection,
                Some(MembershipRejection::Comparison { cause: SharingRejection::Seal { .. }, .. })),
                "an earlier-charged dead representative cannot vouch even without a new departure");
        } else {
            assert_eq!(scope.membership_round_counts(), (1, 1));
            assert!(scope.departure_charged[1]);
            if case == DepartureRound::PostScan { assert!(fired.get()); }
            fixture.borrow_mut().command(b'b', "THREAD\n");
            scope.reconcile_tasks(std::iter::once(0), deadline).unwrap();
            assert_eq!(scope.membership_round_counts(), (1, 2),
                "old retained departure cannot poison a later all-shared round");
        }
        for index in retained.len()..scope.tasks.len() {
            retained.push(scope.collect_resources(index, deadline, None).unwrap());
        }
        assert_eq!(retained.len(), scope.tasks.len());
        scope.recheck(deadline).unwrap();
    }

    #[test]
    #[ignore = "isolated root Linux; actual departed thread remains retained across later shared birth"]
    fn actual_membership_old_departure_is_charged_once() { departure_round_case(DepartureRound::Old); }
    #[test]
    #[ignore = "isolated root Linux; actual departure and birth share an ordinary round"]
    fn actual_membership_new_departure_makes_mixed_round_ordinary() { departure_round_case(DepartureRound::Mixed); }
    #[test]
    #[ignore = "isolated root Linux; actual departure scheduled at closing scan boundary"]
    fn actual_membership_postscan_departure_is_charged_once() { departure_round_case(DepartureRound::PostScan); }
    #[test]
    #[ignore = "isolated root Linux; seal-observed departure remains uncharged until admission"]
    fn actual_membership_prior_seal_departure_is_charged_next_round() { departure_round_case(DepartureRound::PriorSeal); }
    #[test]
    #[ignore = "isolated root Linux; listed actual TID disappears before its independent pin"]
    fn actual_membership_uncaptured_departure_is_ordinary() { departure_round_case(DepartureRound::Transient); }
    #[test]
    #[ignore = "isolated root Linux; owned leader exits after a sibling departure was witnessed"]
    fn actual_membership_errored_round_charges_departure() { departure_round_case(DepartureRound::Error); }
    #[test]
    #[ignore = "isolated root Linux; repeated actual exit/spawn consumes unchanged ordinary cap"]
    fn actual_membership_departure_rounds_exhaust_ordinary_three() { departure_round_case(DepartureRound::OrdinaryLimit); }
    #[test]
    #[ignore = "isolated root Linux; actual shared births consume unchanged exempt cap"]
    fn actual_membership_shared_rounds_exhaust_exempt_sixteen() { departure_round_case(DepartureRound::ExemptLimit); }
    #[test]
    #[ignore = "isolated root Linux; only earlier-proven representative is dead and already charged"]
    fn actual_membership_charged_dead_representative_cannot_vouch() { departure_round_case(DepartureRound::ChargedRepresentative); }
}

#[cfg(test)]
mod task_reuse_tests {
    use super::*;
    use std::io::{BufRead, Write};
    use std::process::{Command, Stdio};

    fn native_reuse_case(foreign: bool) {
        assert_eq!(std::env::var("HOLDER_OWNED_TID_NAMESPACE").as_deref(), Ok("1"),
            "invoke only via unshare --user --map-root-user --pid --fork --mount --mount-proc");
        let map = std::fs::read_to_string("/proc/self/uid_map").unwrap();
        let fields: Vec<_> = map.split_whitespace().collect();
        assert_eq!(fields.len(), 3);
        assert_eq!(fields[0], "0");
        assert_eq!(fields[2], "1", "never write the initial PID namespace allocator");
        let init = std::fs::read_to_string("/proc/1/comm").unwrap();
        assert!(!init.trim().is_empty());
        let root = std::env::temp_dir().join(format!("holder-reused-tid-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        struct Directory(std::path::PathBuf);
        impl Drop for Directory { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let root = Directory(root);
        let candidate = root.0.join("candidate");
        std::fs::create_dir(&candidate).unwrap();
        let identity = objects::identity(&File::open(&candidate).unwrap()).unwrap();
        let executable = std::env::var_os("HOLDER_MEMORY_FIXTURE")
            .or_else(|| option_env!("HOLDER_MEMORY_FIXTURE").map(std::ffi::OsString::from)).unwrap();
        let mut child = Command::new(executable).args(["late-threads"]).arg(&candidate)
            .current_dir("/").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = std::io::BufReader::new(child.stdout.take().unwrap());
        struct Owned(std::process::Child);
        impl Drop for Owned { fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); } }
        let mut owned = Owned(child);
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        assert_eq!(line, "EXECUTED\n");
        input.write_all(b"b").unwrap();
        line.clear(); output.read_line(&mut line).unwrap(); assert_eq!(line, "THREAD\n");
        let deadline = Instant::now() + std::time::Duration::from_secs(15);
        let scope = ProcessScope::discover(owned.0.id(), deadline).unwrap();
        let index = scope.tasks.iter().position(|task| task.identity.pid != owned.0.id()).unwrap();
        let old_tid = scope.tasks[index].identity.pid;
        let (before, missing) = capture_descriptors(&scope.tasks[index], deadline).unwrap();
        assert!(!missing && before.iter().all(|(_, held)| held.identity != identity));
        input.write_all(b"d").unwrap();
        line.clear(); output.read_line(&mut line).unwrap(); assert_eq!(line, "DEPARTED\n");
        // pthread_join observes clear_child_tid before do_exit necessarily
        // signals the pidfd. Synchronize on that actual kernel witness.
        while !scope.tasks[index].thread_terminated().unwrap() {
            deadline_check(deadline).expect("joined thread's pidfd did not become ready");
            std::thread::yield_now();
        }
        assert!(scope.tasks[index].thread_terminated().unwrap(), "keep the actual old pidfd ready");
        assert!(scope.task_departed(index, deadline).unwrap(), "genuine departure still discharges");
        // Avoid depending on start-time granularity; proc-directory seals must
        // independently protect same-tick reuse as well.
        input.write_all(if foreign { b"o" } else { b"r" }).unwrap();
        line.clear(); output.read_line(&mut line).unwrap();
        assert_eq!(line, if foreign { "PROCESS\n" } else { "THREAD\n" });
        assert_eq!(numbers(format!("{}/task", scope_path(&scope.scope)), deadline).unwrap().contains(&old_tid), !foreign);
        assert!(scope.tasks[index].thread_terminated().unwrap(), "old pidfd never becomes the replacement's");
        let replacement_group = if foreign { old_tid } else { owned.0.id() };
        let replacement_scope = ProcessScope::discover(replacement_group, deadline).unwrap();
        let new_index = replacement_scope.task_index(old_tid).unwrap();
        let replacement = &replacement_scope.tasks[new_index];
        assert_ne!(objects::identity(&replacement.scope).unwrap(), objects::identity(&scope.tasks[index].scope).unwrap());
        // map_files requires initial-userns privileges on some kernels. This
        // membership regression needs actual FD/cwd pins, not mapping authority.
        let (held, missing) = capture_descriptors(replacement, deadline).unwrap();
        assert!(!missing && held.iter().any(|(_, pin)| pin.identity == identity));
        let cwd = objects::pin_magic(format!("{}/cwd", scope_path(&replacement.scope))).unwrap();
        assert_eq!(objects::identity(&cwd).unwrap(), identity);
        if foreign {
            assert!(scope.task_departed(index, deadline).unwrap());
            scope.recheck_membership(deadline).unwrap();
            scope.recheck(deadline).unwrap();
            // The new group's actual candidate pins above must be admitted
            // independently by the unchanged global process coverage.
        } else {
            for error in [scope.recheck_membership(deadline).unwrap_err(),
                scope.task_departed(index, deadline).unwrap_err(), scope.recheck(deadline).unwrap_err()] {
                assert!(error.get_ref().is_some_and(|cause| cause.is::<TaskGenerationReused>()));
                assert!(!task_membership_changed(&error));
                assert!(!process_lifecycle_error(&error), "reuse is sticky HOLD, never a departure");
            }
            // Explicit same-tick classifier boundary, not a fake native reuse.
            let mut same_tick = TaskScope::capture(owned.0.id(), old_tid, &scope.scope, deadline).unwrap();
            same_tick.scope = scope.tasks[index].scope.try_clone().unwrap();
            assert!(same_tick.recheck_current_generation(deadline).unwrap_err().get_ref()
                .is_some_and(|cause| cause.is::<TaskGenerationReused>()));
        }
        drop(input);
        assert!(owned.0.wait().unwrap().success());
    }

    #[test]
    #[ignore = "owned single-UID user+PID+mount namespace ONLY: actual chosen-TID private FILES/FS holder"]
    fn actual_reused_tid_with_private_candidate_never_discharges_old_pidfd() { native_reuse_case(false); }

    #[test]
    #[ignore = "owned single-UID user+PID+mount namespace ONLY: actual chosen-TID foreign process is separately held"]
    fn actual_foreign_tid_reuse_keeps_old_departure_and_new_candidate_separate() { native_reuse_case(true); }
}

#[cfg(test)]
mod mapping_capture_diagnostic_tests {
    use super::*;

    #[test]
    fn range_presence_uses_numeric_endpoints_and_preserves_overlap() {
        let text = "00400000-00401000 r-xp 00000000 08:00 123 /never-log-this-path\n\
                    00401000-00402000 rw-p 00001000 08:00 123 /another-private-path\n";
        assert_eq!(mapping_range_presence(text, (0x400000, 0x401000)),
            (true, true, Some((8, 0, 123))));
        assert_eq!(mapping_range_presence(text, (0x400000, 0x402000)), (false, true, None));
        assert_eq!(mapping_range_presence(text, (0x500000, 0x501000)), (false, false, None));
        assert_eq!(mapping_range("bad-range"), None);
        assert_eq!(mapping_range("2-1"), None);
    }

    #[test]
    fn actual_pin_observation_keeps_native_identity_and_injected_metadata_error() {
        let file = objects::pin_magic("/proc/self/stat").unwrap();
        let mut observed = MappingPinObservation::default();
        let held = Held::from_pin_observed(file, &mut observed).unwrap();
        assert_eq!(observed.stage, "mnt_id");
        assert_eq!(observed.identity, Some(held.identity));
        assert_eq!(observed.mount, Some(held.mount));
        let file = objects::pin_magic("/proc/self/stat").unwrap();
        DESCRIPTOR_METADATA_FAILURE.with(|failure| failure.set(true));
        let mut observed = MappingPinObservation::default();
        let (retained, error) = Held::from_pin_observed(file, &mut observed).err().unwrap();
        assert_eq!(error.raw_os_error(), Some(2));
        assert_eq!(observed.stage, "fstat");
        assert!(observed.identity.is_none() && observed.mount.is_none());
        assert!(retained.metadata().is_ok(), "metadata failure still returns the original live pin");
    }
}
