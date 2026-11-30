//! Root membership and management policy over retained proc-library snapshots.
use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io;
use std::os::fd::OwnedFd;
use std::time::Instant;
use super::candidates::{CandidateSet, MatchOutcome, MountCoverage};
use super::client::{self, Client, Peer, Process, SelfRole};
use super::objects;
use super::protocol::{self, ObjectIdentity, Reference, ReferenceEffect, ReferenceKind, RootEvidence, Status, UnknownReason};
use super::{linux, runtime::Runtime};
use worktree_holder_proc::scopes::{ProcessScope, ProcessWitness, TaskScope, Held, References as NativeReferences,
    ResourceKind, NativeProof, MappingSnapshot, MemoryClasses, deadline_check, scope_path, numbers, mapping_names, qualify_object,
    task_membership_changed, process_lifecycle_error};
const ROOT_REFERENCE_LIMIT: usize = 4096;
const TOTAL_REFERENCE_LIMIT: usize = 65536;
const TASK_LIMIT: usize = 262144;
const OBJECT_LIMIT: usize = 1048576;
const FAILURE_LOG_LIMIT: usize = 64;

/// Private journal evidence, never deletion authority or a wire extension.
pub struct ProcessSurvey<'a> {
    nonce: &'a str,
    discovered: Option<usize>,
    visited: std::collections::BTreeSet<u32>,
    proven: std::collections::BTreeSet<u32>,
    failed: std::collections::BTreeSet<u32>,
    failures: Vec<ProcessFailure>,
    metadata: std::collections::BTreeMap<u32, ArrivalMetadata>,
    truncated: bool,
    global_failure: bool,
    #[cfg(test)]
    late_arrivals: Option<SelectionArrivals>,
    pub phase: &'static str,
}
struct ProcessFailure {
    pid: u32, uid: Option<u32>, tasks: Option<usize>, phase: &'static str, reason: &'static str,
    cwd: NativeStatus, maps: NativeStatus,
    error: Vec<u8>, error_truncated: bool,
    metadata: Option<ArrivalMetadata>,
}
struct DiagnosticCount(Option<usize>);
impl std::fmt::Display for DiagnosticCount {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 { Some(value) => std::fmt::Display::fmt(&value, out), None => out.write_str("unknown") }
    }
}
struct DiagnosticHex<'a>(&'a [u8]);
impl std::fmt::Display for DiagnosticHex<'_> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for byte in self.0 { write!(out, "{byte:02x}")?; }
        Ok(())
    }
}

/// Encode bounded native records as one journal field, without a temporary
/// string or whitespace that could split a receipt parser's key/value tokens.
struct DiagnosticDebugHex<T>(T);
impl<T: std::fmt::Debug> std::fmt::Display for DiagnosticDebugHex<T> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        struct HexWriter<'a, 'b>(&'a mut std::fmt::Formatter<'b>);
        impl std::fmt::Write for HexWriter<'_, '_> {
            fn write_str(&mut self, text: &str) -> std::fmt::Result {
                write!(self.0, "{}", DiagnosticHex(text.as_bytes()))
            }
        }
        std::fmt::write(&mut HexWriter(out), format_args!("{:?}", self.0))
    }
}

fn report_scope_failure(nonce: &str, pid: u32, process: Option<&ProcessScope>,
    phase: &str, error: &io::Error) {
    let detail = error.to_string();
    let bytes = detail.as_bytes();
    eprintln!("worktree-holder-evidence: census-process-scope-failure nonce={nonce} producer={} phase={phase} pid={pid} scope_available={} errno={} kind={:?} error_hex={} error_truncated={}",
        super::PRODUCER, process.is_some(),
        DiagnosticCount(error.raw_os_error().map(|errno| errno as usize)), error.kind(),
        DiagnosticHex(&bytes[..bytes.len().min(512)]), bytes.len() > 512);
    if let Some(process) = process {
        let (epoch, pair_used, pair_limit, closing_used, closing_limit) =
            process.descriptor_budget_counts();
        let (closing_events, closing_events_omitted) = process.closing_diagnostics();
        eprintln!("worktree-holder-evidence: census-descriptor-budget nonce={nonce} producer={} phase={phase} pid={pid} start={} epoch={epoch} pair_used={pair_used} pair_limit={pair_limit} closing_used={closing_used} closing_limit={closing_limit} membership_diagnostics_hex={} closing_events_retained={} closing_events_omitted={closing_events_omitted}",
            super::PRODUCER, process.identity.start,
            DiagnosticDebugHex(process.membership_diagnostics()), closing_events.len());
        for (index, record) in closing_events.iter().enumerate() {
            eprintln!("worktree-holder-evidence: census-closing-event nonce={nonce} producer={} phase={phase} pid={pid} start={} index={index} record_hex={}",
                super::PRODUCER, process.identity.start, DiagnosticDebugHex(record));
        }
    }
}

pub(super) fn report_response_failure(nonce: &str, seal: &str, pid: Option<u32>, error: &io::Error) {
    let detail = error.to_string();
    let bytes = detail.as_bytes();
    eprintln!("worktree-holder-evidence: census-response-failure nonce={nonce} producer={} phase=response-closing seal={seal} pid={} errno={} kind={:?} error_hex={} error_truncated={}",
        super::PRODUCER, DiagnosticCount(pid.map(|pid| pid as usize)),
        DiagnosticCount(error.raw_os_error().map(|errno| errno as usize)), error.kind(),
        DiagnosticHex(&bytes[..bytes.len().min(512)]), bytes.len() > 512);
}
impl<'a> ProcessSurvey<'a> {
    pub fn new(nonce: &'a str) -> Self {
        Self { nonce, discovered: None, visited: Default::default(), proven: Default::default(),
            failed: Default::default(), failures: Vec::new(), metadata: Default::default(),
            truncated: false, global_failure: false,
            #[cfg(test)]
            late_arrivals: None,
            phase: "setup" }
    }
    pub fn mark_global_failure(&mut self, phase: &'static str) {
        self.global_failure = true;
        self.phase = phase;
    }
    pub fn request_failed(&mut self) {
        if self.failed.is_empty() && !self.global_failure {
            self.mark_global_failure("request-closing");
        }
    }
    fn fail(&mut self, pid: u32, process: Option<&ProcessScope>, phase: &'static str,
        error: &io::Error, cwd: NativeStatus, maps: NativeStatus) {
        report_scope_failure(self.nonce, pid, process, phase, error);
        self.visited.insert(pid);
        self.proven.remove(&pid);
        self.failed.insert(pid);
        if let Some(previous) = self.failures.iter_mut().find(|failure| failure.pid == pid) {
            previous.cwd.merge(cwd); previous.maps.merge(maps);
            return;
        }
        if self.failures.len() == FAILURE_LOG_LIMIT { self.truncated = true; return; }
        let uid = process.and_then(|process| process.tasks.iter()
            .find(|task| task.identity.pid == pid)).map(|task| task.uids[0]);
        let tasks = process.map(|process| process.tasks.len());
        let reason = match worktree_holder_proc::scopes::descriptor_instability(error) {
            Some(worktree_holder_proc::scopes::DescriptorInstability::StablePair) => "descriptor-stable-pair",
            Some(worktree_holder_proc::scopes::DescriptorInstability::ProcessClosing) => "process-closing-budget",
            Some(worktree_holder_proc::scopes::DescriptorInstability::ClassMembership) => "descriptor-class-membership",
            None => match error.kind() {
                io::ErrorKind::PermissionDenied => "permission", io::ErrorKind::NotFound => "vanished",
                io::ErrorKind::Interrupted => "unstable", io::ErrorKind::TimedOut => "deadline",
                io::ErrorKind::Unsupported => "unsupported", _ => "unqualified",
            },
        };
        let detail = error.to_string();
        let bytes = detail.as_bytes();
        let metadata = self.metadata.remove(&pid)
            .filter(|metadata| process.is_none_or(|process| metadata.start == process.identity.start));
        self.failures.push(ProcessFailure { pid, uid, tasks, phase, reason, cwd, maps,
            metadata, error: bytes[..bytes.len().min(512)].to_vec(), error_truncated: bytes.len() > 512 });
    }
    fn prove(&mut self, pid: u32) {
        self.visited.insert(pid);
        if !self.failed.contains(&pid) { self.proven.insert(pid); }
    }
    fn prove_departed(&mut self, pid: u32) {
        self.failed.remove(&pid);
        self.failures.retain(|failure| failure.pid != pid);
        self.metadata.remove(&pid);
        self.prove(pid);
        eprintln!("worktree-holder-evidence: census-native-departure nonce={} producer={} pid={} proof=retained-process-pidfd",
            self.nonce, super::PRODUCER, pid);
    }
    fn incomplete(&self) -> bool {
        self.global_failure || !self.failed.is_empty() || self.discovered != Some(self.proven.len())
    }
}
impl Drop for ProcessSurvey<'_> {
    fn drop(&mut self) {
        for failure in &self.failures {
            let parent = failure.metadata.as_ref().map(|metadata| metadata.parent);
            let parent_proven = parent.is_some_and(|parent| self.proven.contains(&parent));
            let parent_metadata = parent.filter(|_| parent_proven)
                .and_then(|parent| self.metadata.get(&parent));
            eprintln!("worktree-holder-evidence: census-process nonce={} producer={} pid={} uid={} tasks={} phase={} reason={} native_cwd={} native_maps={} {} parent_proven={} parent_proven_start={} error_hex={} error_truncated={}",
                self.nonce, super::PRODUCER, failure.pid, DiagnosticCount(failure.uid.map(|uid| uid as usize)),
                DiagnosticCount(failure.tasks), failure.phase, failure.reason, failure.cwd.text(), failure.maps.text(),
                DiagnosticGeneration(failure.metadata.as_ref()), parent_proven,
                DiagnosticCount(parent_metadata.map(|metadata| metadata.start as usize)),
                DiagnosticHex(&failure.error), failure.error_truncated);
        }
        let discovered = DiagnosticCount(self.discovered);
        let unvisited = DiagnosticCount(self.discovered.map(|count| count.saturating_sub(self.visited.len())));
        eprintln!("worktree-holder-evidence: census-summary nonce={} producer={} terminal=true discovered={} visited={} proven={} failed={} unvisited={} truncated={} phase={} global_failure={} outcome={}",
            self.nonce, super::PRODUCER, discovered, self.visited.len(), self.proven.len(), self.failed.len(),
            unvisited, self.truncated, self.phase, self.global_failure,
            if self.incomplete() { "unknown" } else { "proven" });
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NativeStatus { Negative, Positive, Unknown }
impl NativeStatus {
    fn text(self) -> &'static str {
        match self { Self::Negative => "negative", Self::Positive => "positive", Self::Unknown => "unknown" }
    }
    fn merge(&mut self, other: Self) {
        *self = match (*self, other) {
            (Self::Positive, _) | (_, Self::Positive) => Self::Positive,
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown, _ => Self::Negative,
        };
    }
    fn from_match(outcome: MatchOutcome) -> Self {
        match outcome {
            MatchOutcome::Native(matches) if matches.is_empty() => Self::Negative,
            MatchOutcome::Native(_) => Self::Positive, MatchOutcome::NeedsProxy => Self::Unknown,
        }
    }
}

/// Negative requires every actual task context and its native closing seals.
fn diagnostic_cwd_maps(process: &ProcessScope, candidates: &CandidateSet,
    deadline: Instant, resources: Option<&[Option<References>]>) -> (NativeStatus, NativeStatus) {
    let mut cwd = NativeStatus::Negative;
    let mut maps = NativeStatus::Negative;
    if process.recheck(deadline).is_err() { return (NativeStatus::Unknown, NativeStatus::Unknown); }
    for (index, task) in process.tasks.iter().enumerate() {
        if Instant::now() >= deadline {
            cwd.merge(NativeStatus::Unknown); maps.merge(NativeStatus::Unknown); break;
        }
        let checked: io::Result<(NativeStatus, NativeStatus)> = (|| {
            if !process.task_present(index, deadline)? { return Ok((NativeStatus::Negative, NativeStatus::Negative)); }
            task.recheck(deadline)?;
            let owned;
            let coverage = match resources.and_then(|resources| resources.get(index))
                .and_then(Option::as_ref).and_then(|references| references.mounted.as_ref()) {
                Some(coverage) => coverage,
                None => { owned = candidates.capture_mounts(&task.scope, deadline)?; &owned }
            };
            let current_cwd = (|| {
                let held = Held::pin(format!("{}/cwd", scope_path(&task.scope)), deadline)?;
                qualify_object(&held)?;
                let status = NativeStatus::from_match(candidates.matches_with_coverage(&held.file,
                    &task.scope, ReferenceKind::Cwd, Some(coverage), deadline)?);
                held.recheck(format!("{}/cwd", scope_path(&task.scope)), deadline)?;
                Ok::<_, io::Error>(status)
            })().unwrap_or(NativeStatus::Unknown);
            let current_maps = (|| {
                let names = mapping_names(&task.mapping_scope, deadline)?;
                let mut status = NativeStatus::Negative;
                for name in &names {
                    let path = format!("{}/map_files/{name}", scope_path(&task.mapping_scope));
                    let held = Held::pin(&path, deadline)?;
                    qualify_object(&held)?;
                    status.merge(NativeStatus::from_match(candidates.matches_with_coverage(&held.file,
                        &task.scope, ReferenceKind::Map, Some(coverage), deadline)?));
                    held.recheck(&path, deadline)?;
                }
                if mapping_names(&task.mapping_scope, deadline)? != names {
                    return Err(io::Error::other("diagnostic mappings did not close"));
                }
                Ok::<_, io::Error>(status)
            })().unwrap_or(NativeStatus::Unknown);
            coverage.recheck(candidates, deadline)?;
            task.recheck(deadline)?;
            Ok((current_cwd, current_maps))
        })();
        match checked {
            Ok((actual_cwd, actual_maps)) => { cwd.merge(actual_cwd); maps.merge(actual_maps); }
            Err(_) => { cwd.merge(NativeStatus::Unknown); maps.merge(NativeStatus::Unknown); }
        }
    }
    if process.recheck(deadline).is_err() {
        cwd.merge(NativeStatus::Unknown); maps.merge(NativeStatus::Unknown);
    }
    (cwd, maps)
}

/// Each nonempty batch appends only newly witnessed generations to one census.
/// Churn consumes the original deadline and cumulative native resource budgets,
/// not a fixed number of all-host enumerations. Even an empty batch must close
/// before that same deadline.
fn reconcile_additions(deadline: Instant, mut admit: impl FnMut() -> io::Result<bool>) -> io::Result<()> {
    loop {
        deadline_check(deadline)?;
        let added = admit()?;
        deadline_check(deadline)?;
        if !added { return Ok(()); }
    }
}

fn pending_processes(witnesses: &[ProcessWitness], failed: &std::collections::BTreeSet<u32>,
    pids: impl IntoIterator<Item = u32>, deadline: Instant) -> io::Result<Vec<u32>> {
    let mut pending = Vec::new();
    for pid in pids {
        let mut covered = false;
        for witness in witnesses.iter().filter(|witness| witness.pid == pid) {
            if witness.covers_current(deadline)? { covered = true; break; }
        }
        if !covered && !failed.contains(&pid) { pending.push(pid); }
    }
    Ok(pending)
}

fn require_final_process_coverage(witnesses: &[ProcessWitness], deadline: Instant) -> io::Result<()> {
    for pid in numbers("/proc", deadline)? {
        let mut covered = false;
        for witness in witnesses.iter().filter(|witness| witness.pid == pid) {
            if witness.covers_current(deadline)? { covered = true; break; }
        }
        if !covered { return Err(io::Error::other(format!("new process after final census seal pid={pid}"))); }
    }
    Ok(())
}

// Acquire every first-sighting pidfd before any per-process capture can block
// admission of a later short-lived member of the same enumerated batch.
fn pin_process_batch(pids: impl IntoIterator<Item = u32>,
    witnesses: &mut Vec<ProcessWitness>, seen: &mut std::collections::BTreeSet<u32>,
    survey: &mut ProcessSurvey<'_>, deadline: Instant) -> std::ops::Range<usize> {
    let first = witnesses.len();
    for pid in pids {
        seen.insert(pid);
        survey.metadata.remove(&pid);
        survey.discovered = Some(seen.len());
        match ProcessWitness::capture(pid, deadline) {
            Ok(Some(witness)) => witnesses.push(witness),
            Ok(None) => {
                // Only ESRCH plus a mandatory absent /proc re-pin reaches None.
                // Global selection/post-serialization closure still gates any
                // negative response; never clear an older generation's failure.
                survey.prove(pid);
                eprintln!("worktree-holder-evidence: census-native-departure nonce={} producer={} pid={} proof=esrch-and-proc-absent conditional=final-global-selection",
                    survey.nonce, super::PRODUCER, pid);
            }
            Err(error) => survey.fail(pid, None, "witness", &error,
                NativeStatus::Unknown, NativeStatus::Unknown),
        }
    }
    first..witnesses.len()
}

/// Diagnostic metadata sealed against the retained first-sighting pidfd.
/// A failed read/seal supplies no name and never supplies negative authority.
struct ArrivalMetadata { start: u64, parent: u32, dev: u64, ino: u64, mount: u64, comm: Vec<u8> }
struct DiagnosticGeneration<'a>(Option<&'a ArrivalMetadata>);
impl std::fmt::Display for DiagnosticGeneration<'_> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(metadata) => write!(out,
                "identity=sealed start={} ppid_at_first_read={} proc_dev={} proc_ino={} proc_mount={} comm_hex={}",
                metadata.start, metadata.parent, metadata.dev, metadata.ino, metadata.mount, DiagnosticHex(&metadata.comm)),
            None => out.write_str("identity=unknown start=unknown ppid_at_first_read=unknown comm_hex=unknown"),
        }
    }
}
fn arrival_metadata(witness: &ProcessWitness, deadline: Instant) -> io::Result<ArrivalMetadata> {
    use std::io::Read;
    deadline_check(deadline)?;
    let pid = witness.pid;
    let scope = objects::pin_magic(format!("/proc/{pid}"))?;
    let identity = objects::identity(&scope)?;
    let mount = objects::mount_id(&scope)?;
    let base = scope_path(&scope);
    let read_identity = || {
        let text = objects::bounded_text(format!("{base}/stat"), 64 * 1024)?;
        worktree_holder_proc::process::parse_process(pid, &text)
    };
    let before = read_identity()?;
    let mut comm = Vec::new();
    File::open(format!("{base}/comm"))?.take(257).read_to_end(&mut comm)?;
    if comm.len() > 256 { return Err(io::Error::other("arrival comm capacity")); }
    if comm.last() == Some(&b'\n') { comm.pop(); }
    deadline_check(deadline)?;
    let current = objects::pin_magic(format!("/proc/{pid}"))?;
    if !before.same_identity(&read_identity()?) || identity != objects::identity(&current)?
        || mount != objects::mount_id(&current)? || !witness.covers_current(deadline)? || witness.terminated()?
    { return Err(io::Error::other("arrival identity changed")); }
    Ok(ArrivalMetadata { start: before.start, parent: before.parent,
        dev: identity.0, ino: identity.1, mount, comm })
}

#[derive(Clone, Copy, Default)]
struct SelectionArrivals {
    count: usize, logged: usize, departed: usize, unproven: usize, complete: bool,
}
enum SelectionWitness {
    Witnessed(ProcessWitness),
    EsrchAbsent(u32),
    Unknown,
}
impl SelectionWitness {
    fn pinned(&self) -> Option<&ProcessWitness> {
        match self { Self::Witnessed(witness) => Some(witness), _ => None }
    }
}
struct PendingSelection<'nonce> {
    nonce: &'nonce str,
    reported: bool,
    arrivals: SelectionArrivals,
    witnesses: Vec<SelectionWitness>,
}
impl<'nonce> PendingSelection<'nonce> {
    fn capture(witnesses: &[ProcessWitness], pids: impl IntoIterator<Item = u32>,
        survey: &mut ProcessSurvey<'nonce>, deadline: Instant) -> io::Result<Self> {
        let mut selection = Self { nonce: survey.nonce, reported: false,
            arrivals: SelectionArrivals::default(), witnesses: Vec::new() };
        let scanned = (|| {
            for (index, pid) in pids.into_iter().enumerate() {
                deadline_check(deadline)?;
                if index >= TASK_LIMIT { return Err(io::Error::other("process selection capacity")); }
                let mut covered = false;
                for witness in witnesses.iter().filter(|witness| witness.pid == pid) {
                    if witness.covers_current(deadline)? { covered = true; break; }
                }
                if covered { continue; }
                selection.arrivals.count += 1;
                let witness = match ProcessWitness::capture(pid, deadline) {
                    Ok(Some(witness)) => SelectionWitness::Witnessed(witness),
                    Ok(None) => SelectionWitness::EsrchAbsent(pid),
                    Err(error) if error.kind() == io::ErrorKind::TimedOut => return Err(error),
                    Err(_) => SelectionWitness::Unknown,
                };
                if selection.arrivals.logged < FAILURE_LOG_LIMIT {
                    selection.arrivals.logged += 1;
                    let metadata = witness.pinned().and_then(|witness| arrival_metadata(witness, deadline).ok());
                    eprintln!("worktree-holder-evidence: census-late-arrival nonce={} producer={} pid={} {}",
                        survey.nonce, super::PRODUCER, pid, DiagnosticGeneration(metadata.as_ref()));
                }
                selection.witnesses.push(witness);
            }
            Ok(())
        })();
        if let Err(error) = scanned {
            selection.report();
            #[cfg(test)]
            { survey.late_arrivals = Some(selection.arrivals); }
            return Err(error);
        }
        Ok(selection)
    }

    /// Runs after the other closing seals, without waiting for a live process.
    fn seal(mut self, survey: &mut ProcessSurvey<'_>, retained: &mut Vec<ProcessWitness>,
        deadline: Instant) -> io::Result<SelectionArrivals> {
        let closed: io::Result<()> = (|| {
            for acquisition in &mut self.witnesses {
                deadline_check(deadline)?;
                let departed = match acquisition {
                    SelectionWitness::Witnessed(witness) => witness.departed_without_replacement(deadline)?
                        .then_some((witness.pid, "retained-process-pidfd")),
                    SelectionWitness::EsrchAbsent(pid) => {
                        let pid = *pid;
                        // A live/reappeared PID is not covered by a previous
                        // generation's ESRCH. Re-prove absence at this boundary.
                        match ProcessWitness::capture(pid, deadline) {
                            Ok(None) => Some((pid, "esrch-and-proc-absent")),
                            Ok(Some(witness)) => {
                                *acquisition = SelectionWitness::Witnessed(witness);
                                None
                            }
                            Err(error) if error.kind() == io::ErrorKind::TimedOut => return Err(error),
                            Err(_) => { *acquisition = SelectionWitness::Unknown; None }
                        }
                    }
                    SelectionWitness::Unknown => None,
                };
                if let Some((pid, proof)) = departed {
                    self.arrivals.departed += 1;
                    eprintln!("worktree-holder-evidence: census-late-departure nonce={} producer={} pid={} proof={} conditional=final-global-selection",
                        survey.nonce, super::PRODUCER, pid, proof);
                }
            }
            deadline_check(deadline)?;
            self.arrivals.complete = true;
            Ok(())
        })();
        self.report();
        #[cfg(test)]
        { survey.late_arrivals = Some(self.arrivals); }
        closed?;
        if self.arrivals.unproven != 0 {
            return Err(io::Error::other("new live process not captured"));
        }
        // Only successful native departures reach final post-serialization
        // coverage. In particular, an unreaped zombie still has a proc entry.
        retained.extend(self.witnesses.drain(..).filter_map(|acquisition| match acquisition {
            SelectionWitness::Witnessed(witness) => Some(witness),
            SelectionWitness::EsrchAbsent(_) | SelectionWitness::Unknown => None,
        }));
        Ok(self.arrivals)
    }

    fn report(&mut self) {
        if self.reported { return; }
        self.reported = true;
        self.arrivals.unproven = self.arrivals.count - self.arrivals.departed;
        eprintln!("worktree-holder-evidence: census-late-arrivals nonce={} producer={} count={} logged={} departed={} unproven={} truncated={} complete={}",
            self.nonce, super::PRODUCER, self.arrivals.count, self.arrivals.logged, self.arrivals.departed,
            self.arrivals.unproven, self.arrivals.count > self.arrivals.logged, self.arrivals.complete);
    }
}
impl Drop for PendingSelection<'_> {
    fn drop(&mut self) { self.report(); }
}

pub struct Census<'a, 'nonce> {
    runtime: Option<Runtime>,
    processes: Vec<ObservedProcess>,
    witnesses: Vec<ProcessWitness>,
    deferred_exits: Vec<DeferredExit>,
    memory_classes: std::rc::Rc<MemoryClasses>,
    seen: std::collections::BTreeSet<u32>,
    total_tasks: usize,
    reference_count: usize,
    scope_frozen: bool,
    management_pid: u32,
    request: &'a protocol::Request,
    observation: protocol::Observation,
    aliases: AliasSeal,
    object_count: std::rc::Rc<Cell<usize>>,
    survey: &'a RefCell<ProcessSurvey<'nonce>>,
}
struct ObservedProcess {
    scope: ProcessScope,
    references: Vec<Option<References>>,
    witness_index: usize,
}

/// Only a typed lifecycle error can enroll this one generation for recovery.
/// A later native process-pidfd exit, not a missing numeric PID, closes it.
struct DeferredExit {
    pid: u32,
    witness_index: usize,
    process_index: Option<usize>,
    resolved: bool,
}
impl DeferredExit {
    fn new(pid: u32, witness_index: usize, process_index: Option<usize>, error: &io::Error)
        -> Option<Self> {
        process_lifecycle_error(error).then_some(Self { pid, witness_index, process_index, resolved: false })
    }

    fn prove(&mut self, witness: &ProcessWitness, retained: impl FnOnce() -> io::Result<()>,
        survey: &mut ProcessSurvey<'_>, deadline: Instant) -> io::Result<bool> {
        deadline_check(deadline)?;
        if self.resolved { return Ok(false); }
        if witness.pid != self.pid { return Err(io::Error::other("deferred exit witness mismatch")); }
        if !witness.terminated()? { return Ok(false); }
        // Retained positive/opaque capabilities cannot be forgotten. Failed
        // retained qualification stays sticky and is never retried as absence.
        self.resolved = true;
        retained()?;
        survey.prove_departed(self.pid);
        Ok(true)
    }
}
// Only the source-authenticated bootstrap uses a local resource classification.
// Its metadata FDs are created by this server; its real root/cwd/exe/stdio and
// every vm_file mapping still undergo ordinary candidate and mount matching.
struct ManagementReferences {
    root: Option<Held>, cwd: Option<Held>, exe: Option<Held>,
    descriptors: Vec<(u32, Held)>, mappings: Vec<(String, Held)>,
}
enum Pins { Ordinary(NativeReferences), Management(ManagementReferences) }
impl Pins {
    fn root(&self) -> &Option<Held> { match self { Self::Ordinary(p) => &p.root, Self::Management(p) => &p.root } }
    fn cwd(&self) -> &Option<Held> { match self { Self::Ordinary(p) => &p.cwd, Self::Management(p) => &p.cwd } }
    fn exe(&self) -> &Option<Held> { match self { Self::Ordinary(p) => &p.exe, Self::Management(p) => &p.exe } }
    fn descriptors(&self) -> &Vec<(u32, Held)> { match self { Self::Ordinary(p) => &p.descriptors, Self::Management(p) => &p.descriptors } }
    fn mappings(&self) -> &Vec<(String, Held)> { match self { Self::Ordinary(p) => &p.mappings, Self::Management(p) => &p.mappings } }
}
struct References {
    pins: Pins,
    foreign: bool,
    memberships: Vec<MatchOutcome>,
    descriptor_memberships: std::rc::Rc<Vec<MatchOutcome>>,
    mapping_memberships: std::rc::Rc<Vec<MatchOutcome>>,
    mounted: Option<MountCoverage>,
    closing_mounts: Vec<MountCoverage>,
}

/// Retained until emission; task departure never waives positive alias proof.
#[derive(Default)]
pub struct AliasSeal {
    proofs: Vec<LeaderFdAlias>,
}
struct LeaderFdAlias {
    leader: Process,
    task: Process,
    leader_pin: OwnedFd,
    task_pin: OwnedFd,
    descriptor: File,
    number: u32,
}
fn live_generation(expected: &Process, current: &Process) -> bool {
    expected.same_identity(current) && !matches!(current.state, b'Z' | b'X')
}
fn actual_tgid(tid: u32) -> io::Result<u32> {
    let status = objects::bounded_text(format!("/proc/{tid}/status"), 64 * 1024)?;
    let mut values = status.lines().filter_map(|line| line.strip_prefix("Tgid:"));
    let value = values.next().ok_or_else(|| io::Error::other("missing task group"))?
        .trim().parse().map_err(|_| io::Error::other("invalid task group"))?;
    if values.next().is_some() { return Err(io::Error::other("duplicate task group")); }
    Ok(value)
}
impl LeaderFdAlias {
    fn capture(leader: &Process, task: &TaskScope, number: u32, held: &Held,
        deadline: Instant) -> io::Result<Self>
    {
        deadline_check(deadline)?;
        if task.tgid != leader.pid || task.identity.pid == leader.pid {
            return Err(io::Error::other("not a nonleader descriptor"));
        }
        let leader_pin = linux::pin_process(leader.pid)?;
        let task_pin = linux::pin_task(task.identity.pid)?;
        let current_leader = client::process(leader.pid)?;
        let current_task = client::process(task.identity.pid)?;
        if !live_generation(leader, &current_leader) || !live_generation(&task.identity, &current_task) {
            return Err(io::Error::other("alias generation changed during pin"));
        }
        let descriptor = objects::inspect_process_fd(&task_pin, i32::try_from(number)
            .map_err(|_| io::Error::other("alias descriptor out of range"))?)?;
        if objects::identity(&descriptor)? != held.identity || objects::mount_id(&descriptor)? != held.mount {
            return Err(io::Error::other("alias descriptor differs from observed reference"));
        }
        let proof = Self { leader: current_leader, task: current_task, leader_pin,
            task_pin, descriptor, number };
        proof.recheck(deadline)?;
        Ok(proof)
    }

    fn recheck_identity(&self, deadline: Instant) -> io::Result<()> {
        deadline_check(deadline)?;
        if linux::pidfd_terminated(&self.leader_pin)? || linux::pidfd_terminated(&self.task_pin)?
            || !live_generation(&self.leader, &client::process(self.leader.pid)?)
            || !live_generation(&self.task, &client::process(self.task.pid)?)
            || actual_tgid(self.leader.pid)? != self.leader.pid
            || actual_tgid(self.task.pid)? != self.leader.pid
            || linux::pidfd_terminated(&self.leader_pin)? || linux::pidfd_terminated(&self.task_pin)?
        { return Err(io::Error::other("leader alias generation or liveness changed")); }
        Ok(())
    }

    fn recheck(&self, deadline: Instant) -> io::Result<()> {
        self.recheck_identity(deadline)?;
        // OFD equality alone cannot authorize an independently unshared table.
        if !linux::same_task_descriptor_table(self.leader.pid, self.task.pid)?
            || !linux::same_task_descriptor(self.leader.pid, self.task.pid, self.number)?
        { return Err(io::Error::other("leader alias table or OFD differs")); }
        let current = objects::inspect_process_fd(&self.task_pin, i32::try_from(self.number)
            .map_err(|_| io::Error::other("alias descriptor out of range"))?)?;
        if !linux::same_open_file(&self.descriptor, &current)? {
            return Err(io::Error::other("retained leader alias OFD changed"));
        }
        // Bracket the retained-slot check with real table/slot comparisons.
        if !linux::same_task_descriptor_table(self.leader.pid, self.task.pid)?
            || !linux::same_task_descriptor(self.leader.pid, self.task.pid, self.number)?
        { return Err(io::Error::other("leader alias changed during closure")); }
        self.recheck_identity(deadline)
    }
}
impl AliasSeal {
    pub fn recheck(&self, deadline: Instant) -> io::Result<()> {
        for proof in &self.proofs { proof.recheck(deadline)?; }
        deadline_check(deadline)
    }

}
fn whole_group_terminal(tasks: &[TaskScope]) -> bool {
    !tasks.is_empty() && tasks.iter().all(|task| matches!(task.identity.state, b'Z' | b'X'))
}
fn same_matches(before: &MatchOutcome, after: &MatchOutcome) -> bool {
    match (before, after) {
        (MatchOutcome::NeedsProxy, MatchOutcome::NeedsProxy) => true,
        (MatchOutcome::Native(before), MatchOutcome::Native(after)) =>
            before.len() == after.len() && before.iter().zip(after).all(|(a, b)|
                a.root_index == b.root_index && a.relative_path == b.relative_path
                    && a.identity == b.identity && a.effect == b.effect),
        _ => false,
    }
}
fn exempt_descriptor(client: Option<&Client>, request: &protocol::Request, pid: u32,
    task: &TaskScope, number: u32, held: &Held) -> io::Result<bool>
{
    let Some(client) = client else { return Ok(false) };
    let store = request.store.as_ref().ok_or_else(|| io::Error::other("missing authenticated store request"))?;
    if pid != client.process.pid {
        return Ok(false);
    }
    let expected = if i32::try_from(number).ok() == Some(store.root_fd) {
        &client.root
    } else if i32::try_from(number).ok() == Some(store.lease_fd) {
        &client.lease
    } else {
        return Ok(false);
    };
    if held.identity != objects::identity(expected)? || held.mount != objects::mount_id(expected)? {
        return Err(io::Error::other("authenticated management slot changed"));
    }
    // The true thread's table may differ from the leader's. Authenticate this
    // numeric slot using a thread pidfd and helper-owned kcmp, not inode equality.
    let thread = linux::pin_task(task.identity.pid)?;
    let current = objects::inspect_process_fd(&thread, i32::try_from(number)
        .map_err(|_| io::Error::other("management descriptor out of range"))?)?;
    if !client::process(task.identity.pid)?.same_identity(&task.identity)
        || !linux::same_open_file(&current, expected)?
    {
        return Err(io::Error::other("management open-file description changed"));
    }
    Ok(true)
}

fn charge_objects(count: &Cell<usize>, additional: usize) -> io::Result<()> {
    let next = count.get().checked_add(additional)
        .filter(|next| *next <= OBJECT_LIMIT)
        .ok_or_else(|| io::Error::other("object census capacity"))?;
    count.set(next);
    Ok(())
}

fn append_matches(observation: &mut protocol::Observation, matches: &[super::candidates::MatchedReference],
    pid: &Process, task: &TaskScope, kind: ReferenceKind, fd: Option<u32>,
    leader_fd_alias: bool, total: &mut usize)
{
    for matched in matches {
        let root = &mut observation.roots[matched.root_index];
        if root.references.len() >= ROOT_REFERENCE_LIMIT || *total >= TOTAL_REFERENCE_LIMIT {
            root.complete = false;
            root.references_complete = false;
            root.status = Status::Unknown;
            if !root.unknown_reasons.contains(&UnknownReason::ReferenceOverflow) {
                root.unknown_reasons.push(UnknownReason::ReferenceOverflow);
            }
            observation.complete = false;
            continue;
        }
        root.references.push(Reference { tgid: pid.pid, leader_start: pid.start,
            tid: task.identity.pid, task_start: task.identity.start, uid: task.uids,
            reference: kind, relative_path: matched.relative_path.clone(), identity: matched.identity.clone(),
            effect: matched.effect, fd, leader_fd_alias });
        *total += 1;
    }
}
fn reference_kind(kind: ResourceKind) -> ReferenceKind {
    match kind {
        ResourceKind::Root => ReferenceKind::Root, ResourceKind::Cwd => ReferenceKind::Cwd,
        ResourceKind::Exe => ReferenceKind::Exe, ResourceKind::Fd => ReferenceKind::Fd,
        ResourceKind::Map => ReferenceKind::Map,
    }
}

enum ProofCoverage<'a> {
    Collect(&'a mut std::collections::BTreeMap<u32, MountCoverage>),
    Retained { references: &'a [Option<References>] },
}
struct CandidateNegativeProof<'a> {
    candidates: &'a CandidateSet,
    object_count: &'a Cell<usize>,
    process: &'a ProcessScope,
    coverage: ProofCoverage<'a>,
    collecting: bool,
    deadline: Instant,
}
impl CandidateNegativeProof<'_> {
    fn coverage(&mut self, task: &TaskScope) -> io::Result<Option<&MountCoverage>> {
        match &mut self.coverage {
            ProofCoverage::Collect(coverages) => {
                let coverage = match coverages.entry(task.identity.pid) {
                    std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::btree_map::Entry::Vacant(entry) =>
                        entry.insert(self.candidates.capture_mounts(&task.scope, self.deadline)?),
                };
                Ok(Some(coverage))
            }
            ProofCoverage::Retained { references } => {
                let index = self.process.task_index(task.identity.pid)?;
                Ok(references.get(index).and_then(Option::as_ref).and_then(|references| references.mounted.as_ref()))
            }
        }
    }
}
#[cfg(test)]
thread_local! {
    // Actual object callbacks, mapping batch callbacks, logical mapping pins.
    static NATIVE_PROOF_WORK: Cell<(usize, usize, usize)> = const { Cell::new((0, 0, 0)) };
    static NATIVE_DESCRIPTOR_BATCHES: Cell<usize> = const { Cell::new(0) };
    static NATIVE_DESCRIPTOR_WITNESSES: Cell<usize> = const { Cell::new(0) };
}
#[cfg(test)]
fn native_proof_work(reset: bool) -> (usize, usize, usize) {
    NATIVE_PROOF_WORK.with(|work| if reset { work.replace((0, 0, 0)) } else { work.get() })
}
impl NativeProof for CandidateNegativeProof<'_> {
    fn fixed_descriptor_disjoint(&mut self, held: &Held) -> io::Result<bool> {
        self.candidates.fixed_descriptor_disjoint(&held.file, self.deadline)
    }

    fn descriptor_witness(&mut self, task: &TaskScope,
        snapshot: &std::rc::Rc<worktree_holder_proc::scopes::DescriptorSnapshot>,
        fresh: bool) -> io::Result<()> {
        #[cfg(test)]
        NATIVE_DESCRIPTOR_WITNESSES.with(|witnesses| witnesses.set(witnesses.get() + 1));
        // Reserve the whole retained table before any classification can fail.
        // This exceptional class seal has no other member's References/view
        // cache to borrow; use the same actual-task native per-object proof.
        if fresh { charge_objects(self.object_count, snapshot.object_count())?; }
        snapshot.qualify(self.deadline)?;
        for (_, held) in snapshot.iter() {
            self.object(task, held, ResourceKind::Fd, false)?;
        }
        Ok(())
    }

    fn object(&mut self, task: &TaskScope, held: &Held, kind: ResourceKind, fresh: bool)
        -> io::Result<()> {
        #[cfg(test)]
        NATIVE_PROOF_WORK.with(|work| { let (objects, batches, pins) = work.get();
            work.set((objects + 1, batches, pins)); });
        if fresh { charge_objects(self.object_count, 1)?; }
        let (candidates, collecting, deadline) = (self.candidates, self.collecting, self.deadline);
        let coverage = self.coverage(task)?;
        let outcome = if collecting {
            candidates.matches_with_coverage(&held.file, &task.scope, reference_kind(kind), coverage, deadline)?
        } else { candidates.recheck_matches(&held.file, &task.scope, reference_kind(kind), coverage, deadline)? };
        outcome.require_native_negative()
    }

    fn descriptors(&mut self, task: &TaskScope, references: &NativeReferences,
        snapshot: &std::rc::Rc<worktree_holder_proc::scopes::DescriptorSnapshot>,
        fresh: bool) -> io::Result<()> {
        #[cfg(test)]
        NATIVE_DESCRIPTOR_BATCHES.with(|batches| batches.set(batches.get() + 1));
        if fresh { charge_objects(self.object_count, snapshot.object_count())?; }
        snapshot.qualify(self.deadline)?;
        let index = self.process.task_index(task.identity.pid)?;
        let departed = self.process.terminated()? || !self.process.task_present(index, self.deadline)?;
        if departed {
            // Retained departure witnesses keep the original per-pin proof;
            // they cannot borrow a live task's shared-view verdict.
            for (_, held) in snapshot.iter() { self.object(task, held, ResourceKind::Fd, false)?; }
            if !self.process.task_departed(index, self.deadline)? {
                return Err(io::Error::other("descriptor witness departure did not remain qualified"));
            }
            return Ok(());
        }
        let (candidates, collecting, deadline) = (self.candidates, self.collecting, self.deadline);
        let coverage = self.coverage(task)?;
        let outcomes = candidates.descriptor_matches(references, snapshot, task, coverage, !collecting, deadline)?;
        for outcome in outcomes.iter() { outcome.require_native_negative()?; }
        Ok(())
    }

    fn mappings(&mut self, task: &TaskScope, references: &NativeReferences,
        snapshot: &std::rc::Rc<MappingSnapshot>) -> io::Result<()> {
        #[cfg(test)]
        NATIVE_PROOF_WORK.with(|work| { let (objects, batches, pins) = work.get();
            work.set((objects, batches + 1, pins + snapshot.len())); });
        snapshot.qualify()?;
        let index = self.process.task_index(task.identity.pid)?;
        let departed = self.process.terminated()? || !self.process.task_present(index, self.deadline)?;
        if departed {
            // A retained process-closing witness may outlive its task. Only
            // native-qualified departure selects this complete per-pin path;
            // no live context, PID reopening, or cached negative is required.
            for (_, held) in snapshot.iter() {
                self.object(task, held, ResourceKind::Map, false)?;
            }
            if !self.process.task_departed(index, self.deadline)? {
                return Err(io::Error::other("mapping witness departure did not remain qualified"));
            }
            return Ok(());
        }
        let (candidates, collecting, deadline) = (self.candidates, self.collecting, self.deadline);
        let coverage = self.coverage(task)?;
        let outcomes = candidates.mapping_matches(references, snapshot, task, coverage, !collecting, deadline)?;
        // A cached initial positive is still a veto. Batch reuse changes the
        // physical backing work, never the negative-only repair contract.
        for outcome in outcomes.iter() { outcome.require_native_negative()?; }
        Ok(())
    }
}
impl References {
    fn collect(process: &ProcessScope, index: usize, request: &protocol::Request,
        candidates: &CandidateSet, store_client: Option<&Client>, management: bool,
        runtime: &mut Option<Runtime>, observation: &mut protocol::Observation,
        reference_count: &mut usize, aliases: &mut AliasSeal, object_count: &Cell<usize>,
        deadline: Instant) -> io::Result<Option<Self>>
    {
        if !process.task_present(index, deadline)? { return Ok(None); }
        let task = &process.tasks[index];
        let pid = &process.identity;
        let mut closing_mounts = std::collections::BTreeMap::new();
        let pins = if management {
            let base = scope_path(&task.scope);
            let mapping_base = scope_path(&task.mapping_scope);
            let root = Some(Held::pin(format!("{base}/root"), deadline)?);
            let cwd = Some(Held::pin(format!("{base}/cwd"), deadline)?);
            let exe = Some(Held::pin(format!("{base}/exe"), deadline)?);
            if !root.as_ref().is_some_and(|held| held.directory)
                || !cwd.as_ref().is_some_and(|held| held.directory)
            { return Err(io::Error::other("invalid server directory capability")); }
            let mut descriptors = Vec::new();
            for number in [0, 1, 2] {
                descriptors.push((number, Held::pin(format!("{base}/fd/{number}"), deadline)?));
            }
            let mut mappings = Vec::new();
            for name in mapping_names(&task.mapping_scope, deadline)? {
                let held = Held::pin(format!("{mapping_base}/map_files/{name}"), deadline)?;
                if !held.file.metadata()?.is_file() || linux::filesystem_type(&held.file)? == 0x09041934 {
                    return Err(io::Error::other("unqualified mapped kernel object"));
                }
                mappings.push((name, held));
            }
            Pins::Management(ManagementReferences { root, cwd, exe, descriptors, mappings })
        } else {
            let mut prove_negative = CandidateNegativeProof { candidates, object_count, process,
                coverage: ProofCoverage::Collect(&mut closing_mounts), collecting: true, deadline };
            let Some(pins) = process.collect_resources(index, deadline, Some(&mut prove_negative))?
                else { return Ok(None); };
            Pins::Ordinary(pins)
        };
        let (root, cwd, exe, descriptors, mappings) =
            (pins.root(), pins.cwd(), pins.exe(), pins.descriptors(), pins.mappings());
        let mut foreign = false;
        let mut memberships = Vec::new();
        for (kind, held) in root.iter().map(|held| (ReferenceKind::Root, held))
            .chain(cwd.iter().map(|held| (ReferenceKind::Cwd, held)))
            .chain(exe.iter().map(|held| (ReferenceKind::Exe, held)))
        {
            deadline_check(deadline)?;
            qualify_object(held)?;
            let outcome = candidates.matches(&held.file, &task.scope, kind, deadline)?;
            match &outcome {
                MatchOutcome::Native(matches) => append_matches(observation, matches, pid, task,
                    kind, None, false, reference_count),
                MatchOutcome::NeedsProxy => foreign = true,
            }
            memberships.push(outcome);
        }
        let descriptor_memberships = match &pins {
            Pins::Ordinary(resources) => candidates.descriptor_matches(resources,
                &resources.descriptors, task, None, false, deadline)?,
            Pins::Management(_) => {
                let mut outcomes = Vec::with_capacity(descriptors.len());
                for (_, held) in descriptors {
                    qualify_object(held)?;
                    outcomes.push(candidates.matches(&held.file, &task.scope, ReferenceKind::Fd, deadline)?);
                }
                std::rc::Rc::new(outcomes)
            }
        };
        for ((number, held), outcome) in descriptors.iter().zip(descriptor_memberships.iter()) {
            deadline_check(deadline)?;
            let exempt = exempt_descriptor(store_client, request, pid.pid, task, *number, held)?;
            match outcome {
                MatchOutcome::Native(matches) if !exempt => {
                    // Physical classification is shared; positive slot/OFD
                    // authority and each task's logical reference are not.
                    let proof = if *reference_count < TOTAL_REFERENCE_LIMIT && matches.iter().any(|matched|
                        observation.roots[matched.root_index].references.len() < ROOT_REFERENCE_LIMIT) {
                        LeaderFdAlias::capture(pid, task, *number, held, deadline).ok()
                    } else { None };
                    append_matches(observation, matches, pid, task, ReferenceKind::Fd, Some(*number),
                        proof.is_some(), reference_count);
                    if let Some(proof) = proof { aliases.proofs.push(proof); }
                }
                MatchOutcome::NeedsProxy => foreign = true,
                MatchOutcome::Native(_) => (),
            }
        }
        let mapping_memberships = match &pins {
            Pins::Ordinary(resources) => candidates.mapping_matches(resources, &resources.mappings, task, None, false, deadline)?,
            Pins::Management(_) => {
                let mut outcomes = Vec::with_capacity(mappings.len());
                for (_, held) in mappings {
                    qualify_object(held)?;
                    outcomes.push(candidates.matches(&held.file, &task.scope, ReferenceKind::Map, deadline)?);
                }
                std::rc::Rc::new(outcomes)
            }
        };
        // Reuse physical/native backing classification, never logical effects:
        // every alias still emits its own task identity and reference counts.
        for outcome in mapping_memberships.iter() {
            match outcome {
                MatchOutcome::Native(matches) => append_matches(observation, matches, pid, task,
                    ReferenceKind::Map, None, false, reference_count),
                MatchOutcome::NeedsProxy => foreign = true,
            }
        }
        if foreign {
            if management {
                return Err(io::Error::other("server bootstrap unexpectedly proxy-backed"));
            }
            let root = root.as_ref().ok_or_else(|| io::Error::other("proxy task lacks root"))?;
            if runtime.is_none() { *runtime = Some(Runtime::attest(candidates.devices(), deadline)?); }
            runtime.as_ref().ok_or_else(|| io::Error::other("missing proxy attestation"))?
                .admits(pid.pid, task.identity.pid, &root.file, deadline)?;
            for held in std::iter::once(root).chain(cwd.iter()).chain(exe.iter())
                .chain(descriptors.iter().map(|(_, held)| held)) {
                if held.directory && !objects::contained_directory(&held.file, &root.file, deadline)? {
                    return Err(io::Error::other("proxy task has outside-root directory capability"));
                }
            }
        }
        let mounted = if root.is_some() {
            let coverage = candidates.capture_mounts(&task.scope, deadline)?;
            append_matches(observation, coverage.references(), pid, task, ReferenceKind::Mount,
                None, false, reference_count);
            Some(coverage)
        } else { None };
        for coverage in closing_mounts.values() { coverage.recheck(candidates, deadline)?; }
        Ok(Some(Self { pins, foreign, memberships, descriptor_memberships, mapping_memberships, mounted,
            closing_mounts: closing_mounts.into_values().collect() }))
    }

    fn recheck(&self, process: &ProcessScope, index: usize, candidates: &CandidateSet,
        runtime: Option<&Runtime>, request: &protocol::Request,
        store_client: Option<&Client>, all_resources: &[Option<References>],
        object_count: &Cell<usize>, deadline: Instant) -> io::Result<()>
    {
        let task = &process.tasks[index];
        let pid = process.identity.pid;
        let base = scope_path(&task.scope);
        let mapping_base = scope_path(&task.mapping_scope);
        let mut prove_negative = CandidateNegativeProof { candidates, object_count, process,
            coverage: ProofCoverage::Retained { references: all_resources }, collecting: false, deadline };
        for coverage in &self.closing_mounts { coverage.recheck(candidates, deadline)?; }
        match &self.pins {
            Pins::Ordinary(pins) => process.recheck_resources(index, pins, deadline, Some(&mut prove_negative))?,
            Pins::Management(pins) => {
                for (name, held) in [("root", &pins.root), ("cwd", &pins.cwd), ("exe", &pins.exe)] {
                    held.as_ref().ok_or_else(|| io::Error::other("missing server bootstrap reference"))?
                        .recheck(format!("{base}/{name}"), deadline)?;
                }
                for (number, held) in &pins.descriptors {
                    held.recheck(format!("{base}/fd/{number}"), deadline)?;
                }
                let names = mapping_names(&task.mapping_scope, deadline)?;
                if !names.iter().eq(pins.mappings.iter().map(|(name, _)| name)) {
                    return Err(io::Error::other("server mapping membership changed"));
                }
                for (name, held) in &pins.mappings {
                    held.recheck(format!("{mapping_base}/map_files/{name}"), deadline)?;
                }
            }
        }
        for (number, held) in self.pins.descriptors() {
            exempt_descriptor(store_client, request, pid, task, *number, held)?;
        }
        for (index, (kind, held)) in self.pins.root().iter().map(|held| (ReferenceKind::Root, held))
            .chain(self.pins.cwd().iter().map(|held| (ReferenceKind::Cwd, held)))
            .chain(self.pins.exe().iter().map(|held| (ReferenceKind::Exe, held))).enumerate()
        {
            qualify_object(held)?;
            // Repeat native namespace/backing proofs, not only inode equality.
            let actual = candidates.recheck_matches(&held.file, &task.scope, kind, self.mounted.as_ref(), deadline)?;
            if !same_matches(&self.memberships[index], &actual) {
                return Err(io::Error::other("task root-relative membership or provenance changed"));
            }
            if self.foreign && held.directory {
                let root = self.pins.root().as_ref().ok_or_else(|| io::Error::other("proxy task lacks root"))?;
                if !objects::contained_directory(&held.file, &root.file, deadline)? {
                    return Err(io::Error::other("proxy directory containment changed"));
                }
            }
        }
        let descriptors = match &self.pins {
            Pins::Ordinary(resources) => candidates.descriptor_matches(resources, &resources.descriptors,
                task, self.mounted.as_ref(), true, deadline)?,
            Pins::Management(pins) => {
                let mut outcomes = Vec::with_capacity(pins.descriptors.len());
                for (_, held) in &pins.descriptors {
                    qualify_object(held)?;
                    outcomes.push(candidates.recheck_matches(&held.file, &task.scope, ReferenceKind::Fd,
                        self.mounted.as_ref(), deadline)?);
                }
                std::rc::Rc::new(outcomes)
            }
        };
        if descriptors.len() != self.descriptor_memberships.len()
            || !descriptors.iter().zip(self.descriptor_memberships.iter()).all(|(a, b)| same_matches(a, b)) {
            return Err(io::Error::other("task descriptor membership or provenance changed"));
        }
        if self.foreign {
            let root = self.pins.root().as_ref().ok_or_else(|| io::Error::other("proxy task lacks root"))?;
            for (_, held) in self.pins.descriptors().iter().filter(|(_, held)| held.directory) {
                if !objects::contained_directory(&held.file, &root.file, deadline)? {
                    return Err(io::Error::other("proxy directory containment changed"));
                }
            }
        }
        let mappings = match &self.pins {
            Pins::Ordinary(resources) => candidates.mapping_matches(resources, &resources.mappings, task, self.mounted.as_ref(), true, deadline)?,
            Pins::Management(pins) => {
                let mut outcomes = Vec::with_capacity(pins.mappings.len());
                for (_, held) in &pins.mappings {
                    qualify_object(held)?;
                    outcomes.push(candidates.recheck_matches(&held.file, &task.scope, ReferenceKind::Map,
                        self.mounted.as_ref(), deadline)?);
                }
                std::rc::Rc::new(outcomes)
            }
        };
        if mappings.len() != self.mapping_memberships.len()
            || !mappings.iter().zip(self.mapping_memberships.iter()).all(|(a, b)| same_matches(a, b)) {
            return Err(io::Error::other("task mapping membership or provenance changed"));
        }
        if self.foreign {
            let root = self.pins.root().as_ref().ok_or_else(|| io::Error::other("proxy task lacks root"))?;
            runtime.ok_or_else(|| io::Error::other("missing retained proxy proof"))?
                .admits(pid, task.identity.pid, &root.file, deadline)?;
        }
        match &self.pins {
            Pins::Ordinary(pins) => process.recheck_resources(index, pins, deadline, Some(&mut prove_negative))?,
            Pins::Management(pins) => {
                if !mapping_names(&task.mapping_scope, deadline)?.iter().eq(pins.mappings.iter().map(|(name, _)| name)) {
                    return Err(io::Error::other("server mappings changed during closure"));
                }
            }
        }
        for coverage in &self.closing_mounts { coverage.recheck(candidates, deadline)?; }
        Ok(())
    }
}

impl ObservedProcess {
    fn capture_pending(&mut self, request: &protocol::Request, candidates: &CandidateSet,
        store_client: Option<&Client>, management: bool, runtime: &mut Option<Runtime>,
        observation: &mut protocol::Observation, reference_count: &mut usize,
        aliases: &mut AliasSeal, object_count: &Cell<usize>, total_tasks: &mut usize,
        seal: bool, deadline: Instant) -> io::Result<()> {
        loop {
            let captured = (|| {
                if self.scope.terminated()? { return self.recheck_retained(candidates, deadline); }
                let _phase = self.scope.resource_phase(deadline)?;
                if management && self.scope.tasks.len() != 1 {
                    return Err(io::Error::other("server management task set changed"));
                }
                while self.references.len() < self.scope.tasks.len() {
                    let index = self.references.len();
                    let references = match References::collect(&self.scope, index, request, candidates,
                        store_client, management, runtime, observation, reference_count, aliases,
                        object_count, deadline) {
                        Err(error) if error.kind() == io::ErrorKind::NotFound
                            && self.scope.task_departed(index, deadline)? => None,
                        result => result?,
                    };
                    // Keep successfully acquired capabilities even when charging
                    // or a later task fails. No successful prefix is recaptured.
                    self.references.push(references);
                    if let Some(references) = self.references[index].as_ref() {
                        let descriptors = match &references.pins {
                            Pins::Ordinary(pins) => pins.uncharged_descriptor_pin_count(),
                            Pins::Management(pins) => pins.descriptors.len(),
                        };
                        let mappings = match &references.pins {
                            // Ordinary class pins reserve this same budget
                            // before retention, even if task capture fails.
                            Pins::Ordinary(_) => 0,
                            Pins::Management(pins) => pins.mappings.len(),
                        };
                        charge_objects(object_count, references.pins.root().iter().count()
                            + references.pins.cwd().iter().count() + references.pins.exe().iter().count()
                            + descriptors + mappings)?;
                    }
                }
                self.close_descriptors(candidates, object_count, true, deadline)?;
                self.scope.recheck(deadline)?;
                drop(_phase);
                if seal {
                    self.recheck(candidates, runtime.as_ref(), request, store_client, object_count, deadline)?;
                    self.recheck_mounts(candidates, deadline)?;
                }
                Ok(())
            })();
            if let Err(error) = &captured {
                report_scope_failure(&request.nonce, self.scope.identity.pid,
                    Some(&self.scope), "task-capture", error);
            }
            match captured {
                Err(error) if task_membership_changed(&error) => {
                    let proven = self.references.iter().enumerate()
                        .filter_map(|(index, references)| references.as_ref().map(|_| index));
                    let added = self.scope.reconcile_tasks(proven, deadline).inspect_err(|error|
                        report_scope_failure(&request.nonce, self.scope.identity.pid,
                            Some(&self.scope), "task-reconciliation", error))?;
                    *total_tasks = total_tasks.checked_add(added)
                        .ok_or_else(|| io::Error::other("task count overflow"))?;
                    if *total_tasks > TASK_LIMIT { return Err(io::Error::other("task census capacity")); }
                }
                Err(error) if process_lifecycle_error(&error) && self.scope.terminated()? => {
                    return self.recheck_retained(candidates, deadline);
                }
                result => return result,
            }
        }
    }

    fn recheck_retained(&self, candidates: &CandidateSet, deadline: Instant) -> io::Result<()> {
        for references in self.references.iter().flatten() {
            if let Some(coverage) = &references.mounted { coverage.recheck_retained(candidates, deadline)?; }
            for coverage in &references.closing_mounts { coverage.recheck_retained(candidates, deadline)?; }
            match &references.pins {
                Pins::Ordinary(pins) => pins.qualify_retained(deadline)?,
                Pins::Management(pins) => {
                    for held in pins.root.iter().chain(pins.cwd.iter()).chain(pins.exe.iter())
                        .chain(pins.descriptors.iter().map(|(_, held)| held))
                        .chain(pins.mappings.iter().map(|(_, held)| held)) {
                        deadline_check(deadline)?;
                        qualify_object(held)?;
                    }
                }
            }
        }
        deadline_check(deadline)
    }

    fn recheck(&self, candidates: &CandidateSet, runtime: Option<&Runtime>,
        request: &protocol::Request, store_client: Option<&Client>, object_count: &Cell<usize>,
        deadline: Instant) -> io::Result<()> {
        if self.scope.terminated()? { return self.recheck_retained(candidates, deadline); }
        self.scope.recheck(deadline)?;
        let _phase = self.scope.resource_phase(deadline)?;
        let all_terminal = whole_group_terminal(&self.scope.tasks);
        if self.references.len() != self.scope.tasks.len() {
            return Err(io::Error::other("unobserved task resources"));
        }
        for (index, task) in self.scope.tasks.iter().enumerate() {
            if !self.scope.task_present(index, deadline)? {
                if let Some(references) = &self.references[index] {
                    if let Pins::Ordinary(pins) = &references.pins { pins.qualify_retained(deadline)?; }
                    if let Some(coverage) = &references.mounted { coverage.recheck_retained(candidates, deadline)?; }
                    for coverage in &references.closing_mounts { coverage.recheck_retained(candidates, deadline)?; }
                }
                continue;
            }
            let references = self.references[index].as_ref()
                .ok_or_else(|| io::Error::other("live task lacks resources"))?;
            let checked: io::Result<()> = (|| {
                task.recheck(deadline)?;
                references.recheck(&self.scope, index, candidates, runtime, request, store_client,
                    &self.references, object_count, deadline)?;
                if let Some(runtime) = runtime {
                    runtime.scoped_task(self.scope.identity.pid, task.identity.pid, all_terminal, deadline)?;
                }
                task.recheck(deadline)
            })();
            match checked {
                Err(error) if error.kind() == io::ErrorKind::NotFound
                    && self.scope.task_departed(index, deadline)? => (),
                result => result?,
            }
        }
        self.close_descriptors(candidates, object_count, false, deadline)?;
        self.scope.recheck(deadline)
    }

    fn close_descriptors(&self, candidates: &CandidateSet, object_count: &Cell<usize>,
        collecting: bool, deadline: Instant) -> io::Result<()> {
        let ordinary = self.references.iter().enumerate().filter_map(|(index, references)|
            match references.as_ref().map(|references| &references.pins) {
                Some(Pins::Ordinary(pins)) => Some((index, pins)), _ => None,
            });
        let mut prove = CandidateNegativeProof { candidates, object_count, process: &self.scope,
            coverage: ProofCoverage::Retained { references: &self.references },
            collecting, deadline };
        self.scope.finish_resource_phase(ordinary, deadline, Some(&mut prove))
    }

    fn recheck_mounts(&self, candidates: &CandidateSet, deadline: Instant) -> io::Result<()> {
        if self.scope.terminated()? { return self.recheck_retained(candidates, deadline); }
        self.scope.recheck(deadline)?;
        for (index, references) in self.references.iter().enumerate() {
            let Some(mounted) = references.as_ref().and_then(|references| references.mounted.as_ref())
                else { continue; };
            if self.scope.task_present(index, deadline)? {
                match mounted.recheck(candidates, deadline) {
                    Ok(()) => continue,
                    Err(error) if error.kind() == io::ErrorKind::NotFound
                        && self.scope.task_departed(index, deadline)? => (),
                    Err(error) => return Err(error),
                }
            }
            mounted.recheck_retained(candidates, deadline)?;
            if !self.scope.task_departed(index, deadline)? {
                return Err(io::Error::other("departed task identity changed during mount closure"));
            }
        }
        self.scope.recheck(deadline)
    }
}
impl<'a, 'nonce> Census<'a, 'nonce> {
    pub fn collect(request: &'a protocol::Request, candidates: &CandidateSet,
        store_client: Option<&Client>, peer: &Peer, self_role: &'a SelfRole,
        survey: &'a RefCell<ProcessSurvey<'nonce>>, deadline: Instant) -> io::Result<Self>
    {
        deadline_check(deadline)?;
        self_role.recheck(deadline)?;
        if !client::process(peer.process.pid)?.same_identity(&peer.process) {
            return Err(io::Error::other("authenticated peer changed"));
        }
        match (&request.store, store_client) {
            (Some(store), Some(client)) => client.recheck(store)?,
            (None, None) => (),
            _ => return Err(io::Error::other("store authentication mismatch")),
        }
        let mut roots = Vec::with_capacity(candidates.len());
        for index in 0..candidates.len() {
            let candidate = candidates.get(index);
            roots.push(RootEvidence { path: candidate.path.clone(), identity: Some(ObjectIdentity {
                dev: candidate.identity.dev, ino: candidate.identity.ino, mount_id: candidate.identity.mount_id }),
                complete: true, status: Status::NoCurrentReference, references_complete: true,
                references: Vec::new(), unknown_reasons: Vec::new() });
        }
        let object_count = std::rc::Rc::new(Cell::new(0));
        let mut census = Self { runtime: None, processes: Vec::new(), management_pid: self_role.pid(), request,
            witnesses: Vec::new(), deferred_exits: Vec::new(),
            memory_classes: MemoryClasses::with_budget(std::rc::Rc::clone(&object_count), OBJECT_LIMIT),
            seen: Default::default(), total_tasks: 0, reference_count: 0,
            scope_frozen: false, aliases: AliasSeal::default(), object_count, survey,
            observation: protocol::Observation { complete: true, process_count: 0, task_count: 0,
                roots, receipt: Vec::new() } };
        candidates.begin_mapping_proof_phase();
        census.reconcile_global(candidates, store_client, deadline)?;
        // Final reference closure may not grow this transaction's scope devices.
        if let Err(error) = candidates.freeze_scope_devices(deadline) {
            survey.borrow_mut().mark_global_failure("scope-freeze");
            // No closing native negative is meaningful with an incomplete
            // backing inventory. Keep UNKNOWN; do not misclassify every later
            // process as independently failing the frozen prerequisite.
            return Err(error);
        }
        census.scope_frozen = true;
        let origins = candidates.scope_device_origins(deadline)?;
        let mut origin_count = 0;
        for (device, sources) in &origins {
            deadline_check(deadline)?;
            if sources.is_empty() {
                eprintln!("worktree-holder-evidence: census-scope-device nonce={} producer={} device={device} candidate_device={} namespace=unknown mount=unknown",
                    request.nonce, super::PRODUCER, candidates.devices().contains(device));
            }
            for &(namespace, mount) in sources {
                eprintln!("worktree-holder-evidence: census-scope-device nonce={} producer={} device={device} candidate_device={} namespace={namespace} mount={mount}",
                    request.nonce, super::PRODUCER, candidates.devices().contains(device));
                origin_count += 1;
            }
        }
        eprintln!("worktree-holder-evidence: census-scope-ledger nonce={} producer={} devices={} origins={origin_count} truncated=false",
            request.nonce, super::PRODUCER, origins.len());
        drop(origins);
        census.recheck(candidates, store_client, self_role, deadline)?;
        Ok(census)
    }

    /// Cover additions, not equality of two all-host PID lists. Old pidfds and
    /// proc inode capabilities remain retained; numeric reuse is a new admission.
    fn reconcile_global(&mut self, candidates: &CandidateSet, store_client: Option<&Client>,
        deadline: Instant) -> io::Result<()> {
        self.reconcile_departed(candidates, deadline)?;
        reconcile_additions(deadline, || {
            let pending = pending_processes(&self.witnesses, &self.survey.borrow().failed,
                numbers("/proc", deadline)?, deadline)?;
            if pending.is_empty() { return Ok(false); }
            self.capture_processes(pending, candidates, store_client, deadline)?;
            Ok(true)
        })?;
        // Departures during the last admitted batch must receive the same
        // retained-pidfd/retained-capability seal as earlier batches.
        self.reconcile_departed(candidates, deadline)?;
        Ok(())
    }
    /// All admissions, including response-closing additions, use these same
    /// retained witnesses, native capture, sticky failures and cumulative budgets.
    fn capture_processes(&mut self, pids: Vec<u32>, candidates: &CandidateSet,
        store_client: Option<&Client>, deadline: Instant) -> io::Result<()> {
        let admitted = pin_process_batch(pids, &mut self.witnesses, &mut self.seen,
            &mut self.survey.borrow_mut(), deadline);
        for witness in &self.witnesses[admitted.clone()] {
            if let Ok(metadata) = arrival_metadata(witness, deadline) {
                self.survey.borrow_mut().metadata.insert(witness.pid, metadata);
            }
        }
        for witness_index in admitted {
            let witness = &self.witnesses[witness_index];
            let pid = witness.pid;
            let captured = witness.discover(deadline).inspect_err(|error|
                report_scope_failure(&self.request.nonce, pid, None, "discover", error));
            let exited = witness.terminated()?;
            let mut scope = match captured {
                Ok(scope) => scope,
                Err(error) if error.kind() == io::ErrorKind::NotFound && exited => {
                    self.survey.borrow_mut().prove(pid);
                    continue;
                }
                Err(error) => {
                    if let Some(exit) = DeferredExit::new(pid, witness_index, None, &error) {
                        self.deferred_exits.push(exit);
                    }
                    self.survey.borrow_mut().fail(pid, None, "discover", &error,
                        NativeStatus::Unknown, NativeStatus::Unknown);
                    continue;
                }
            };
            scope.use_memory_classes(std::rc::Rc::clone(&self.memory_classes)).inspect_err(|error|
                report_scope_failure(&self.request.nonce, pid, Some(&scope), "memory-classes", error))?;
            self.total_tasks = self.total_tasks.checked_add(scope.tasks.len())
                .ok_or_else(|| io::Error::other("task count overflow"))?;
            let mut process = ObservedProcess { scope, references: Vec::new(), witness_index };
            let captured = if self.total_tasks > TASK_LIMIT {
                Err(io::Error::other("task census capacity"))
            } else {
                process.capture_pending(self.request, candidates, store_client, pid == self.management_pid,
                    &mut self.runtime, &mut self.observation, &mut self.reference_count,
                    &mut self.aliases, &self.object_count, &mut self.total_tasks, self.scope_frozen, deadline)
            };
            match captured {
                Ok(()) => self.survey.borrow_mut().prove(pid),
                Err(error) => {
                    if let Some(exit) = DeferredExit::new(pid, witness_index, Some(self.processes.len()), &error) {
                        self.deferred_exits.push(exit);
                    }
                    if candidates.retain_failed_task_view().is_err() { self.survey.borrow_mut().global_failure = true; }
                    let (cwd, maps) = diagnostic_cwd_maps(&process.scope, candidates, deadline, Some(&process.references));
                    self.survey.borrow_mut().fail(pid, Some(&process.scope), "resources", &error, cwd, maps);
                }
            }
            self.processes.push(process);
        }
        self.observation.process_count = u32::try_from(self.processes.len())
            .map_err(|_| io::Error::other("process count overflow"))?;
        self.observation.task_count = u32::try_from(self.total_tasks)
            .map_err(|_| io::Error::other("task count overflow"))?;
        Ok(())
    }


    fn reconcile_departed(&mut self, candidates: &CandidateSet, deadline: Instant) -> io::Result<()> {
        for exit in &mut self.deferred_exits {
            if exit.resolved { continue; }
            let witness = &self.witnesses[exit.witness_index];
            let process_index = exit.process_index;
            let retained = || match process_index {
                Some(index) => self.processes[index].recheck_retained(candidates, deadline),
                None => Ok(()), // Discovery never collected resource capabilities.
            };
            if let Err(error) = exit.prove(witness, retained, &mut self.survey.borrow_mut(), deadline) {
                report_scope_failure(&self.request.nonce, exit.pid,
                    process_index.map(|index| &self.processes[index].scope),
                    "departure-reconciliation", &error);
                // The original process failure remains authoritative. Never
                // turn a failed retained proof into a global absence claim.
                if !exit.resolved { return Err(error); }
            }
        }
        Ok(())
    }

    fn recheck_selection(&mut self, candidates: &CandidateSet, store_client: Option<&Client>,
        deadline: Instant) -> io::Result<PendingSelection<'nonce>> {
        let selection = PendingSelection::capture(&self.witnesses, numbers("/proc", deadline)?,
            &mut self.survey.borrow_mut(), deadline)?;
        for process in &mut self.processes {
            if self.survey.borrow().failed.contains(&process.scope.identity.pid) { continue; }
            match process.scope.recheck(deadline).inspect_err(|error|
                report_scope_failure(&self.request.nonce, process.scope.identity.pid,
                    Some(&process.scope), "process-selection", error)) {
                Err(error) if task_membership_changed(&error) => {
                    process.capture_pending(self.request, candidates, store_client,
                        process.scope.identity.pid == self.management_pid, &mut self.runtime,
                        &mut self.observation, &mut self.reference_count, &mut self.aliases,
                        &self.object_count, &mut self.total_tasks, self.scope_frozen, deadline)?;
                }
                Err(error) if process_lifecycle_error(&error) && process.scope.terminated()? => {
                    process.recheck_retained(candidates, deadline)?;
                }
                result => result?,
            }
        }
        Ok(selection)
    }

    pub fn recheck(&mut self, candidates: &CandidateSet, store_client: Option<&Client>,
        role: &SelfRole, deadline: Instant) -> io::Result<()> {
        candidates.begin_mapping_proof_phase();
        let opening: io::Result<()> = (|| {
            deadline_check(deadline)?;
            match (&self.request.store, store_client) {
                (Some(store), Some(client)) => client.recheck(store)?,
                (None, None) => (),
                _ => return Err(io::Error::other("store recheck authentication mismatch")),
            }
            if role.pid() != self.management_pid { return Err(io::Error::other("reader management identity changed")); }
            role.recheck(deadline)?;
            candidates.recheck(deadline)?;
            self.reconcile_global(candidates, store_client, deadline)
        })();
        if opening.is_err() {
            let mut survey = self.survey.borrow_mut();
            survey.global_failure = true; survey.phase = "global-opening";
        }
        for (process_index, process) in self.processes.iter_mut().enumerate() {
            if Instant::now() >= deadline { self.survey.borrow_mut().phase = "deadline"; break; }
            if self.survey.borrow().failed.contains(&process.scope.identity.pid) { continue; }
            // Only typed births may reopen admission. Opaque/unsupported errors
            // are sticky; neither the task nor object budget is reset.
            let closed = loop {
                let closed = process.recheck(candidates, self.runtime.as_ref(), self.request, store_client,
                    &self.object_count, deadline).and_then(|()| process.recheck_mounts(candidates, deadline));
                if let Err(error) = &closed {
                    report_scope_failure(&self.request.nonce, process.scope.identity.pid,
                        Some(&process.scope), "closure", error);
                }
                match closed {
                    Err(error) if task_membership_changed(&error) => {
                        let repaired = (|| {
                            let proven = process.references.iter().enumerate()
                                .filter_map(|(index, references)| references.as_ref().map(|_| index));
                            let added = process.scope.reconcile_tasks(proven, deadline).inspect_err(|error|
                                report_scope_failure(&self.request.nonce, process.scope.identity.pid,
                                    Some(&process.scope), "closure-task-reconciliation", error))?;
                            self.total_tasks = self.total_tasks.checked_add(added)
                                .ok_or_else(|| io::Error::other("task count overflow"))?;
                            if self.total_tasks > TASK_LIMIT { return Err(io::Error::other("task census capacity")); }
                            process.capture_pending(self.request, candidates, store_client,
                                process.scope.identity.pid == self.management_pid, &mut self.runtime,
                                &mut self.observation, &mut self.reference_count, &mut self.aliases,
                                &self.object_count, &mut self.total_tasks, self.scope_frozen, deadline)
                        })();
                        if let Err(error) = repaired { break Err(error); }
                    }
                    Err(error) if process_lifecycle_error(&error) && process.scope.terminated()? => {
                        break process.recheck_retained(candidates, deadline);
                    }
                    result => break result,
                }
            };
            match closed {
                Ok(()) => self.survey.borrow_mut().prove(process.scope.identity.pid),
                Err(error) => {
                    if let Some(exit) = DeferredExit::new(process.scope.identity.pid,
                        process.witness_index, Some(process_index), &error) {
                        self.deferred_exits.push(exit);
                    }
                    let (cwd, maps) = diagnostic_cwd_maps(&process.scope, candidates, deadline, Some(&process.references));
                    self.survey.borrow_mut().fail(process.scope.identity.pid, Some(&process.scope),
                        "closure", &error, cwd, maps);
                }
            }
        }
        let mut closing_seal = "runtime";
        let closing: io::Result<()> = (|| {
            if let Some(runtime) = &self.runtime { runtime.recheck(deadline)?; }
            closing_seal = "process-reconciliation";
            self.reconcile_global(candidates, store_client, deadline)?;
            closing_seal = "process-selection";
            let selection = self.recheck_selection(candidates, store_client, deadline)?;
            closing_seal = "candidate-roots";
            candidates.recheck(deadline)?;
            closing_seal = "self-role";
            role.recheck(deadline)?;
            closing_seal = "store";
            if let (Some(store), Some(client)) = (&self.request.store, store_client) { client.recheck(store)?; }
            closing_seal = "files-classes";
            self.aliases.recheck(deadline)?;
            closing_seal = "memory-classes";
            self.memory_classes.recheck(deadline)?;
            closing_seal = "process-selection-exit";
            selection.seal(&mut self.survey.borrow_mut(), &mut self.witnesses, deadline)?;
            closing_seal = "deadline";
            deadline_check(deadline)
        })();
        if let Err(error) = closing {
            let mut survey = self.survey.borrow_mut();
            let detail = error.to_string();
            let bytes = detail.as_bytes();
            eprintln!("worktree-holder-evidence: census-global-failure nonce={} producer={} phase=global-closing seal={} errno={} kind={:?} error_hex={} error_truncated={}",
                survey.nonce, super::PRODUCER, closing_seal,
                DiagnosticCount(error.raw_os_error().map(|errno| errno as usize)), error.kind(),
                DiagnosticHex(&bytes[..bytes.len().min(512)]), bytes.len() > 512);
            survey.global_failure = true; survey.phase = "global-closing";
        }
        if self.survey.borrow().incomplete() {
            return Err(io::Error::other("one or more processes or global seals remain unproven"));
        }
        self.survey.borrow_mut().phase = "complete";
        self.observation.task_count = u32::try_from(self.total_tasks)
            .map_err(|_| io::Error::other("task count overflow"))?;
        for root in &mut self.observation.roots {
            if !root.complete || !root.references_complete { root.status = Status::Unknown; }
            else if root.references.iter().any(|reference| reference.effect == ReferenceEffect::InUse) {
                root.status = Status::InUse;
            }
        }
        Ok(())
    }

    pub fn recheck_aliases(&self, deadline: Instant) -> io::Result<()> {
        self.aliases.recheck(deadline)
    }

    /// Resume the existing full task admission; retained pins and all cumulative
    /// limits belong to this census, not to the response serialization attempt.
    fn capture_response_tasks(&mut self, index: usize, candidates: &CandidateSet,
        store_client: Option<&Client>, deadline: Instant) -> io::Result<()> {
        let process = &mut self.processes[index];
        process.capture_pending(self.request, candidates, store_client,
            process.scope.identity.pid == self.management_pid, &mut self.runtime,
            &mut self.observation, &mut self.reference_count, &mut self.aliases,
            &self.object_count, &mut self.total_tasks, self.scope_frozen, deadline).inspect_err(|error|
                report_scope_failure(&self.request.nonce, process.scope.identity.pid,
                    Some(&process.scope), "response-task-reconciliation", error))
    }

    /// A response is emitted only at a fixed point. A newly observed PID is
    /// pinned immediately and fully captured, never discharged by credentials
    /// or quarantine mode. The caller must then rebuild and re-seal its response.
    pub fn close_response(&mut self, candidates: &CandidateSet, role: &SelfRole,
        store_client: Option<&Client>, deadline: Instant) -> io::Result<bool> {
        let mut seal = "process-resources";
        let mut pid = None;
        let result = (|| {
            candidates.begin_mapping_proof_phase();
            for index in 0..self.processes.len() {
                let process = &self.processes[index];
                seal = "process-resources";
                pid = Some(process.scope.identity.pid);
                let checked = process.recheck(candidates, self.runtime.as_ref(), self.request,
                    store_client, &self.object_count, deadline).and_then(|()| {
                        seal = "process-mounts";
                        process.recheck_mounts(candidates, deadline)
                    });
                if let Err(error) = &checked {
                    report_scope_failure(&self.request.nonce, process.scope.identity.pid,
                        Some(&process.scope), seal, error);
                }
                match checked {
                    Err(error) if task_membership_changed(&error) => {
                        seal = "response-task-reconciliation";
                        eprintln!("worktree-holder-evidence: census-response-task-reconcile nonce={} producer={} pid={} objects={} tasks={} references={}",
                            self.request.nonce, super::PRODUCER, process.scope.identity.pid,
                            self.object_count.get(), self.total_tasks, self.reference_count);
                        self.capture_response_tasks(index, candidates, store_client, deadline)?;
                        self.recheck(candidates, store_client, role, deadline)?;
                        return Ok(false);
                    }
                    Err(error) if process_lifecycle_error(&error) && process.scope.terminated()? => {
                        seal = "departed-process-mounts";
                        process.recheck_retained(candidates, deadline)?;
                    }
                    Err(error) => return Err(error),
                    Ok(()) => (),
                }
            }
            pid = None;
            seal = "runtime";
            if let Some(runtime) = &self.runtime { runtime.recheck(deadline)?; }
            seal = "candidate-roots";
            candidates.recheck(deadline)?;
            seal = "alias-proofs";
            self.aliases.recheck(deadline)?;
            seal = "final-process-coverage";
            let pending = pending_processes(&self.witnesses, &self.survey.borrow().failed,
                numbers("/proc", deadline)?, deadline)?;
            if !pending.is_empty() {
                seal = "response-reconciliation";
                eprintln!("worktree-holder-evidence: census-response-reconcile nonce={} producer={} pending={} objects={} tasks={} references={}",
                    self.request.nonce, super::PRODUCER, pending.len(),
                    self.object_count.get(), self.total_tasks, self.reference_count);
                self.capture_processes(pending, candidates, store_client, deadline)?;
                self.recheck(candidates, store_client, role, deadline)?;
                return Ok(false);
            }
            // Keep the final strict coverage predicate, including failures and
            // generation replacement between the admission scan and this seal.
            require_final_process_coverage(&self.witnesses, deadline)?;
            seal = "memory-classes";
            self.memory_classes.recheck(deadline)?;
            seal = "deadline";
            deadline_check(deadline)?;
            Ok(true)
        })();
        if let Err(error) = &result {
            if let Some(process) = pid.and_then(|pid| self.processes.iter()
                .find(|process| process.scope.identity.pid == pid)) {
                report_scope_failure(&self.request.nonce, process.scope.identity.pid,
                    Some(&process.scope), seal, error);
            }
            report_response_failure(&self.request.nonce, seal, pid, error);
        }
        result
    }

    /// Refresh the receipt without consuming the graph. All pinned generations,
    /// positives, failed capabilities and budget counters survive serialization.
    pub fn observation(&mut self, peer: &Peer, deadline: Instant) -> io::Result<&mut protocol::Observation> {
        let mut slots = 0;
        let mut pins = 0;
        let mut objects = 0;
        let mut seen_snapshots = std::collections::BTreeSet::new();
        for process in &self.processes {
            for references in process.references.iter().flatten() {
                objects += references.pins.root().iter().count() + references.pins.cwd().iter().count()
                    + references.pins.exe().iter().count();
                if let Pins::Ordinary(resources) = &references.pins {
                    slots += resources.current_descriptor_count();
                    let descriptor_pins = resources.unique_descriptor_pin_count(&mut seen_snapshots);
                    pins += descriptor_pins;
                    objects += descriptor_pins + resources.unique_mapping_pin_count(&mut seen_snapshots)
                        + resources.closing_context_pin_count();
                }
                else {
                    objects += references.pins.descriptors().len() + references.pins.mappings().len();
                }
            }
        }
        deadline_check(deadline)?;
        use std::io::Write as _;
        self.observation.receipt.clear();
        write!(&mut self.observation.receipt,
            "all-uid-all-task-root-scoped-census-v1 processes={} tasks={} self_role=immutable-server-bootstrap self_tgid={} self_start={} peer_tgid={} peer_start={}\n",
            self.observation.process_count, self.observation.task_count,
            self.management_pid, client::process(self.management_pid)?.start,
            peer.process.pid, peer.process.start)?;
        if let Some(runtime) = &self.runtime { self.observation.receipt.extend_from_slice(runtime.receipt()); }
        writeln!(&mut self.observation.receipt, "reconciled_processes={} reconciled_tasks={}",
            self.observation.process_count, self.observation.task_count)?;
        writeln!(&mut self.observation.receipt,
            "retained_objects={} ordinary_sealed_descriptor_slots={} ordinary_retained_descriptor_pins={}",
            objects, slots, pins)?;
        let closed_start = self.observation.receipt.len();
        let mut closed = 0;
        let mut remaining = 64;
        let mut seen_closed = std::collections::BTreeSet::new();
        for process in &self.processes {
            for references in process.references.iter().flatten() {
                if let Pins::Ordinary(resources) = &references.pins {
                    closed += resources.write_closed_descriptor_receipt(
                        &mut seen_closed, &mut self.observation.receipt, &mut remaining, deadline)?;
                }
            }
        }
        writeln!(&mut self.observation.receipt,
            "closed_descriptor_observations={closed} emitted={} truncated={}",
            64 - remaining, closed > 64)?;
        if self.observation.receipt.len() - closed_start > 8192 {
            return Err(io::Error::other("closed descriptor receipt capacity"));
        }
        Ok(&mut self.observation)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_debug_hex_preserves_records_as_one_field() {
        let records = (1usize, 4usize, 2usize, 8usize, [(3u32, false)]);
        let encoded = format!("{}", DiagnosticDebugHex(&records));
        let expected = format!("{records:?}").bytes()
            .map(|byte| format!("{byte:02x}")).collect::<String>();
        assert_eq!(encoded, expected);
        assert!(encoded.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(format!("{}", DiagnosticDebugHex(())), "2829");
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum ResponseCase {
        CleanProcess, HolderProcess, ProcessChurn,
        CleanTask, PrivateTaskHolder, SharedTaskChurn, FiveSharedBatches,
        PrivateFiles, PrivateFs, PrivateFilesHolder, PrivateFsHolder,
        PrivateFilesChurn, PrivateFsChurn, BirthAndDeparture,
    }

    /// Real owned-process cohort, not a replacement for the host bootstrap or
    /// all-host integration window. The exact production admission/capture and
    /// fixed-point driver run here; no process state or resource is mocked.
    fn native_response_fixed_point(case: ResponseCase) {
        let positive = matches!(case, ResponseCase::HolderProcess | ResponseCase::PrivateTaskHolder
            | ResponseCase::PrivateFilesHolder | ResponseCase::PrivateFsHolder);
        let churn = matches!(case, ResponseCase::ProcessChurn | ResponseCase::SharedTaskChurn
            | ResponseCase::PrivateFilesChurn | ResponseCase::PrivateFsChurn);
        let threads = !matches!(case, ResponseCase::CleanProcess | ResponseCase::HolderProcess | ResponseCase::ProcessChurn);
        let birth_batches = if case == ResponseCase::FiveSharedBatches { 5 } else { 1 };
        let ordinary = matches!(case, ResponseCase::PrivateTaskHolder
            | ResponseCase::PrivateFiles | ResponseCase::PrivateFs
            | ResponseCase::PrivateFilesHolder | ResponseCase::PrivateFsHolder
            | ResponseCase::PrivateFilesChurn | ResponseCase::PrivateFsChurn
            | ResponseCase::BirthAndDeparture);
        use std::io::{BufRead, Write};
        use std::process::{Child, ChildStdin, Command, Stdio};
        use super::super::candidates::owned_kernel_test_support::fixture_set;
        struct Owned { child: Child, input: Option<ChildStdin> }
        impl Drop for Owned {
            fn drop(&mut self) {
                self.input.take();
                let _ = self.child.wait();
            }
        }
        struct Directory(std::path::PathBuf);
        impl Drop for Directory {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        let root_path = std::env::temp_dir().join(format!("holder-response-fixed-{}-{case:?}",
            std::process::id()));
        std::fs::create_dir(&root_path).unwrap();
        let root = Directory(root_path);
        let candidate = root.0.join("candidate");
        std::fs::create_dir(&candidate).unwrap();
        let payload = if positive { candidate.join("payload") } else { root.0.join("outside") };
        std::fs::write(&payload, [0u8; 4096]).unwrap();
        let candidates = fixture_set(std::slice::from_ref(&candidate));
        let request = protocol::Request { version: 2, nonce: "00000000000000000000000000000000".into(),
            kind: protocol::Kind::Worktree, paths: vec![candidate.clone()], store: None };
        let survey = RefCell::new(ProcessSurvey::new(&request.nonce));
        let object_count = std::rc::Rc::new(Cell::new(0));
        let mut census = Census { runtime: None, processes: Vec::new(), witnesses: Vec::new(),
            deferred_exits: Vec::new(),
            memory_classes: MemoryClasses::with_budget(std::rc::Rc::clone(&object_count), OBJECT_LIMIT),
            seen: Default::default(), total_tasks: 0, reference_count: 0,
            scope_frozen: false, management_pid: 0, request: &request, aliases: AliasSeal::default(),
            object_count: std::rc::Rc::clone(&object_count), survey: &survey,
            observation: protocol::Observation { complete: true, process_count: 0, task_count: 0,
                receipt: Vec::new(), roots: vec![RootEvidence { path: candidate,
                    identity: Some(candidates.get(0).identity.clone()), complete: true,
                    status: Status::NoCurrentReference, references_complete: true,
                    references: Vec::new(), unknown_reasons: Vec::new() }] } };
        let executable = std::env::var_os("HOLDER_MEMORY_FIXTURE")
            .or_else(|| option_env!("HOLDER_MEMORY_FIXTURE").map(std::ffi::OsString::from))
            .expect("provide the packaged native memory fixture in HOLDER_MEMORY_FIXTURE");
        let lifetime = if churn && !threads { std::time::Duration::from_millis(350) }
            else { std::time::Duration::from_secs(15) };
        let started = Instant::now();
        let deadline = started + lifetime;
        let mut owners = Vec::new();
        let mut rounds = 0;
        let mut prior_objects = 0;
        let mut thread_output = None;
        if threads {
            let mode = match case {
                ResponseCase::PrivateTaskHolder => "late-holder-threads",
                ResponseCase::PrivateFiles | ResponseCase::PrivateFilesChurn => "late-files-threads",
                ResponseCase::PrivateFs | ResponseCase::PrivateFsChurn => "late-fs-threads",
                ResponseCase::PrivateFilesHolder => "late-files-holder-threads",
                ResponseCase::PrivateFsHolder => "late-fs-holder-threads",
                _ => "late-threads",
            };
            let mut child = Command::new(&executable).arg(mode)
                .arg(if positive { request.paths[0].as_path() } else { payload.as_path() })
                .current_dir("/").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            let mut output = std::io::BufReader::new(child.stdout.take().unwrap());
            let mut ready = String::new();
            output.read_line(&mut ready).unwrap();
            assert_eq!(ready, "EXECUTED\n");
            let pid = child.id();
            owners.push(Owned { input: child.stdin.take(), child });
            thread_output = Some(output);
            census.capture_processes(vec![pid], &candidates, None, deadline).unwrap();
            assert!(survey.borrow().failed.is_empty());
            assert_eq!(census.processes[0].scope.tasks.len(), 1, "capture before the genuine task birth");
            candidates.freeze_scope_devices(deadline).unwrap();
            census.scope_frozen = true;
            if case == ResponseCase::BirthAndDeparture {
                owners[0].input.as_mut().unwrap().write_all(b"b").unwrap();
                let mut ready = String::new();
                thread_output.as_mut().unwrap().read_line(&mut ready).unwrap();
                assert_eq!(ready, "THREAD\n");
                census.capture_response_tasks(0, &candidates, None, deadline).unwrap();
                assert_eq!(census.processes[0].scope.membership_round_counts(), (0, 1));
                owners[0].input.as_mut().unwrap().write_all(b"d").unwrap();
                ready.clear();
                thread_output.as_mut().unwrap().read_line(&mut ready).unwrap();
                assert_eq!(ready, "DEPARTED\n");
            }
        }
        let outcome = super::super::response_fixed_point(deadline, || {
            if rounds < birth_batches || churn {
                if threads {
                    owners[0].input.as_mut().unwrap().write_all(b"b")?;
                    let mut ready = String::new();
                    thread_output.as_mut().unwrap().read_line(&mut ready)?;
                    assert_eq!(ready, "THREAD\n");
                } else {
                    // This process is genuinely absent from the previous witness
                    // set. Exec has completed before its native admission starts.
                    let mut child = Command::new(&executable).arg("foreign-exec").arg(&payload)
                        .current_dir(if positive { request.paths[0].as_path() } else { std::path::Path::new("/") })
                        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
                    let mut ready = String::new();
                    std::io::BufReader::new(child.stdout.take().unwrap()).read_line(&mut ready)?;
                    assert_eq!(ready, "EXECUTED\n");
                    owners.push(Owned { input: child.stdin.take(), child });
                }
            }
            if threads {
                let checked = census.processes[0].recheck(&candidates, census.runtime.as_ref(),
                    &request, None, &object_count, deadline);
                match checked {
                    Err(error) if task_membership_changed(&error) => {
                        let prior_tasks = census.total_tasks;
                        let prior_pins = object_count.get();
                        census.capture_response_tasks(0, &candidates, None, deadline)?;
                        assert_eq!(census.total_tasks, prior_tasks + 1);
                        assert_eq!(census.processes[0].references.len(), census.processes[0].scope.tasks.len());
                        assert!(object_count.get() > prior_pins, "new task roots consume the original budget");
                        assert!(std::rc::Rc::ptr_eq(&object_count, &census.object_count));
                        census.processes[0].recheck(&candidates, census.runtime.as_ref(),
                            &request, None, &object_count, deadline)?;
                        census.processes[0].recheck_mounts(&candidates, deadline)?;
                        census.recheck_aliases(deadline)?;
                        census.memory_classes.recheck(deadline)?;
                        let captured = census.processes[0].references.last().unwrap().as_ref()
                            .expect("the live newly born task must have actual captured resources");
                        assert!(captured.pins.root().is_some() && captured.pins.cwd().is_some()
                            && captured.pins.exe().is_some() && !captured.pins.descriptors().is_empty(),
                            "prove the new task's actual resources, not an assumed files-class partition");
                        rounds += 1;
                        return Ok(None);
                    }
                    result => result?,
                }
            }
            let pending = pending_processes(&census.witnesses, &survey.borrow().failed,
                owners.iter().map(|owner| owner.child.id()), deadline)?;
            if !pending.is_empty() {
                census.capture_processes(pending, &candidates, None, deadline)?;
                deadline_check(deadline)?;
                assert!(survey.borrow().failed.is_empty(), "native full capture failed");
                if !census.scope_frozen {
                    candidates.freeze_scope_devices(deadline)?;
                    census.scope_frozen = true;
                }
                for process in &census.processes {
                    process.recheck(&candidates, census.runtime.as_ref(), &request, None,
                        &object_count, deadline)?;
                    process.recheck_mounts(&candidates, deadline)?;
                }
                census.recheck_aliases(deadline)?;
                census.memory_classes.recheck(deadline)?;
                assert!(std::rc::Rc::ptr_eq(&object_count, &census.object_count));
                assert!(object_count.get() >= prior_objects && object_count.get() > 0);
                prior_objects = object_count.get();
                rounds += 1;
                return Ok(None);
            }
            assert_eq!(rounds, birth_batches);
            assert_eq!(census.processes.len(), owners.len());
            assert_eq!(census.observation.process_count as usize, owners.len());
            assert!(census.observation.complete && !survey.borrow().incomplete());
            let held = census.observation.roots[0].references.iter()
                .any(|reference| reference.effect == ReferenceEffect::InUse);
            assert_eq!(held, positive, "late traversable holder must never become an absence");
            if !threads {
                assert_eq!(census.observation.roots[0].references.iter()
                    .any(|reference| reference.effect == ReferenceEffect::RetainedBytes), positive,
                    "the mapped file must independently remain retained-byte evidence");
            }
            assert_eq!(census.reference_count != 0, positive);
            if threads {
                assert_eq!(census.processes[0].scope.membership_round_counts(),
                    if ordinary { (birth_batches, usize::from(case == ResponseCase::BirthAndDeparture)) }
                    else { (0, birth_batches) });
            }
            Ok(Some(!held))
        });
        if churn && threads {
            assert!(task_membership_changed(&outcome.unwrap_err()),
                "endless task births must HOLD at an explicitly bounded cumulative allowance");
            let cap = if ordinary { 3 } else { 16 };
            assert_eq!(rounds, cap, "neither allowance restarts between response rounds");
            assert_eq!(census.processes[0].scope.membership_round_counts(),
                if ordinary { (3, 0) } else { (0, 16) });
            assert_eq!(owners.len(), 1, "one already captured TGID throughout");
        } else if churn {
            assert!(outcome.is_err(), "endless births must HOLD rather than return an absence");
            deadline_check(deadline).expect_err("the original budget must actually be exhausted");
            assert!(rounds > 0 && !owners.is_empty());
            assert!(started.elapsed() < std::time::Duration::from_secs(5),
                "the original deadline must not restart on each arrival");
        } else {
            assert_eq!(outcome.unwrap(), !positive);
        }
    }

    #[test]
    #[ignore = "isolated root Linux with native process scope visibility; owned cohort only"]
    fn actual_response_fixed_point_captures_late_clean_process() {
        native_response_fixed_point(ResponseCase::CleanProcess);
    }

    #[test]
    #[ignore = "isolated root Linux with native process scope visibility; owned cohort only"]
    fn actual_response_fixed_point_captures_late_holder() {
        native_response_fixed_point(ResponseCase::HolderProcess);
    }

    #[test]
    #[ignore = "isolated root Linux with native process scope visibility; bounded owned churn"]
    fn actual_response_fixed_point_churn_keeps_original_budget() {
        native_response_fixed_point(ResponseCase::ProcessChurn);
    }

    #[test]
    #[ignore = "isolated root Linux with real late pthread and native shared-table proofs"]
    fn actual_response_fixed_point_captures_late_clean_task() {
        native_response_fixed_point(ResponseCase::CleanTask);
    }

    #[test]
    #[ignore = "isolated root Linux with a real late task's private candidate files/fs contexts"]
    fn actual_response_fixed_point_captures_late_private_task_holder() {
        native_response_fixed_point(ResponseCase::PrivateTaskHolder);
    }

    #[test]
    #[ignore = "isolated root Linux with bounded real late-task churn"]
    fn actual_response_fixed_point_task_churn_keeps_original_budget() {
        native_response_fixed_point(ResponseCase::SharedTaskChurn);
    }

    #[test]
    #[ignore = "isolated root Linux: five genuinely shared births, full native captures and original task/object charging"]
    fn actual_shared_membership_five_batches_converge_with_full_capture() {
        native_response_fixed_point(ResponseCase::FiveSharedBatches);
    }

    #[test]
    #[ignore = "isolated root Linux: actual unshare(CLONE_FILES), independent capture and ordinary charge"]
    fn actual_shared_membership_private_files_charge_ordinary_round() {
        native_response_fixed_point(ResponseCase::PrivateFiles);
    }

    #[test]
    #[ignore = "isolated root Linux: actual unshare(CLONE_FS), independent capture and ordinary charge"]
    fn actual_shared_membership_private_fs_charge_ordinary_round() {
        native_response_fixed_point(ResponseCase::PrivateFs);
    }

    #[test]
    #[ignore = "isolated root Linux: private files_struct holds a real candidate directory"]
    fn actual_shared_membership_private_files_holder_remains_positive() {
        native_response_fixed_point(ResponseCase::PrivateFilesHolder);
    }

    #[test]
    #[ignore = "isolated root Linux: private fs_struct cwd holds a real candidate directory"]
    fn actual_shared_membership_private_fs_holder_remains_positive() {
        native_response_fixed_point(ResponseCase::PrivateFsHolder);
    }

    #[test]
    #[ignore = "isolated root Linux: endless unshared files tables retain the original three-round cap"]
    fn actual_shared_membership_private_files_churn_holds_at_three() {
        native_response_fixed_point(ResponseCase::PrivateFilesChurn);
    }

    #[test]
    #[ignore = "isolated root Linux: endless unshared fs contexts retain the original three-round cap"]
    fn actual_shared_membership_private_fs_churn_holds_at_three() {
        native_response_fixed_point(ResponseCase::PrivateFsChurn);
    }

    #[test]
    #[ignore = "isolated root Linux: actual task departure plus a new shared birth is not an exempt round"]
    fn actual_shared_membership_departure_and_birth_charge_ordinary_round() {
        native_response_fixed_point(ResponseCase::BirthAndDeparture);
    }

    #[test]
    fn process_failure_error_details_are_bounded_and_keep_first_failure_and_cap() {
        let mut survey = ProcessSurvey::new("00000000000000000000000000000000");
        let error = io::Error::other("x".repeat(513));
        survey.fail(1, None, "resources", &error, NativeStatus::Unknown, NativeStatus::Unknown);
        assert_eq!(survey.failures[0].error, vec![b'x'; 512]);
        assert!(survey.failures[0].error_truncated);
        assert_eq!(survey.failures[0].reason, "unqualified");
        survey.fail(1, None, "closure", &io::Error::other("replacement"),
            NativeStatus::Positive, NativeStatus::Unknown);
        assert_eq!(survey.failures[0].error, vec![b'x'; 512], "retain the first failure detail");
        assert_eq!(survey.failures[0].cwd.text(), "positive");
        for pid in 2..=65 {
            survey.fail(pid, None, "resources", &io::Error::other("short"),
                NativeStatus::Unknown, NativeStatus::Unknown);
        }
        assert_eq!(survey.failures.len(), FAILURE_LOG_LIMIT);
        assert_eq!(survey.failed.len(), 65);
        assert!(survey.truncated && survey.incomplete());
        assert_eq!(survey.failures[1].error, b"short");
        assert!(!survey.failures[1].error_truncated);
        assert_eq!(DiagnosticHex(&[0, b'\n', 255]).to_string(), "000aff");
    }

    #[test]
    fn selection_arrival_metrics_count_beyond_log_cap_and_preserve_veto() {
        let mut survey = ProcessSurvey::new("00000000000000000000000000000000");
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        let error = PendingSelection::capture(&[], (0..65).map(|offset| u32::MAX - offset),
            &mut survey, deadline).and_then(|selection| selection.seal(&mut survey, &mut Vec::new(), deadline)).err().unwrap();
        assert_eq!(error.to_string(), "new live process not captured");
        let metrics = survey.late_arrivals.unwrap();
        assert_eq!((metrics.count, metrics.logged, metrics.complete), (65, FAILURE_LOG_LIMIT, true));
        assert_eq!(metrics.unproven, 65, "non-ESRCH acquisition errors remain UNKNOWN");
        assert_eq!(metrics.departed, 0);
        assert_eq!(DiagnosticGeneration(None).to_string(),
            "identity=unknown start=unknown ppid_at_first_read=unknown comm_hex=unknown");
        assert!(PendingSelection::capture(&[], [], &mut survey, deadline)
            .and_then(|selection| selection.seal(&mut survey, &mut Vec::new(), deadline)).is_ok());
        assert_eq!(survey.late_arrivals.unwrap().count, 0);
        assert!(PendingSelection::capture(&[], [u32::MAX], &mut survey, Instant::now()).is_err());
        assert!(!survey.late_arrivals.unwrap().complete);
    }

    #[test]
    #[ignore = "isolated Linux with native process scope visibility"]
    fn actual_multiple_late_arrivals_seal_comm_and_preserve_selection_veto() {
        use std::process::{Child, Command, Stdio};
        struct Owned(Child);
        impl Drop for Owned {
            fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
        }
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        let workers = (0..3).map(|_| Owned(Command::new("sleep").arg("60")
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()))
            .collect::<Vec<_>>();
        let own_pid = std::process::id();
        let witnesses = vec![ProcessWitness::capture(own_pid, deadline).unwrap().unwrap()];
        let mut survey = ProcessSurvey::new("00000000000000000000000000000000");
        let pids = std::iter::once(own_pid).chain(workers.iter().map(|worker| worker.0.id()));
        let error = PendingSelection::capture(&witnesses, pids, &mut survey, deadline)
            .and_then(|selection| selection.seal(&mut survey, &mut Vec::new(), deadline)).err().unwrap();
        assert_eq!(error.to_string(), "new live process not captured");
        let metrics = survey.late_arrivals.unwrap();
        assert_eq!((metrics.count, metrics.logged, metrics.complete), (3, 3, true));
        let arrival_pid = workers[0].0.id();
        let arrival_witness = ProcessWitness::capture(arrival_pid, deadline).unwrap().unwrap();
        let metadata = arrival_metadata(&arrival_witness, deadline).unwrap();
        assert_eq!(metadata.start, client::process(arrival_pid).unwrap().start);
        assert_eq!(metadata.parent, own_pid, "parent is taken from the first sealed stat read");
        assert!(!metadata.comm.is_empty() && metadata.comm.len() <= 256);
        assert!(PendingSelection::capture(&witnesses, [own_pid], &mut survey, deadline)
            .and_then(|selection| selection.seal(&mut survey, &mut Vec::new(), deadline)).is_ok());
    }

    #[test]
    #[ignore = "isolated root Linux with native process pidfds; owned children; serial"]
    fn actual_admission_batch_pins_later_departures_before_resource_capture() {
        use std::io::BufRead;
        use std::process::{Child, Command, Stdio};
        struct Owned(Child);
        impl Drop for Owned {
            fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
        }
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        let mut workers = (0..2).map(|_| Owned(Command::new("sh")
            .args(["-c", "printf 'ready\\n'; read -r token"])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .spawn().unwrap())).collect::<Vec<_>>();
        // A real readiness handshake finishes loader FD churn before resource
        // capture; production membership-change vetoes are not retried or waived.
        for worker in &mut workers {
            let mut ready = String::new();
            std::io::BufReader::new(worker.0.stdout.take().unwrap())
                .read_line(&mut ready).unwrap();
            assert_eq!(ready, "ready\n");
        }
        let pids = [workers[0].0.id(), workers[1].0.id(), u32::MAX];
        let mut witnesses = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        let mut survey = ProcessSurvey::new("00000000000000000000000000000000");
        let admitted = pin_process_batch(pids, &mut witnesses, &mut seen, &mut survey, deadline);
        assert_eq!(admitted, 0..2);
        assert_eq!(survey.discovered, Some(3));
        assert!(survey.failed.contains(&u32::MAX), "invalid acquisition is not an ESRCH absence proof");
        workers[1].0.kill().unwrap();
        workers[1].0.wait().unwrap();
        let first = witnesses[0].discover(deadline).unwrap();
        assert!(first.collect_resources(0, deadline, None).unwrap().is_some());
        assert!(witnesses[1].departed_without_replacement(deadline).unwrap(),
            "later batch member's native departure survives earlier resource capture");
    }

    #[test]
    #[ignore = "isolated Linux with native process pidfds; owned child; serial"]
    fn actual_late_arrival_departure_requires_native_evidence() {
        use std::process::{Child, Command, Stdio};
        struct Owned(Child);
        impl Drop for Owned {
            fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
        }
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        let mut worker = Owned(Command::new("sleep").arg("60").stdin(Stdio::null())
            .stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        let pid = worker.0.id();
        let mut survey = ProcessSurvey::new("00000000000000000000000000000000");
        let selection = PendingSelection::capture(&[], [pid], &mut survey, deadline).unwrap();
        assert!(!selection.witnesses[0].pinned().unwrap().terminated().unwrap());
        // Real exit occurs after first-sighting capture and before final seal.
        // No timer, fake lifecycle observation or cap extension is used.
        worker.0.kill().unwrap();
        while !selection.witnesses[0].pinned().unwrap().terminated().unwrap() {
            assert!(Instant::now() < deadline, "owned child never became exit-ready");
            std::thread::yield_now();
        }
        let mut retained = Vec::new();
        let metrics = selection.seal(&mut survey, &mut retained, deadline).unwrap();
        assert_eq!(retained.len(), 1);
        assert!(retained[0].terminated().unwrap());
        assert!(retained[0].covers_current(deadline).unwrap(),
            "unreaped departed generation must remain covered by the final proc seal");
        worker.0.wait().unwrap();
        assert_eq!((metrics.count, metrics.departed, metrics.unproven), (1, 1, 0));
        assert!(metrics.complete);
        let metrics = PendingSelection::capture(&[], [pid], &mut survey, deadline)
            .and_then(|selection| selection.seal(&mut survey, &mut Vec::new(), deadline)).unwrap();
        assert_eq!((metrics.count, metrics.departed, metrics.unproven), (1, 1, 0),
            "native ESRCH plus absent proc is equivalent to witnessed departure under the same model");
    }

    #[test]
    #[ignore = "isolated root Linux with native pidfds; owned child; serial"]
    fn actual_esrch_discharge_keeps_unknown_sticky_and_later_live_arrivals() {
        use std::process::{Child, Command, Stdio};
        struct Owned(Child);
        impl Drop for Owned {
            fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
        }
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        let mut dead = Owned(Command::new("sleep").arg("60").stdin(Stdio::null())
            .stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        let pid = dead.0.id();
        dead.0.kill().unwrap(); dead.0.wait().unwrap();
        assert!(ProcessWitness::capture(pid, deadline).unwrap().is_none());
        let mut survey = ProcessSurvey::new("00000000000000000000000000000000");
        survey.fail(pid, None, "resources", &io::Error::from_raw_os_error(13),
            NativeStatus::Unknown, NativeStatus::Unknown);
        let mut seen = std::collections::BTreeSet::new();
        let mut retained = Vec::new();
        assert_eq!(pin_process_batch([pid], &mut retained, &mut seen, &mut survey, deadline), 0..0);
        assert!(survey.failed.contains(&pid) && !survey.proven.contains(&pid),
            "a later ESRCH proof must not erase an earlier sticky generation failure");
        assert_eq!(survey.failures.len(), 1);
        let mut clean = ProcessSurvey::new("00000000000000000000000000000000");
        let selected = PendingSelection::capture(&[], [pid, u32::MAX], &mut clean, deadline).unwrap();
        assert!(matches!(selected.witnesses[0], SelectionWitness::EsrchAbsent(_)));
        assert!(matches!(selected.witnesses[1], SelectionWitness::Unknown));
        let error = selected.seal(&mut clean, &mut retained, deadline).err().unwrap();
        assert_eq!(error.to_string(), "new live process not captured");
        let metrics = clean.late_arrivals.unwrap();
        assert_eq!((metrics.departed, metrics.unproven), (1, 1),
            "EINVAL/other acquisition errors cannot inherit an ESRCH discharge");

        // The absence proof supplies no retained generation. A later live PID
        // must be rejected by both the selection and final emission boundary.
        let baseline = numbers("/proc", deadline).unwrap().into_iter()
            .filter_map(|pid| ProcessWitness::capture(pid, deadline).unwrap()).collect::<Vec<_>>();
        require_final_process_coverage(&baseline, deadline).unwrap();
        let live = Owned(Command::new("sleep").arg("60").stdin(Stdio::null())
            .stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        let error = PendingSelection::capture(&retained, [live.0.id()], &mut clean, deadline)
            .and_then(|selection| selection.seal(&mut clean, &mut retained, deadline)).err().unwrap();
        assert_eq!(error.to_string(), "new live process not captured");
        let error = require_final_process_coverage(&baseline, deadline).err().unwrap();
        assert_eq!(error.to_string(), format!("new process after final census seal pid={}", live.0.id()));
    }

    #[test]
    #[ignore = "owned private PID namespace with HOLDER_OWNED_PID_NAMESPACE=1; root; serial"]
    fn actual_esrch_departure_cannot_cover_reused_live_pid() {
        use std::process::{Child, Command, Stdio};
        use std::os::unix::fs::MetadataExt;
        assert_eq!(std::env::var("HOLDER_OWNED_PID_NAMESPACE").as_deref(), Ok("1"));
        let namespace = File::open("/proc/self/ns/pid").unwrap();
        // PROC_PID_INIT_INO is the kernel's reserved genuine initial namespace
        // identity, also used by linux::pid_namespace_parent. NS_GET_PARENT on
        // our own non-initial namespace cannot see its ancestor and EPERMs.
        assert_ne!(namespace.metadata().unwrap().ino(), 0xeffffffc,
            "never modify the host's initial PID allocator");
        struct Owned(Child);
        impl Drop for Owned {
            fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
        }
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        let baseline = numbers("/proc", deadline).unwrap().into_iter()
            .map(|pid| ProcessWitness::capture(pid, deadline).unwrap().unwrap()).collect::<Vec<_>>();
        let mut old = Owned(Command::new("sleep").arg("60").stdin(Stdio::null())
            .stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        let pid = old.0.id();
        old.0.kill().unwrap(); old.0.wait().unwrap();
        let mut survey = ProcessSurvey::new("00000000000000000000000000000000");
        let selected = PendingSelection::capture(&baseline, [pid], &mut survey, deadline).unwrap();
        assert!(matches!(selected.witnesses[0], SelectionWitness::EsrchAbsent(value) if value == pid));
        // This sysctl is per PID namespace. The native non-initial identity
        // check above and isolated fixture marker are mandatory before writing.
        std::fs::write("/proc/sys/kernel/ns_last_pid", pid.checked_sub(1).unwrap().to_string()).unwrap();
        let replacement = Owned(Command::new("sleep").arg("60").stdin(Stdio::null())
            .stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        assert_eq!(replacement.0.id(), pid, "fixture must exercise real kernel PID reuse");
        let mut retained = Vec::new();
        let error = selected.seal(&mut survey, &mut retained, deadline).err().unwrap();
        assert_eq!(error.to_string(), "new live process not captured");
        assert!(retained.is_empty(), "old absence cannot become replacement coverage");
        let metrics = survey.late_arrivals.unwrap();
        assert_eq!((metrics.departed, metrics.unproven), (0, 1));
        assert_eq!(require_final_process_coverage(&baseline, deadline).err().unwrap().to_string(),
            format!("new process after final census seal pid={pid}"));
    }

    #[test]
    #[ignore = "isolated root Linux, native temp filesystem, KCMP_FILES/VM/FS and mount namespaces; HOLDER_MEMORY_FIXTURE; serial"]
    fn actual_shared_descriptor_batches_keep_mount_views_and_positive_veto() {
        use std::io::{BufRead, Write};
        use std::os::unix::fs::MetadataExt;
        use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
        use std::rc::Rc;
        use super::super::candidates::owned_kernel_test_support::{descriptor_proof_work, fixture_set};
        struct Owned {
            child: Child, input: Option<ChildStdin>,
            output: std::io::BufReader<ChildStdout>, root: std::path::PathBuf,
        }
        impl Drop for Owned {
            fn drop(&mut self) {
                self.input.take();
                let _ = self.child.wait();
                let _ = std::fs::remove_dir_all(&self.root);
            }
        }
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let executable = std::env::var_os("HOLDER_MEMORY_FIXTURE")
            .or_else(|| option_env!("HOLDER_MEMORY_FIXTURE").map(std::ffi::OsString::from))
            .expect("provide the packaged native memory fixture in HOLDER_MEMORY_FIXTURE");
        for (mode, tasks, contexts, regular_fds, positive) in [
            ("fd-threads", 129usize, 1usize, 64usize, false),
            ("split-mount-fd-threads", 9, 2, 64, false),
            ("split-mount-single-fd-threads", 9, 2, 1, true),
        ] {
            let root = std::env::temp_dir().join(format!("holder-descriptor-batch-{}-{}",
                std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
            std::fs::create_dir(&root).unwrap();
            let candidate = root.join("candidate");
            std::fs::create_dir(&candidate).unwrap();
            let payload = if positive { candidate.join("payload") } else { root.join("outside") };
            std::fs::write(&payload, [0u8; 4096]).unwrap();
            let payload_metadata = std::fs::metadata(&payload).unwrap();
            let payload_identity = (payload_metadata.dev(), payload_metadata.ino());
            let mut child = Command::new(&executable).arg(mode).arg(&payload)
                .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            let input = child.stdin.take();
            let output = std::io::BufReader::new(child.stdout.take().unwrap());
            let mut owner = Owned { child, input, output, root };
            let mut ready = String::new();
            assert_ne!(owner.output.read_line(&mut ready).unwrap(), 0);
            let ready = ready.split_whitespace().collect::<Vec<_>>();
            assert_eq!(ready.len(), 3);
            assert_eq!(ready[0], "READY");
            assert_eq!(ready[1].parse::<u32>().unwrap(), owner.child.id());
            let last_tid = ready[2].parse::<u32>().unwrap();
            assert!(linux::same_task_descriptor_table(owner.child.id(), last_tid).unwrap());
            let leader_mount = std::fs::metadata(format!("/proc/{}/ns/mnt", owner.child.id())).unwrap().ino();
            let thread_mount = std::fs::metadata(format!("/proc/{last_tid}/ns/mnt")).unwrap().ino();
            assert_eq!(leader_mount == thread_mount, contexts == 1,
                "the split case must really unshare CLONE_NEWNS, not only a Rust view label");
            let deadline = Instant::now() + std::time::Duration::from_secs(30);
            let count = Rc::new(Cell::new(0));
            let mut scope = ProcessScope::discover(owner.child.id(), deadline).unwrap();
            scope.use_memory_classes(MemoryClasses::with_budget(Rc::clone(&count), OBJECT_LIMIT)).unwrap();
            assert_eq!(scope.tasks.len(), tasks);
            let candidates = fixture_set(std::slice::from_ref(&candidate));
            // Leave an interrupted leader-owned collection slot before selecting
            // the real split fs/mount task. Its positive cannot borrow that view.
            if contexts > 1 {
                let leader = scope.tasks.iter().find(|task| task.identity.pid == owner.child.id()).unwrap();
                let selected = scope.tasks.iter().find(|task| task.identity.pid == last_tid).unwrap();
                let held = File::open(&payload).unwrap();
                candidates.matches(&held, &leader.scope, ReferenceKind::Fd, deadline).unwrap();
                let outcome = candidates.matches(&held, &selected.scope, ReferenceKind::Fd, deadline).unwrap();
                assert_eq!(outcome.require_native_negative().is_err(), positive);
            }
            let request = protocol::Request { version: 2, nonce: "00000000000000000000000000000000".into(),
                kind: protocol::Kind::Worktree, paths: vec![candidate.clone()], store: None };
            let mut observation = protocol::Observation { complete: true, process_count: 1,
                task_count: u32::try_from(tasks).unwrap(), receipt: Vec::new(),
                roots: vec![RootEvidence { path: candidate, identity: Some(candidates.get(0).identity.clone()),
                    complete: true, status: Status::NoCurrentReference, references_complete: true,
                    references: Vec::new(), unknown_reasons: Vec::new() }] };
            let mut observed = ObservedProcess { scope, references: Vec::new(), witness_index: 0 };
            let (mut runtime, mut total_references, mut aliases, mut total_tasks) =
                (None, 0, AliasSeal::default(), tasks);
            observed.capture_pending(&request, &candidates, None, false, &mut runtime,
                &mut observation, &mut total_references, &mut aliases, &count, &mut total_tasks,
                false, deadline).unwrap();
            assert!(runtime.is_none());
            let initial = observed.references.iter().flatten().next().unwrap();
            let Pins::Ordinary(initial) = &initial.pins else { unreachable!() };
            let fd_count = initial.descriptors.len();
            assert_eq!(initial.descriptors.iter().filter(|(_, held)|
                held.identity == payload_identity).count(), regular_fds);
            for references in observed.references.iter().flatten() {
                let Pins::Ordinary(pins) = &references.pins else { unreachable!() };
                assert!(Rc::ptr_eq(&initial.descriptors, &pins.descriptors),
                    "all threads must retain the same real KCMP_FILES snapshot");
            }
            if positive {
                let tids = observation.roots[0].references.iter()
                    .filter(|reference| reference.reference == ReferenceKind::Fd)
                    .map(|reference| reference.tid).collect::<std::collections::BTreeSet<_>>();
                assert_eq!(tids.len(), tasks, "sharing must not collapse logical positive task effects");
                // The last (split-namespace) task contributed the latest
                // ledger revision. Its initial positive must remain a veto
                // even when the raw repair callback hits that exact cache.
                let index = observed.scope.task_index(last_tid).unwrap();
                let references = observed.references[index].as_ref().unwrap();
                let Pins::Ordinary(pins) = &references.pins else { unreachable!() };
                descriptor_proof_work(true);
                let mut proof = CandidateNegativeProof { candidates: &candidates, object_count: &count,
                    process: &observed.scope,
                    coverage: ProofCoverage::Retained { references: &observed.references },
                    collecting: true, deadline };
                let error = proof.descriptors(&observed.scope.tasks[index], pins, &pins.descriptors, false).unwrap_err();
                assert!(error.to_string().contains("lacks native negative proof"));
                assert_eq!(descriptor_proof_work(false), (0, 0), "the retained positive must veto on a real cache hit");
            } else {
                candidates.begin_mapping_proof_phase();
                descriptor_proof_work(true);
                let mut proof = CandidateNegativeProof { candidates: &candidates, object_count: &count,
                    process: &observed.scope,
                    coverage: ProofCoverage::Retained { references: &observed.references },
                    collecting: true, deadline };
                for (index, references) in observed.references.iter().enumerate() {
                    let references = references.as_ref().unwrap();
                    let Pins::Ordinary(pins) = &references.pins else { unreachable!() };
                    proof.descriptors(&observed.scope.tasks[index], pins, &pins.descriptors, false).unwrap();
                }
                assert_eq!(descriptor_proof_work(false), (contexts, contexts * fd_count),
                    "native FD work must scale with qualified views, not task aliases");
                candidates.freeze_scope_devices(deadline).unwrap();
                candidates.begin_mapping_proof_phase();
                descriptor_proof_work(true);
                observed.recheck(&candidates, None, &request, None, &count, deadline).unwrap();
                assert_eq!(descriptor_proof_work(false), (contexts, contexts * fd_count),
                    "logical final closure must use fresh phase-qualified vectors with the same view split");
                assert!(observation.roots[0].references.is_empty());
            }
            // Drive an actual shared FD disappearance through the production
            // descriptor close/repair/witness route, not just the callback.
            if !positive { candidates.begin_mapping_proof_phase(); }
            descriptor_proof_work(true);
            NATIVE_DESCRIPTOR_BATCHES.with(|batches| batches.set(0));
            NATIVE_DESCRIPTOR_WITNESSES.with(|witnesses| witnesses.set(0));
            owner.input.as_mut().unwrap().write_all(b"c").unwrap();
            owner.input.as_mut().unwrap().flush().unwrap();
            let mut ack = String::new();
            assert_ne!(owner.output.read_line(&mut ack).unwrap(), 0);
            assert_eq!(ack.trim(), "CLOSED");
            let closed = observed.close_descriptors(&candidates, &count, true, deadline);
            let (vectors, pins) = descriptor_proof_work(false);
            if positive {
                assert!(NATIVE_DESCRIPTOR_BATCHES.with(Cell::get) > 0
                    || NATIVE_DESCRIPTOR_WITNESSES.with(Cell::get) > 0,
                    "the retained positive must reach a real native FD proof boundary");
                assert!(closed.unwrap_err().to_string().contains("lacks native negative proof"));
                assert!(vectors <= contexts && pins <= contexts * fd_count,
                    "retained positive snapshots veto before collecting a replacement");
            } else {
                assert!(NATIVE_DESCRIPTOR_BATCHES.with(Cell::get) > 0,
                    "successful repair must replay shared snapshots through the real batch override");
                closed.unwrap();
                assert!(vectors > 0 && vectors <= 2 * contexts);
                assert!(pins <= contexts * (2 * fd_count - 1),
                    "initial and replacement FD snapshots have bounded per-view proof work");
                assert!(observation.roots[0].references.is_empty());
            }
            assert!(count.get() <= OBJECT_LIMIT);
        }
    }

    #[test]
    #[ignore = "isolated root Linux, native temp filesystem, KCMP_VM/FS; HOLDER_MEMORY_FIXTURE; serial"]
    fn actual_raw_mapping_repair_proofs_share_context_work_and_keep_positive_veto() {
        use std::io::{BufRead, Write};
        use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
        use std::rc::Rc;
        use super::super::candidates::owned_kernel_test_support::{mapping_proof_work, fixture_set};
        struct Owned {
            child: Child, input: Option<ChildStdin>,
            output: std::io::BufReader<ChildStdout>, root: std::path::PathBuf,
        }
        impl Drop for Owned {
            fn drop(&mut self) {
                self.input.take();
                let _ = self.child.wait();
                let _ = std::fs::remove_dir_all(&self.root);
            }
        }
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let executable = std::env::var_os("HOLDER_MEMORY_FIXTURE")
            .or_else(|| option_env!("HOLDER_MEMORY_FIXTURE").map(std::ffi::OsString::from))
            .expect("provide the packaged native memory fixture in HOLDER_MEMORY_FIXTURE");
        for (mode, tasks, contexts, positive) in [
            ("large-threads", 129usize, 1usize, false),
            ("split-fs-threads", 9, 2, false),
            ("split-fs-threads", 9, 2, true),
        ] {
            let root = std::env::temp_dir().join(format!("holder-raw-map-proof-{}-{}",
                std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
            std::fs::create_dir(&root).unwrap();
            let candidate = root.join("candidate");
            std::fs::create_dir(&candidate).unwrap();
            let mapped = if positive { candidate.join("payload") } else { root.join("outside") };
            std::fs::write(&mapped, [0u8; 4096]).unwrap();
            let mut child = Command::new(&executable).arg(mode).arg(&mapped)
                .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            let input = child.stdin.take();
            let output = std::io::BufReader::new(child.stdout.take().unwrap());
            let mut owner = Owned { child, input, output, root };
            let mut ready = String::new();
            assert_ne!(owner.output.read_line(&mut ready).unwrap(), 0);
            let ready = ready.split_whitespace().collect::<Vec<_>>();
            assert_eq!(ready.len(), 3);
            assert_eq!(ready[0], "READY");
            assert_eq!(ready[1].parse::<u32>().unwrap(), owner.child.id());
            let deadline = Instant::now() + std::time::Duration::from_secs(30);
            let count = Rc::new(Cell::new(0));
            let classes = MemoryClasses::with_budget(Rc::clone(&count), OBJECT_LIMIT);
            let mut scope = ProcessScope::discover(owner.child.id(), deadline).unwrap();
            scope.use_memory_classes(classes).unwrap();
            assert_eq!(scope.tasks.len(), tasks);
            for (index, task) in scope.tasks.iter().enumerate() {
                assert_eq!(scope.task_index(task.identity.pid).unwrap(), index);
            }
            let candidates = fixture_set(std::slice::from_ref(&candidate));
            let request = protocol::Request { version: 2, nonce: "00000000000000000000000000000000".into(),
                kind: protocol::Kind::Worktree, paths: vec![candidate.clone()], store: None };
            let mut observation = protocol::Observation { complete: true, process_count: 1,
                task_count: u32::try_from(tasks).unwrap(),
                receipt: Vec::new(), roots: vec![RootEvidence { path: candidate,
                    identity: Some(candidates.get(0).identity.clone()), complete: true,
                    status: Status::NoCurrentReference, references_complete: true,
                    references: Vec::new(), unknown_reasons: Vec::new() }] };
            let mut observed = ObservedProcess { scope, references: Vec::new(), witness_index: 0 };
            let mut runtime = None;
            let mut references = 0;
            let mut aliases = AliasSeal::default();
            let mut total_tasks = tasks;
            observed.capture_pending(&request, &candidates, None, false, &mut runtime,
                &mut observation, &mut references, &mut aliases, &count, &mut total_tasks,
                false, deadline).unwrap();
            assert!(runtime.is_none(), "the owned fixture must use actual native proofs");
            let initial_maps = observed.references.iter().flatten().find_map(|references|
                match &references.pins { Pins::Ordinary(pins) => Some(pins.mappings.len()), _ => None }).unwrap();
            assert!(initial_maps > 0);
            let before = count.get();
            // Keep initial positive vectors eligible in the veto case: an
            // initial positive must NEVER become a reusable repair negative.
            if !positive { candidates.begin_mapping_proof_phase(); }
            native_proof_work(true);
            mapping_proof_work(true);
            owner.input.as_mut().unwrap().write_all(b"r").unwrap();
            owner.input.as_mut().unwrap().flush().unwrap();
            let mut ack = String::new();
            assert_ne!(owner.output.read_line(&mut ack).unwrap(), 0);
            assert_eq!(ack.trim(), "REMAPPED");
            let closed = observed.close_descriptors(&candidates, &count, true, deadline);
            let (objects, batches, logical_maps) = native_proof_work(false);
            let (vectors, native_maps) = mapping_proof_work(false);
            if positive {
                let error = closed.unwrap_err();
                assert!(error.to_string().contains("lacks native negative proof"));
                assert!(batches > 0, "the real raw mapping repair proof must execute");
                assert_eq!((vectors, native_maps), (0, 0), "the retained positive itself vetoes repair");
                assert_eq!(count.get(), before, "a positive cannot advance to a new repair snapshot");
                assert_eq!(observation.roots[0].references.iter().filter(|reference|
                    reference.reference == ReferenceKind::Map).count(), tasks);
            } else {
                closed.unwrap();
                assert_eq!(objects, 0, "mapping repair must not fall back to per-object callbacks");
                assert!(batches >= tasks && logical_maps > native_maps,
                    "exercise real per-alias raw repair/witness callbacks, not only collection cache hits");
                assert_eq!(vectors, contexts + 1,
                    "one old snapshot proof, then one repaired snapshot proof per native FS context");
                assert!(native_maps <= (contexts + 1) * initial_maps);
                assert!(count.get() > before && count.get() <= OBJECT_LIMIT);
                for references in observed.references.iter().flatten() {
                    let Pins::Ordinary(pins) = &references.pins else { unreachable!() };
                    assert_eq!(pins.mapping_generation(), 1);
                }
            }
            // Exercise the retained process-closing witness boundary after
            // native pidfd-qualified group departure, without live proc reads.
            owner.input.take();
            assert!(owner.child.wait().unwrap().success());
            assert!(observed.scope.terminated().unwrap());
            native_proof_work(true);
            mapping_proof_work(true);
            let index = observed.references.iter().position(Option::is_some).unwrap();
            assert!(observed.scope.task_departed(index, deadline).unwrap());
            let references = observed.references[index].as_ref().unwrap();
            let Pins::Ordinary(pins) = &references.pins else { unreachable!() };
            let mut proof = CandidateNegativeProof { candidates: &candidates, object_count: &count,
                process: &observed.scope,
                coverage: ProofCoverage::Retained { references: &observed.references },
                collecting: true, deadline };
            let result = proof.mappings(&observed.scope.tasks[index], pins, &pins.mappings);
            if positive {
                assert!(result.unwrap_err().to_string().contains("lacks native negative proof"));
            } else { result.unwrap(); }
            let (objects, batches, logical_maps) = native_proof_work(false);
            assert_eq!(batches, 1);
            assert_eq!(logical_maps, initial_maps);
            assert!(objects > 0 && objects <= initial_maps);
            if !positive { assert_eq!(objects, initial_maps); }
            assert_eq!(mapping_proof_work(false), (0, 0), "departed witnesses never require a live context cache");
        }
    }

    #[test]
    fn global_admission_keeps_the_original_deadline_and_cumulative_object_budget() {
        let mut calls = 0;
        let expired = reconcile_additions(Instant::now(), || {
            calls += 1;
            Ok(false)
        }).unwrap_err();
        assert_eq!(expired.kind(), io::ErrorKind::Other);
        assert_eq!(expired.to_string(), "process census deadline");
        assert_eq!(calls, 0, "an expired census cannot start a fresh admission window");

        let count = Cell::new(OBJECT_LIMIT - 5);
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        let exhausted = reconcile_additions(deadline, || {
            calls += 1;
            charge_objects(&count, 1)?;
            Ok(true)
        });
        assert!(exhausted.is_err());
        assert_eq!(calls, 6, "five admissions consume one shared budget, not five fresh budgets");
        assert_eq!(count.get(), OBJECT_LIMIT);
        let overflow = reconcile_additions(deadline, || {
            charge_objects(&count, usize::MAX)?;
            Ok(false)
        });
        assert!(overflow.is_err(), "accounting overflow cannot certify an empty pending set");
        assert_eq!(count.get(), OBJECT_LIMIT);

        // These are global closure failures, never native negative evidence.
        for error in [expired, exhausted.unwrap_err(), overflow.unwrap_err()] {
            let mut survey = ProcessSurvey::new("00000000000000000000000000000000");
            survey.mark_global_failure("global-closing");
            assert!(survey.global_failure && survey.incomplete(), "{error}");
        }
    }

    #[test]
    #[ignore = "requires isolated Linux root with native process scope visibility"]
    fn actual_six_successive_native_admissions_retain_one_graph_without_recapture() {
        use std::process::{Child, Command, Stdio};
        use std::time::Duration;
        struct Owned(Child);
        impl Drop for Owned {
            fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut workers = Vec::new();
        let mut witnesses: Vec<ProcessWitness> = Vec::new();
        let mut scopes = Vec::new();
        let mut generations = std::collections::BTreeSet::new();
        let mut captures = std::collections::BTreeMap::new();
        let mut enumerations = 0;
        reconcile_additions(deadline, || {
            // Each round creates one actual unique process, not a scripted PID
            // or a mock negative. The seventh round is the first empty pending
            // set. Restrict only enumeration to this test's owned processes;
            // every generation is captured and discovered by the real library.
            if workers.len() < 6 {
                workers.push(Owned(Command::new("sleep").arg("60")
                    .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?));
            }
            enumerations += 1;
            let pids = numbers("/proc", deadline)?.into_iter()
                .filter(|pid| workers.iter().any(|worker| worker.0.id() == *pid));
            let pending = pending_processes(&witnesses, &Default::default(), pids, deadline)?;
            if pending.is_empty() { return Ok(false); }
            assert_eq!(pending.len(), 1);
            for pid in pending {
                *captures.entry(pid).or_insert(0) += 1;
                let witness = ProcessWitness::capture(pid, deadline)?
                    .ok_or_else(|| io::Error::other("owned admission vanished"))?;
                let scope = witness.discover(deadline)?;
                assert!(generations.insert((scope.identity.pid, scope.identity.start)));
                scope.recheck(deadline)?;
                witnesses.push(witness);
                scopes.push(scope);
            }
            Ok(true)
        }).unwrap();
        assert_eq!(enumerations, 7);
        assert_eq!(generations.len(), 6);
        assert_eq!(scopes.len(), 6);
        assert_eq!(witnesses.len(), 6);
        assert_eq!(captures.values().sum::<usize>(), 6);
        assert!(captures.values().all(|count| *count == 1),
            "later admissions must not recapture previously covered processes");
        for scope in &scopes { scope.recheck(deadline).unwrap(); }
        workers[0].0.kill().unwrap();
        workers[0].0.wait().unwrap();
        assert!(witnesses[0].terminated().unwrap());
        assert_eq!(witnesses.len(), 6, "closed native witnesses remain retained");
        assert_eq!(scopes.len(), 6, "closure never replaces the retained graph");
        // Membership reconciliation alone grants no root-negative authority.
        // Ordinary resource capture and every final alias/task seal still run
        // in Census; this regression exercises only actual native admissions.
    }

    #[test]
    fn repaired_descriptor_pins_share_the_existing_global_object_bound() {
        let count = Cell::new(OBJECT_LIMIT - 1);
        charge_objects(&count, 1).unwrap();
        assert_eq!(count.get(), OBJECT_LIMIT);
        assert!(charge_objects(&count, 1).is_err());
        assert_eq!(count.get(), OBJECT_LIMIT);
        assert!(charge_objects(&count, usize::MAX).is_err());
        assert_eq!(count.get(), OBJECT_LIMIT);
    }

    fn task() -> TaskScope {
        let pid = std::process::id();
        let scope = File::open("/proc/self").unwrap();
        let mut task = TaskScope::capture(pid, pid, &scope, Instant::now() + std::time::Duration::from_secs(5)).unwrap();
        // Receipt-only data below deliberately differs in every credential;
        // these tests do not query native liveness of the modified metadata.
        task.tgid = 7;
        task.identity = Process { pid: 8, parent: 1, start: 101, state: b'S' };
        task.uids = [9, 10, 11, 12];
        task
    }

    fn observation() -> protocol::Observation {
        protocol::Observation { complete: true, process_count: 1, task_count: 1, receipt: Vec::new(),
            roots: vec![RootEvidence { path: "/candidate".into(), identity: None, complete: true,
                status: Status::NoCurrentReference, references_complete: true,
                references: Vec::new(), unknown_reasons: Vec::new() }] }
    }

    fn matched() -> super::super::candidates::MatchedReference {
        super::super::candidates::MatchedReference { root_index: 0, relative_path: "member".into(),
            identity: ObjectIdentity { dev: 1, ino: 2, mount_id: 3 }, effect: ReferenceEffect::RetainedBytes }
    }

    #[test]
    fn records_actual_task_generation_and_all_credentials() {
        let task = task();
        let leader = Process { pid: 7, parent: 1, start: 100, state: b'Z' };
        let mut result = observation();
        append_matches(&mut result, &[matched()], &leader, &task, ReferenceKind::Map, None, false, &mut 0);
        let reference = &result.roots[0].references[0];
        assert_eq!((reference.tgid, reference.leader_start, reference.tid, reference.task_start), (7, 100, 8, 101));
        assert_eq!(reference.uid, [9, 10, 11, 12]);
        assert_eq!(reference.effect, ReferenceEffect::RetainedBytes);
        assert_eq!(reference.relative_path, "member");
        assert_eq!(reference.fd, None);
        assert!(!reference.leader_fd_alias);
    }

    #[test]
    fn overflow_invalidates_negative_and_exclusivity() {
        let task = task();
        let mut result = observation();
        let mut count = 0;
        for _ in 0..=ROOT_REFERENCE_LIMIT {
            append_matches(&mut result, &[matched()], &task.identity, &task, ReferenceKind::Fd, Some(4), false, &mut count);
        }
        let root = &result.roots[0];
        assert_eq!(root.references.len(), ROOT_REFERENCE_LIMIT);
        assert!(!root.complete && !root.references_complete && !result.complete);
        assert_eq!(root.status, Status::Unknown);
        assert_eq!(root.unknown_reasons, vec![UnknownReason::ReferenceOverflow]);
    }

    #[test]
    fn renamed_member_or_changed_effect_never_closes() {
        let before = MatchOutcome::Native(vec![matched()].into());
        let mut renamed = matched();
        renamed.relative_path = "renamed".into();
        assert!(!same_matches(&before, &MatchOutcome::Native(vec![renamed].into())));
        let mut active = matched();
        active.effect = ReferenceEffect::InUse;
        assert!(!same_matches(&before, &MatchOutcome::Native(vec![active].into())));
        assert!(!same_matches(&before, &MatchOutcome::NeedsProxy));
        assert!(!same_matches(&before, &MatchOutcome::Native(Vec::new().into())));
    }

    #[test]
    fn total_reference_overflow_marks_each_affected_root_unknown() {
        let task = task();
        let mut result = observation();
        let mut total = TOTAL_REFERENCE_LIMIT;
        append_matches(&mut result, &[matched()], &task.identity, &task, ReferenceKind::Fd, Some(5), false, &mut total);
        assert!(result.roots[0].references.is_empty());
        assert!(!result.complete && !result.roots[0].references_complete);
        assert_eq!(result.roots[0].status, Status::Unknown);
    }

    #[test]
    fn zombie_leader_does_not_qualify_live_sibling() {
        let mut leader = task();
        leader.identity.state = b'Z';
        let sibling = task();
        assert!(!whole_group_terminal(&[leader, sibling]));
        assert!(!whole_group_terminal(&[]));
        let mut terminal = task();
        terminal.identity.state = b'X';
        assert!(whole_group_terminal(&[terminal]));
    }

    #[test]
    fn alias_generation_requires_exact_live_identity() {
        let expected = Process { pid: 7, parent: 1, start: 100, state: b'S' };
        for (pid, parent, start, state) in [
            (8, 1, 100, b'S'), (7, 2, 100, b'S'), (7, 1, 101, b'S'),
            (7, 1, 100, b'Z'), (7, 1, 100, b'X'),
        ] {
            assert!(!live_generation(&expected, &Process { pid, parent, start, state }));
        }
        assert!(live_generation(&expected, &Process { pid: 7, parent: 1, start: 100, state: b'R' }));
    }

    #[test]
    fn alias_metadata_never_deduplicates_task_references_or_changes_effects() {
        let task = task();
        let leader = Process { pid: task.tgid, parent: 1, start: 100, state: b'S' };
        let mut result = observation();
        let mut total = 0;
        for proved in [false, true] {
            append_matches(&mut result, &[matched()], &leader, &task, ReferenceKind::Fd,
                Some(4), proved, &mut total);
        }
        assert_eq!(total, 2);
        let references = &result.roots[0].references;
        assert_eq!(references.len(), 2);
        assert!(!references[0].leader_fd_alias);
        assert!(references[1].leader_fd_alias);
        for reference in references {
            assert_eq!(reference.effect, ReferenceEffect::RetainedBytes);
            assert_eq!((reference.tgid, reference.leader_start, reference.tid, reference.task_start),
                (7, 100, 8, 101));
            assert_eq!(reference.fd, Some(4));
        }
        assert!(result.complete && result.roots[0].references_complete);
    }

    #[test]
    #[ignore = "requires privileged Linux pidfd_getfd, PIDFD_THREAD and kcmp qualification lane"]
    fn real_shared_thread_alias_retains_ofd_and_rejects_stale_generation() {
        use std::os::fd::AsRawFd;
        use std::sync::mpsc;
        use std::time::Duration;
        let file = File::open("/dev/null").unwrap();
        let number = u32::try_from(file.as_raw_fd()).unwrap();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (stop_tx, stop_rx) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let path = std::fs::read_link("/proc/thread-self").unwrap();
            let tid: u32 = path.file_name().unwrap().to_str().unwrap().parse().unwrap();
            ready_tx.send(tid).unwrap();
            stop_rx.recv().unwrap();
        });
        let tid = ready_rx.recv().unwrap();
        let pid = std::process::id();
        let scope = File::open(format!("/proc/{pid}")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let task = TaskScope::capture(pid, tid, &scope, deadline).unwrap();
        let leader = client::process(pid).unwrap();
        let held = Held::pin(format!("/proc/{tid}/fd/{number}"), deadline).unwrap();
        let proof = LeaderFdAlias::capture(&leader, &task, number, &held, deadline).unwrap();
        proof.recheck(deadline).unwrap();
        let stale = Process { pid: leader.pid, parent: leader.parent, start: leader.start + 1, state: leader.state };
        assert!(LeaderFdAlias::capture(&stale, &task, number, &held, deadline).is_err());
        stop_tx.send(()).unwrap();
        thread.join().unwrap();
        assert!(proof.recheck(deadline).is_err());
    }

    #[test]
    fn incomplete_native_diagnostics_never_become_negative_or_complete() {
        let mut status = NativeStatus::Negative;
        status.merge(NativeStatus::Unknown);
        status.merge(NativeStatus::Negative);
        assert!(status == NativeStatus::Unknown);
        status.merge(NativeStatus::Positive);
        assert!(status == NativeStatus::Positive);
        let survey = ProcessSurvey::new("00000000000000000000000000000000");
        assert!(survey.incomplete(), "setup failure is not an empty fully surveyed host");
        assert!(survey.discovered.is_none());
    }

    #[test]
    #[ignore = "requires isolated Linux root with native process scope visibility"]
    fn actual_independent_owned_process_failures_aggregate_without_hiding_unvisited() {
        use std::process::{Child, Command, Stdio};
        use std::time::Duration;
        struct Owned(Child);
        impl Drop for Owned {
            fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
        }
        let mut workers = (0..4).map(|_| Owned(Command::new("sleep").arg("60")
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()))
            .collect::<Vec<_>>();
        let deadline = Instant::now() + Duration::from_secs(10);
        let scopes = workers.iter().map(|worker| ProcessScope::discover(worker.0.id(), deadline).unwrap())
            .collect::<Vec<_>>();
        let mut survey = ProcessSurvey::new("00000000000000000000000000000000");
        survey.discovered = Some(scopes.len()); // Fourth owned process intentionally unvisited.
        for index in 0..2 {
            workers[index].0.kill().unwrap();
            workers[index].0.wait().unwrap();
            let failure = scopes[index].recheck(deadline).unwrap_err();
            survey.fail(scopes[index].identity.pid, Some(&scopes[index]), "closure", &failure,
                NativeStatus::Unknown, NativeStatus::Unknown);
            // A second phase failing for the same TGID is not a second process.
            survey.fail(scopes[index].identity.pid, Some(&scopes[index]), "mounts", &failure,
                NativeStatus::Unknown, NativeStatus::Unknown);
        }
        scopes[2].recheck(deadline).unwrap();
        survey.prove(scopes[2].identity.pid);
        assert_eq!(survey.visited.len(), 3);
        assert_eq!(survey.proven.len(), 1);
        assert_eq!(survey.failed.len(), 2);
        assert_eq!(survey.discovered.unwrap() - survey.visited.len(), 1);
        assert!(survey.incomplete());
        assert!(!survey.truncated);
    }

    #[test]
    fn deferred_departure_admits_only_typed_lifecycle_errors() {
        for errno in [2, 3] {
            assert!(DeferredExit::new(1, 0, None, &io::Error::from_raw_os_error(errno)).is_some());
        }
        for errno in [1, 4, 13, 95, 110] {
            assert!(DeferredExit::new(1, 0, None, &io::Error::from_raw_os_error(errno)).is_none());
        }
        assert!(DeferredExit::new(1, 0, None, &io::Error::other("candidate positive")).is_none());
        assert!(DeferredExit::new(1, 0, None, &io::Error::other("unsupported path-bearing kernel object")).is_none());
    }

    #[test]
    #[ignore = "real-root Linux native process pidfds; owned children; serial"]
    fn actual_deferred_lifecycle_failure_requires_its_native_exit_and_is_consumed_once() {
        struct Owned(std::process::Child);
        impl Drop for Owned {
            fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
        }
        let mut first = Owned(std::process::Command::new("sleep").arg("30").spawn().unwrap());
        let second = Owned(std::process::Command::new("sleep").arg("30").spawn().unwrap());
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        let first_witness = ProcessWitness::capture(first.0.id(), deadline).unwrap().unwrap();
        let second_witness = ProcessWitness::capture(second.0.id(), deadline).unwrap().unwrap();
        let mut survey = ProcessSurvey::new("00000000000000000000000000000000");
        survey.discovered = Some(3); // One independent failure and one unvisited process survive.
        let first_metadata = arrival_metadata(&first_witness, deadline).unwrap();
        let first_start = first_metadata.start;
        survey.metadata.insert(first.0.id(), first_metadata);
        let missing = io::Error::from_raw_os_error(2);
        survey.fail(first.0.id(), None, "discover", &missing, NativeStatus::Unknown, NativeStatus::Unknown);
        let recorded = survey.failures[0].metadata.as_ref().unwrap();
        assert_eq!(recorded.start, first_start);
        assert!(!recorded.comm.is_empty());
        survey.fail(second.0.id(), None, "resources", &io::Error::from_raw_os_error(13),
            NativeStatus::Unknown, NativeStatus::Unknown);
        let mut exit = DeferredExit::new(first.0.id(), 0, None, &missing).unwrap();
        assert!(!exit.prove(&first_witness, || panic!("live process cannot discharge"), &mut survey, deadline).unwrap());
        assert!(exit.prove(&second_witness, || panic!("wrong witness cannot discharge"), &mut survey, deadline).is_err());
        assert_eq!(survey.failed.len(), 2);
        first.0.kill().unwrap();
        first.0.wait().unwrap();
        assert_eq!(survey.failures[0].metadata.as_ref().unwrap().start, first_start,
            "failure keeps the observed generation's name after native departure");
        assert!(exit.prove(&first_witness, || Ok(()), &mut survey, deadline).unwrap());
        assert!(survey.proven.contains(&first.0.id()));
        assert_eq!(survey.failed.len(), 1);
        assert!(survey.failed.contains(&second.0.id()));
        assert_eq!(survey.discovered.unwrap() - survey.visited.len(), 1);
        assert!(survey.incomplete());
        // An old exited generation cannot clear a later failure for that PID.
        survey.fail(first.0.id(), None, "resources", &io::Error::from_raw_os_error(13),
            NativeStatus::Unknown, NativeStatus::Unknown);
        assert!(!exit.prove(&first_witness, || panic!("consumed exit cannot discharge"), &mut survey, deadline).unwrap());
        assert_eq!(survey.failed.len(), 2);
    }

}
